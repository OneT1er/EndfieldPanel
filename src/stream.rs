use crate::{Screen, collector::Session};
use std::{
    io::{ErrorKind, Write},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};
impl Screen {
    fn present(&self) -> bool {
        matches!(self.socket.peek(&mut [0;1]),Err(e) if e.kind()==ErrorKind::WouldBlock)
    }
    fn send(&mut self, data: &[u8]) -> bool {
        self.socket.write_all(data).is_ok()
    }
}

// No timer, collector or sensor buffers while there are no subscribers.
// A refresh or an additional page shares the already-running session.
pub fn pump(rx: Receiver<Screen>, nic: u32) {
    while let Ok(first) = rx.recv() {
        if !first.present() {
            continue;
        }
        let mut clients = vec![first];
        let Ok(mut session) = Session::start(nic) else {
            continue;
        };
        let mut deadline = Instant::now();
        loop {
            clients.extend(rx.try_iter());
            clients.retain(Screen::present);
            if clients.is_empty() {
                break;
            }
            // If the worker fails, close the event streams. The existing browser
            // reconnect logic creates a fresh session without restarting the server.
            let Some(current) = session.sample() else {
                break;
            };
            clients.retain_mut(|c| c.send(&current));
            if clients.is_empty() {
                break;
            }
            deadline += Duration::from_secs(1);
            if deadline < Instant::now() {
                deadline = Instant::now() + Duration::from_secs(1)
            }
            while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
                match rx.recv_timeout(wait) {
                    Ok(mut extra) => {
                        if extra.send(&current) {
                            clients.push(extra)
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }
}
