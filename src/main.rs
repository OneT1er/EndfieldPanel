#![windows_subsystem = "windows"]
mod collector;
mod compact;
mod devices;
mod graphics;
mod stream;
mod system;

use std::{
    env, fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    ptr::null,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime},
};
use windows_sys::Win32::{Foundation::*, System::Threading::*};
const ASSETS: &str = "index.html duo.webp summer.webp q0.webp q1.webp jue-classic.webp z-low.webp a-low.webp z-load.webp a-load.webp zhuang.webp arcane.webp polar.webp sunrise.webp cut-a.webp cut-z.webp pv0.webp pv1.webp pv2.webp pv3.webp pv4.webp pv5.webp HarmonyOS_Sans_SC_Medium.ttf HarmonyOS_Sans_SC_Bold.ttf";
const COMMON: &str = "Connection: close\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\nX-Frame-Options: DENY\r\n";
fn main() {
    // Private child mode has no listener, startup registration or stop event.
    if env::args().nth(1).as_deref() == Some("--sample") {
        let _ = collector::serve();
        return;
    }
    let mut trial = false;
    let mut stop = false;
    for opt in env::args().skip(1) {
        match opt.as_str() {
            "--stop" => stop = true,
            "--trial" => trial = true,
            "--compact" => (),
            _ => return,
        }
    }
    let name = if trial {
        r"Local\PanelTrial-18992-stop"
    } else {
        r"Local\EndfieldPanel-8899-stop"
    };
    let key: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        if stop {
            let h = OpenEventW(EVENT_MODIFY_STATE, 0, key.as_ptr());
            if !h.is_null() {
                SetEvent(h);
                CloseHandle(h);
            }
            return;
        }
        let h = CreateEventW(null(), 1, 0, key.as_ptr());
        if h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let Ok(exe) = env::current_exe() else { return };
        let Some(root) = exe.parent() else { return };
        match run(root, trial) {
            Ok(()) => {
                WaitForSingleObject(h, INFINITE);
            }
            Err(e) => {
                let _ = fs::write(
                    root.join("startup-error.txt"),
                    format!("请检查 access.txt 的 IP、端口和网页资源。\r\n{e}"),
                );
            }
        }
        CloseHandle(h);
    }
}
fn run(root: &Path, trial: bool) -> io::Result<()> {
    let text = fs::read_to_string(root.join("access.txt"))?;
    let ip: Ipv4Addr = text
        .trim_start_matches('\u{feff}')
        .trim()
        .strip_prefix("http://")
        .and_then(|v| v.strip_suffix(":8899/"))
        .and_then(|v| v.parse().ok())
        .filter(Ipv4Addr::is_private)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let (index, mask) = system::adapter(ip).ok_or(io::ErrorKind::AddrNotAvailable)?;
    let ui = root.join("ui");
    for file in ASSETS.split_ascii_whitespace() {
        // Browsers can fall back to a system font when the optional TTFs are absent.
        if !file.ends_with(".ttf") {
            fs::metadata(ui.join(file))?;
        }
    }
    let port = if trial { 18992 } else { 8899 };
    let mut listeners = vec![(TcpListener::bind((Ipv4Addr::LOCALHOST, port))?, u32::MAX)];
    if !trial {
        listeners.push((TcpListener::bind((ip, port))?, mask))
    }
    let (tx, rx) = mpsc::sync_channel(20);
    let panel = Arc::new(Panel {
        ui,
        tx,
        count: AtomicUsize::new(0),
    });
    thread::Builder::new()
        .name("sampler".into())
        .spawn(move || stream::pump(rx, index))?;
    for (listener, netmask) in listeners {
        let service = panel.clone();
        thread::Builder::new()
            .name("listener".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    let Ok(c) = incoming else {
                        thread::sleep(Duration::from_millis(80));
                        continue;
                    };
                    if !allowed(&c, netmask)
                        || service
                            .count
                            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                                (n < 20).then_some(n + 1)
                            })
                            .is_err()
                    {
                        continue;
                    }
                    let permit = Arc::new(Permit(service.clone()));
                    let _ = thread::Builder::new()
                        .stack_size(256 * 1024)
                        .spawn(move || {
                            let _ = permit.0.handle(c, &permit);
                        });
                }
            })?;
    }
    Ok(())
}
fn allowed(c: &TcpStream, mask: u32) -> bool {
    let (Ok(addr), Ok(peer)) = (c.local_addr(), c.peer_addr()) else {
        return false;
    };
    let (std::net::IpAddr::V4(a), std::net::IpAddr::V4(b)) = (addr.ip(), peer.ip()) else {
        return false;
    };
    (u32::from(a) ^ u32::from(b)) & mask == 0
}
struct Panel {
    ui: PathBuf,
    tx: mpsc::SyncSender<Screen>,
    count: AtomicUsize,
}
struct Permit(Arc<Panel>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.count.fetch_sub(1, Ordering::Relaxed);
    }
}
struct Screen {
    socket: TcpStream,
    _guard: Arc<Permit>,
}
fn reply(c: &mut TcpStream, status: &str, headers: &str) -> io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\n{COMMON}{headers}\r\n");
    c.write_all(head.as_bytes())
}
fn reject(c: &mut TcpStream) -> io::Result<()> {
    reply(c, "400 Bad Request", "Content-Length: 0\r\n")
}
impl Panel {
    fn handle(&self, mut c: TcpStream, guard: &Arc<Permit>) -> io::Result<()> {
        c.set_nodelay(true)?;
        c.set_write_timeout(Some(Duration::from_secs(5)))?;
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        let mut buf = [0; 8192];
        let mut n = 0;
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut headers);
        loop {
            let Some(wait) = deadline.checked_duration_since(std::time::Instant::now()) else {
                return Ok(());
            };
            c.set_read_timeout(Some(wait))?;
            let k = c.read(&mut buf[n..])?;
            if k == 0 {
                return Ok(());
            }
            n += k;
            if buf[..n].windows(4).any(|x| x == b"\r\n\r\n") {
                break;
            }
            if n == buf.len() {
                return reject(&mut c);
            }
        }
        if !matches!(req.parse(&buf[..n]),Ok(httparse::Status::Complete(k)) if k==n) {
            return reject(&mut c);
        }
        let addr = c.local_addr()?;
        let mut host = false;
        let mut tag = None;
        for h in req.headers.iter() {
            if h.name.eq_ignore_ascii_case("host") {
                if host
                    || !(h.value == addr.to_string().as_bytes()
                        || addr.ip().is_loopback()
                            && h.value.eq_ignore_ascii_case(
                                format!("localhost:{}", addr.port()).as_bytes(),
                            ))
                {
                    return reject(&mut c);
                }
                host = true;
            }
            if h.name.eq_ignore_ascii_case("transfer-encoding")
                || h.name.eq_ignore_ascii_case("content-length") && h.value != b"0"
            {
                return reject(&mut c);
            }
            if h.name.eq_ignore_ascii_case("if-none-match") {
                tag = Some(h.value)
            }
        }
        if !host || !matches!(req.method, Some("GET" | "HEAD")) {
            return reject(&mut c);
        }
        let get = req.method == Some("GET");
        let mut path = req.path.unwrap_or("").split('?').next().unwrap_or("");
        if let Some(prefix) = path.get(1..33)
            && path.starts_with('/')
            && prefix.bytes().all(|x| x.is_ascii_hexdigit())
            && (path.len() == 33 || path.as_bytes()[33] == b'/')
        {
            if path.len() <= 34 {
                return reply(
                    &mut c,
                    "302 Found",
                    "Location: /\r\nCache-Control: no-store\r\nContent-Length: 0\r\n",
                );
            }
            path = &path[33..]
        }
        if path == "/events" {
            reply(
                &mut c,
                "200 OK",
                "Content-Type: text/event-stream\r\nCache-Control: no-store\r\n",
            )?;
            if get {
                c.set_nonblocking(true)?;
                let _ = self.tx.try_send(Screen {
                    socket: c,
                    _guard: guard.clone(),
                });
            }
            return Ok(());
        }
        let file = match path {
            "/" => "index.html",
            _ => path.strip_prefix('/').unwrap_or(""),
        };
        if !ASSETS.split_ascii_whitespace().any(|s| s == file) {
            return reply(&mut c, "404 Not Found", "Content-Length: 0\r\n");
        }
        // A missing asset (e.g. a font removed from ui/) answers 404 so the page falls back.
        let Ok(mut source) = fs::File::open(self.ui.join(file)) else {
            return reply(&mut c, "404 Not Found", "Content-Length: 0\r\n");
        };
        let meta = source.metadata()?;
        let stamp = meta
            .modified()?
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let etag = format!("\"{:x}-{:x}\"", stamp, meta.len());
        if tag == Some(etag.as_bytes()) {
            return reply(&mut c, "304 Not Modified", &format!("ETag: {etag}\r\n"));
        }
        let (mime, cache) = if file == "index.html" {
            ("text/html; charset=utf-8", "no-cache")
        } else if file.ends_with(".ttf") {
            ("font/ttf", "max-age=604800")
        } else {
            ("image/webp", "max-age=86400")
        };
        c.set_write_timeout(Some(Duration::from_secs(15)))?;
        reply(
            &mut c,
            "200 OK",
            &format!(
                "Content-Type: {mime}\r\nContent-Length: {}\r\nContent-Disposition: inline\r\nCache-Control: private, {cache}\r\nETag: {etag}\r\n",
                meta.len()
            ),
        )?;
        if get {
            io::copy(&mut source, &mut c)?;
        }
        Ok(())
    }
}
