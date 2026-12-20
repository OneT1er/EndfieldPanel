use crate::system::rounded;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    ptr::{null, null_mut},
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Storage::FileSystem::*,
        System::{IO::*, Pipes::*, Threading::*},
    },
    core::w,
};

pub type Readings = [Option<f64>; 10];
const IDS: [&str; 10] = [
    "/amdcpu/0/temperature/2",
    "/amdcpu/0/power/0",
    "/amdcpu/0/load/1",
    "/lpc/nct6701d/fan/1",
    "/lpc/nct6701d/fan/2",
    "/lpc/nct6701d/fan/6",
    "NVApiWrapper/0-GB203-A/fan/0",
    "NVApiWrapper/0-GB203-A/fan/1",
    "NVApiWrapper/0-GB203-A/fan/2",
    "NVApiWrapper/0-GB203-A/sensor/0",
];
// GrpcDotNetNamedPipes transport.proto. A single unary request for a fixed list of IDs.
fn varint(buf: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        buf.push(n as u8 | 128);
        n >>= 7
    }
    buf.push(n as u8)
}
fn bytes(key: u8, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    if key != 0 {
        v.push((key << 3) | 2)
    }
    varint(&mut v, data.len());
    v.extend(data);
    v
}
fn request() -> &'static [u8] {
    static REQ: OnceLock<Vec<u8>> = OnceLock::new();
    REQ.get_or_init(|| {
        let mut items = Vec::new();
        for s in IDS {
            items.extend(bytes(1, s.as_bytes()))
        }
        let mut v = bytes(0, &bytes(1, &bytes(1, b"/SensorsRPC/ReadSensorValues")));
        v.extend(bytes(0, &bytes(2, &[])));
        let mut desc = vec![8];
        varint(&mut desc, items.len());
        desc.extend([16, 1]);
        v.extend(bytes(0, &bytes(3, &desc)));
        v.extend(items);
        v
    })
}
fn int(data: &mut &[u8]) -> Option<usize> {
    let mut n = 0;
    for shift in (0..=28).step_by(7) {
        let (&b, tail) = data.split_first()?;
        *data = tail;
        n |= ((b & 127) as usize) << shift;
        if b < 128 {
            return Some(n);
        }
    }
    None
}
fn take<'a>(data: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (v, tail) = data.split_at_checked(n)?;
    *data = tail;
    Some(v)
}
fn block<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = int(data)?;
    take(data, n)
}
fn field<'a>(data: &mut &'a [u8]) -> Option<(usize, usize, &'a [u8])> {
    let key = int(data)?;
    Some(match key & 7 {
        0 => (key, int(data)?, &[]),
        1 => (key, 0, take(data, 8)?),
        2 => (key, 0, block(data)?),
        5 => (key, 0, take(data, 4)?),
        _ => return None,
    })
}
fn parse(mut data: &[u8]) -> Option<Readings> {
    let mut out = [None; 10];
    // V284 used map<string, float>, where a zero can omit the value field.
    // V289 uses map<string, SensorValue>. Missing optional values are unknown.
    let mut key_only = [false; 10];
    let mut wrapped = false;
    while !data.is_empty() {
        let (tag, _, mut row) = field(&mut data)?;
        if tag != 10 {
            continue;
        }
        let mut key = &[][..];
        let mut value = None;
        let mut omitted = true;
        while !row.is_empty() {
            let (t, _, v) = field(&mut row)?;
            if t != 10 {
                omitted = false;
            }
            match t {
                10 => key = v,
                21 => value = Some(v), // field 2, fixed32
                18 => {
                    wrapped = true;
                    let mut sensor = v;
                    while !sensor.is_empty() {
                        let (k, _, bytes) = field(&mut sensor)?;
                        if k == 13 {
                            value = Some(bytes); // SensorValue.value, fixed32
                        }
                    }
                }
                _ => {}
            }
        }
        let Some(i) = IDS.iter().position(|s| s.as_bytes() == key) else {
            continue;
        };
        key_only[i] = omitted;
        let Some(raw) = value else { continue };
        let val = f32::from_le_bytes(raw.try_into().ok()?) as f64;
        let valid = match i {
            0 | 9 => (-40.0..=150.).contains(&val),
            1 => (0.0..2000.).contains(&val),
            2 => (0.0..=100.).contains(&val),
            _ => (0.0..50000.).contains(&val),
        };
        if valid {
            out[i] = Some(rounded(val, if (3..9).contains(&i) { 1. } else { 10. }))
        }
    }
    if !wrapped {
        for (reading, implicit_zero) in out.iter_mut().zip(key_only) {
            if implicit_zero {
                *reading = Some(0.);
            }
        }
    }
    Some(out)
}
struct Win(HANDLE);
impl Drop for Win {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Pipe {
    h: Win,
    ev: Win,
    end: Instant,
}
impl Pipe {
    fn open() -> Option<Self> {
        unsafe {
            let h = CreateFileW(
                w!(r"\\.\pipe\FanControl"),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                return None;
            }
            let handle = Win(h);
            if SetNamedPipeHandleState(h, &PIPE_READMODE_MESSAGE, null(), null()) == 0 {
                return None;
            }
            let ev = CreateEventW(null(), 1, 0, null());
            if ev.is_null() {
                return None;
            }
            Some(Self {
                h: handle,
                ev: Win(ev),
                end: Instant::now() + Duration::from_millis(1200),
            })
        }
    }
    fn transfer(&self, output: Option<&[u8]>, buf: &mut [u8]) -> Option<usize> {
        let h = self.h.0;
        let mut op = OVERLAPPED {
            hEvent: self.ev.0,
            ..Default::default()
        };
        let mut size = 0;
        unsafe {
            ResetEvent(self.ev.0);
            let ok = if let Some(v) = output {
                WriteFile(h, v.as_ptr(), v.len() as u32, &mut size, &mut op)
            } else {
                ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut size, &mut op)
            };
            if ok == 0 {
                if GetLastError() != ERROR_IO_PENDING {
                    return None;
                }
                let ms = self
                    .end
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u32;
                if WaitForSingleObject(self.ev.0, ms) != WAIT_OBJECT_0 {
                    CancelIoEx(h, &op);
                    // Buffers and OVERLAPPED stay live until Windows completes cancellation.
                    GetOverlappedResult(h, &op, &mut size, 1);
                    return None;
                }
                if GetOverlappedResult(h, &op, &mut size, 1) == 0 {
                    return None;
                }
            }
        }
        Some(size as usize)
    }
    fn fetch(&self) -> Option<Readings> {
        if self.transfer(Some(request()), &mut [])? != request().len() {
            return None;
        }
        let mut buf = [0; 4096];
        let mut result = None;
        for _ in 0..4 {
            let n = self.transfer(None, &mut buf)?;
            let mut packet = buf.get(..n)?;
            while !packet.is_empty() {
                let mut msg = block(&mut packet)?;
                let (tag, _, mut meta) = field(&mut msg)?;
                match tag {
                    26 => {
                        let (mut size, mut inline) = (0, false);
                        while !meta.is_empty() {
                            let (k, v, _) = field(&mut meta)?;
                            match k {
                                8 => size = v,
                                16 => inline = v == 1,
                                _ => {}
                            }
                        }
                        if !inline {
                            return None;
                        }
                        result = parse(take(&mut packet, size)?);
                    }
                    42 => {
                        while !meta.is_empty() {
                            let (k, v, _) = field(&mut meta)?;
                            if k == 16 && v != 0 {
                                return None;
                            }
                        }
                        return result;
                    }
                    _ => {}
                }
            }
        }
        None
    }
}
pub fn fans() -> Readings {
    let t = Instant::now();
    for ms in [0, 70, 210] {
        if t.elapsed() > Duration::from_secs(1) {
            break;
        }
        if ms != 0 {
            std::thread::sleep(Duration::from_millis(ms))
        }
        if let Some(r) = Pipe::open().and_then(|p| p.fetch()) {
            return r;
        }
    }
    [None; 10]
}

