use crate::{devices::Readings, graphics::Gpu};
use serde_json::{Value, json};
use std::{
    net::Ipv4Addr,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::FILETIME,
        NetworkManagement::IpHelper::*,
        Storage::FileSystem::*,
        System::{
            Performance::*, Power::*, Registry::*, SystemInformation::*, Threading::GetSystemTimes,
        },
    },
    core::w,
};
pub const GIB: f64 = 1073741824.;
pub fn rounded(x: f64, scale: f64) -> f64 {
    (x * scale).round_ties_even() / scale
}
pub fn adapter(ip: Ipv4Addr) -> Option<(u32, u32)> {
    unsafe {
        let mut n = 0;
        GetIpAddrTable(null_mut(), &mut n, 0);
        if !(4..=1024 * 1024).contains(&n) {
            return None;
        }
        let mut data = vec![0u32; (n as usize).div_ceil(4)];
        if GetIpAddrTable(data.as_mut_ptr().cast(), &mut n, 0) != 0 {
            return None;
        }
        let count = data[0] as usize;
        if count * size_of::<MIB_IPADDRROW_XP>() + 4 > n as usize {
            return None;
        }
        for r in std::slice::from_raw_parts(data.as_ptr().add(1).cast::<MIB_IPADDRROW_XP>(), count)
        {
            if r.dwAddr.to_ne_bytes() == ip.octets() {
                let mut row = MIB_IF_ROW2 {
                    InterfaceIndex: r.dwIndex,
                    ..Default::default()
                };
                if GetIfEntry2(&mut row) == 0 && matches!(row.Type, 6 | 71) && row.OperStatus == 1 {
                    return Some((r.dwIndex, u32::from_be(r.dwMask) | 0xffffff00));
                }
            }
        }
        None
    }
}
fn model() -> String {
    let mut buf = [0u16; 256];
    let mut n = size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut n,
        );
    }
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(256)])
        .trim()
        .into()
}
fn disks() -> Value {
    let mut out = vec![];
    unsafe {
        let drives = GetLogicalDrives();
        for i in 0..26 {
            if drives & (1 << i) == 0 {
                continue;
            }
            let drive = (b'A' + i) as char;
            let root = [drive as u16, 58, 92, 0];
            if GetDriveTypeW(root.as_ptr()) != 3 {
                continue;
            }
            let (mut total, mut free) = (0, 0);
            if GetDiskFreeSpaceExW(root.as_ptr(), null_mut(), &mut total, &mut free) != 0
                && total > 0
                && free <= total
            {
                out.push(json!({"drive":drive,"free":rounded(free as f64/GIB,10.),"total":rounded(total as f64/GIB,10.)}))
            }
        }
    }
    Value::Array(out)
}
fn base_mhz() -> f64 {
    let mut buf = [PROCESSOR_POWER_INFORMATION::default(); 64];
    if unsafe {
        CallNtPowerInformation(
            11,
            null(),
            0,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
        )
    } != 0
    {
        return 0.;
    }
    let mut sum = 0;
    let mut n = 0;
    for p in buf {
        if (1..15000).contains(&p.MaxMhz) {
            sum += p.MaxMhz;
            n += 1
        }
    }
    sum as f64 / n.max(1) as f64
}
fn time(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}
pub struct Sampler {
    cpu: String,
    gpu: Gpu,
    last: Option<(u64, u64)>,
    net: Option<(u64, u64, Instant)>,
    nic: u32,
    mhz: f64,
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    volumes: Value,
}
impl Sampler {
    pub fn new(index: u32) -> Self {
        let mut s = Self {
            cpu: model(),
            gpu: Gpu::new(),
            last: None,
            net: None,
            nic: index,
            mhz: base_mhz(),
            counter: null_mut(),
            query: null_mut(),
            volumes: Value::Null,
        };
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut s.query) == 0
                && PdhAddEnglishCounterW(
                    s.query,
                    w!(r"\Processor Information(_Total)\% Processor Performance"),
                    0,
                    &mut s.counter,
                ) == 0
            {
                PdhCollectQueryData(s.query);
            }
        }
        s
    }
    fn cpu(&mut self) -> Option<f64> {
        let (mut idle, mut krn, mut usr) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        if unsafe { GetSystemTimes(&mut idle, &mut krn, &mut usr) } == 0 {
            return None;
        }
        let a = time(idle);
        let b = time(krn) + time(usr);
        let (x, y) = self.last.replace((a, b))?;
        let total = b.checked_sub(y)?;
        let wait = a.checked_sub(x)?;
        if total == 0 || wait > total {
            return None;
        }
        Some(rounded(100. * (total - wait) as f64 / total as f64, 10.))
    }
    fn frequency(&self) -> Option<f64> {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        unsafe {
            if self.counter.is_null()
                || PdhCollectQueryData(self.query) != 0
                || PdhGetFormattedCounterValue(self.counter, 0x8200, null_mut(), &mut v) != 0
                || v.CStatus > 1
            {
                return None;
            }
            let ghz = self.mhz * v.Anonymous.doubleValue / 100000.;
            (ghz > 0. && ghz < 15.).then(|| rounded(ghz, 100.))
        }
    }
    fn rates(&mut self) -> Option<(f64, f64)> {
        let mut row = MIB_IF_ROW2 {
            InterfaceIndex: self.nic,
            ..Default::default()
        };
        if unsafe { GetIfEntry2(&mut row) } != 0 {
            self.net = None;
            return None;
        }
        let time = Instant::now();
        let (a, b, last) = self.net.replace((row.InOctets, row.OutOctets, time))?;
        let scale = (time - last).as_secs_f64() * 1e6;
        if scale <= 0. {
            return None;
        }
        Some((
            rounded(row.InOctets.checked_sub(a)? as f64 / scale, 10000.),
            rounded(row.OutOctets.checked_sub(b)? as f64 / scale, 10000.),
        ))
    }
    pub fn frame(&mut self, fan: &Readings, battery: &(String, Value), refresh: bool) -> Vec<u8> {
        if refresh {
            self.volumes = disks()
        }
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let ram = unsafe { GlobalMemoryStatusEx(&mut mem) } != 0
            && mem.ullTotalPhys > 0
            && mem.ullAvailPhys <= mem.ullTotalPhys;
        let rates = self.rates();
        let g = self.gpu.read(fan[9]);
        let frame = json!({
         "cpu":self.cpu(),"gpu":g.load,"ram":ram.then_some(mem.dwMemoryLoad),
         "cpuTemp":fan[0],"gpuTemp":g.temp,"cpuClock":self.frequency(),"gpuClock":g.clock,
         "cpuW":fan[1],"gpuW":g.watts,"coreMax":fan[2],"vram":g.used,"videoTotal":g.total,
         "fans":&fan[3..9],"disks":self.volumes,"uptime":unsafe{GetTickCount64()}/1000,
         "used":ram.then(||rounded((mem.ullTotalPhys-mem.ullAvailPhys) as f64/GIB,100.)),
         "total":ram.then(||rounded(mem.ullTotalPhys as f64/GIB,100.)),
         "rx":rates.map(|(v,_)|v),"tx":rates.map(|(_,v)|v),"cpuName":self.cpu,"gpuName":self.gpu.name,
         "battery":battery.0,"devices":battery.1
        });
        let mut data = Vec::with_capacity(1024);
        data.extend_from_slice(b"data: ");
        serde_json::to_writer(&mut data, &frame).unwrap();
        data.extend_from_slice(b"\n\n");
        data
    }
}
impl Drop for Sampler {
    fn drop(&mut self) {
        if !self.query.is_null() {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}
