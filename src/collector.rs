//! Private, request-driven sampler. The listener never loads the vendor DLLs.
//! One inherited pipe carries requests, the other returns length-prefixed SSE.
//! Closing the request pipe ends the session even if the listener exits abruptly.
use crate::{devices, system::Sampler};
use std::{
    env,
    io::{self, Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject},
};

const MAX_FRAME: usize = 64 * 1024;
const SAMPLE: u8 = 1;

fn read_frame(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if !(10..=MAX_FRAME).contains(&n) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut frame = vec![0; n];
    input.read_exact(&mut frame)?;
    if !frame.starts_with(b"data: {") || !frame.ends_with(b"}\n\n") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(frame)
}

pub struct Session {
    child: Child,
    frames: Receiver<Vec<u8>>,
}
impl Session {
    pub fn start(nic: u32) -> io::Result<Self> {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.arg("--sample");
        if env::args().any(|s| s == "--compact") {
            cmd.arg("--compact");
        }
        let child = cmd
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (tx, frames) = mpsc::sync_channel(1);
        let mut session = Session { child, frames };
        let mut out = session
            .child
            .stdout
            .take()
            .ok_or(io::ErrorKind::BrokenPipe)?;
        // A stuck driver cannot block the listener indefinitely.
        thread::Builder::new()
            .name("frame-reader".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                while let Ok(frame) = read_frame(&mut out) {
                    if tx.send(frame).is_err() {
                        break;
                    }
                }
            })?;
        session.send(&nic.to_le_bytes())?;
        Ok(session)
    }
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.child
            .stdin
            .as_mut()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .write_all(bytes)
    }
    pub fn sample(&mut self) -> Option<Vec<u8>> {
        self.send(&[SAMPLE]).ok()?;
        self.frames.recv_timeout(Duration::from_secs(5)).ok()
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        // EOF lets the child run nvmlShutdown, drop its DLL handles and exit normally.
        drop(self.child.stdin.take());
        // Only this private child can be terminated, and only on a shutdown hang.
        if unsafe { WaitForSingleObject(self.child.as_raw_handle(), 1500) } == WAIT_TIMEOUT {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

// The peripheral calls can take longer than one UI frame. At most one request
// per worker can be outstanding, and neither worker has an independent timer.
struct Worker<T> {
    start: mpsc::SyncSender<()>,
    result: Receiver<T>,
    busy: bool,
}
impl<T: Send + 'static> Worker<T> {
    fn new(f: fn() -> T) -> Self {
        let (start, rx) = mpsc::sync_channel(1);
        let (tx, result) = mpsc::sync_channel(1);
        thread::spawn(move || {
            while rx.recv().is_ok() {
                if tx.send(f()).is_err() {
                    break;
                }
            }
        });
        Self {
            start,
            result,
            busy: false,
        }
    }
    fn poll(&mut self) -> Option<T> {
        let r = self.result.try_recv().ok()?;
        self.busy = false;
        Some(r)
    }
    fn request(&mut self) {
        if !self.busy {
            self.busy = self.start.try_send(()).is_ok()
        }
    }
}

pub fn serve() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut index = [0; 4];
    input.read_exact(&mut index)?;
    let mut signal = [0];
    input.read_exact(&mut signal)?;
    if signal != [SAMPLE] {
        return Ok(());
    }
    let mut fan = Worker::new(devices::fans);
    let mut power = Worker::new(devices::battery);
    let mut sampler = Sampler::new(u32::from_le_bytes(index));
    let mut readings = [None; 10];
    let mut battery = devices::empty("Loading");
    let mut tick = 0u64;
    let mut last_fan = Instant::now();
    let mut next_fan = 0;
    loop {
        if let Some(v) = fan.poll() {
            readings = v;
            last_fan = Instant::now();
            if v[0].is_none() {
                next_fan = tick + 3
            }
        }
        if last_fan.elapsed() > Duration::from_millis(6500) {
            readings = [None; 10]
        }
        if let Some(v) = power.poll() {
            battery = v
        }
        if tick >= next_fan {
            fan.request();
            next_fan = tick + 4
        }
        if tick.is_multiple_of(10) {
            power.request()
        }
        let frame = sampler.frame(&readings, &battery, tick.is_multiple_of(60));
        if frame.len() > MAX_FRAME {
            return Err(io::ErrorKind::InvalidData.into());
        }
        output.write_all(&(frame.len() as u32).to_le_bytes())?;
        output.write_all(&frame)?;
        output.flush()?;
        tick += 1;
        if input.read_exact(&mut signal).is_err() || signal != [SAMPLE] {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_sse_frames() {
        let frame = b"data: {\"gpu\":12}\n\n";
        let mut v = (frame.len() as u32).to_le_bytes().to_vec();
        v.extend_from_slice(frame);
        assert_eq!(read_frame(&mut &v[..]).unwrap(), frame);
        assert!(read_frame(&mut &v[..v.len() - 1]).is_err());
        v[4] = b'x';
        assert!(read_frame(&mut &v[..]).is_err());
        assert!(read_frame(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        assert!(read_frame(&mut &[][..]).is_err());
    }
}