pub type Battery = (String, Value);
pub fn empty(status: &str) -> Battery {
    (status.into(), json!([]))
}
fn clean(v: &Value) -> String {
    v.as_str().unwrap_or_default().chars().filter(|c|!c.is_control()&&!matches!(*c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')).take(80).collect::<String>().trim().into()
}
fn decode(data: &[u8]) -> Option<Battery> {
    let root: Value = serde_json::from_slice(data).ok()?;
    let body = &root["data"];
    if root["code"] != 200 || body["schemaVersion"] != 1 {
        return None;
    }
    let mut devices = vec![];
    for d in body["devices"].as_array()?.iter().take(24) {
        if !d.is_object() {
            return None;
        }
        let mut name = clean(&d["renamedName"]);
        if name.is_empty() {
            name = clean(&d["name"])
        }
        if name.is_empty() {
            name = "设备".into()
        }
        devices.push(json!({"name":name,"type":clean(&d["deviceType"]),"level":d["battery"].as_u64().filter(|x|*x<=100),
  "charging":d["isCharging"]==true,"sleeping":d["isSleeping"]==true,"online":!clean(&d["status"]).eq_ignore_ascii_case("offline")}))
    }
    Some(("Ready".into(), Value::Array(devices)))
}
fn read_battery() -> Option<Battery> {
    let addr = SocketAddr::from(([127, 0, 0, 1], 18080));
    let wait = Duration::from_millis(1500);
    let end = Instant::now() + wait;
    let mut c = TcpStream::connect_timeout(&addr, wait).ok()?;
    c.set_write_timeout(Some(wait)).ok()?;
    c.write_all(b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:18080\r\nAccept: application/json\r\nConnection: close\r\n\r\n").ok()?;
    let mut data = Vec::with_capacity(4096);
    let mut buf = [0u8; 4096];
    let mut expected = None;
    loop {
        c.set_read_timeout(Some(end.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = c.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
        if expected.is_none() {
            let mut headers = [httparse::EMPTY_HEADER; 64];
            let mut response = httparse::Response::new(&mut headers);
            if let httparse::Status::Complete(offset) = response.parse(&data).ok()? {
                match response.code? {
                    200 => {}
                    401 | 403 => return Some(empty("Unauthorized")),
                    _ => return None,
                }
                let header = response
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("content-length"))?;
                let len = std::str::from_utf8(header.value)
                    .ok()?
                    .parse::<usize>()
                    .ok()?;
                if len > 256 * 1024 || offset > 8192 {
                    return Some(empty("Invalid"));
                }
                expected = Some((offset, offset + len));
            } else if data.len() > 8192 {
                return None;
            }
        }
        if let Some((offset, limit)) = expected
            && data.len() >= limit
        {
            return Some(decode(&data[offset..limit]).unwrap_or_else(|| empty("Invalid")));
        }
    }
}
pub fn battery() -> Battery {
    read_battery().unwrap_or_else(|| empty("Unavailable"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v289_wrapped_readings_preserve_zero_and_absence() {
        // FanControl V289 sends a SensorValue message containing an optional float.
        let mut data = Vec::new();
        for (i, value) in [
            (0, &[0x0d, 0x02, 0x80, 0x1c, 0x42][..]),
            (3, &[0x0d, 0xd3, 0x87, 0x89, 0x44]),
            (4, &[]),
            (5, &[0x0d, 0x85, 0xce, 0x0d, 0x45]),
            (6, &[0x0d, 0, 0, 0, 0]),
            (7, &[0x0d, 0, 0, 0xc0, 0x7f]),
            (8, &[0x10, 0x01]),
            (9, &[0x0d, 0, 0, 0x18, 0x42]),
        ] {
            let mut row = bytes(1, IDS[i].as_bytes());
            row.extend(bytes(2, value));
            data.extend(bytes(1, &row));
        }
        data.extend(bytes(1, &bytes(1, IDS[1].as_bytes())));
        let v = parse(&data).unwrap();
        assert_eq!(v[0], Some(39.1));
        assert_eq!(v[1], None);
        assert_eq!(v[3], Some(1100.));
        assert_eq!(v[4], None);
        assert_eq!(v[5], Some(2269.));
        assert_eq!(v[6], Some(0.));
        assert_eq!(v[7], None);
        assert_eq!(v[8], None);
        assert_eq!(v[9], Some(38.));
    }
    #[test]
    fn truncated_sensor_value_is_not_a_stopped_fan() {
        let mut row = bytes(1, IDS[3].as_bytes());
        row.extend(bytes(2, &[0x0d, 1, 2]));
        assert!(parse(&bytes(1, &row)).is_none());
    }
    #[test]
    fn zero_rpm_is_distinct_from_missing_and_invalid() {
        let mut data = bytes(1, &bytes(1, IDS[6].as_bytes()));
        let mut bad = bytes(1, IDS[4].as_bytes());
        bad.push(21);
        bad.extend(f32::NAN.to_le_bytes());
        data.extend(bytes(1, &bad));
        let mut good = bytes(1, IDS[3].as_bytes());
        good.push(21);
        good.extend(1102.1f32.to_le_bytes());
        data.extend(bytes(1, &good));
        let v = parse(&data).unwrap();
        assert_eq!(v[3], Some(1102.));
        assert_eq!(v[6], Some(0.));
        assert_eq!(v[4], None);
        assert_eq!(v[7], None);
        assert!(parse(&data[..data.len() - 1]).is_none());
    }
    #[test]
    fn read_only_sensor_request_is_bounded() {
        let data = String::from_utf8_lossy(request());
        assert!(data.contains("/SensorsRPC/ReadSensorValues"));
        for id in IDS {
            assert!(data.contains(id))
        }
        assert!(data.len() < 1024);
        assert!(parse(&[10, 255, 255, 255, 255, 255, 255]).is_none());
    }
    #[test]
    fn battery_filter_and_limits() {
        let d = json!({"name":"mouse","renamedName":"  游戏鼠标\n","deviceType":"mouse","isCharging":true,"status":"offline","battery":0,"address":"unused"});
        let mut items = vec![d; 30];
        items[1]["battery"] = json!(120);
        let packet = json!({"code":200,"data":{"schemaVersion":1,"devices":items}});
        let (status, list) = decode(packet.to_string().as_bytes()).unwrap();
        assert_eq!(status, "Ready");
        assert_eq!(list.as_array().unwrap().len(), 24);
        assert_eq!(
            list[0],
            json!({"name":"游戏鼠标","type":"mouse","charging":true,"sleeping":false,"online":false,"level":0})
        );
        assert_eq!(list[1]["level"], Value::Null);
        assert!(decode(b"{}").is_none());
    }
}
