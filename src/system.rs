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

// The Windows energy meter reports package power in milliwatts. Do not sum
// individual cores or the _Total instance (it can include the same energy).
fn package_watts(milliwatts: Option<f64>, fan_watts: Option<f64>) -> Option<f64> {
    milliwatts
        .map(|mw| mw / 1000.)
        .filter(|&w| (0.05..2000.).contains(&w))
        .map(|w| rounded(w, 10.))
        .or_else(|| fan_watts.filter(|&w| w > 0. && w < 2000.))
}

// Both counters can exceed 100. PDH_FMT_NOCAP100 is missing from windows-sys.
const UNCAPPED_DOUBLE: u32 = PDH_FMT_DOUBLE | 0x8000;

fn counter_value(counter: PDH_HCOUNTER) -> Option<f64> {
    let mut value = PDH_FMT_COUNTERVALUE::default();
    unsafe {
        if counter.is_null()
            || PdhGetFormattedCounterValue(counter, UNCAPPED_DOUBLE, null_mut(), &mut value) != 0
            || value.CStatus > 1
        {
            return None;
        }
        let n = value.Anonymous.doubleValue;
        n.is_finite().then_some(n)
    }
}

pub struct Sampler {
    cpu: String,
    gpu: Gpu,
    last: Option<(u64, u64)>,
    net: Option<(u64, u64, Instant)>,
    nic: u32,
    mhz: f64,
    query: PDH_HQUERY,
    performance: PDH_HCOUNTER,
    package: PDH_HCOUNTER,
    processors: PDH_HCOUNTER,
    items: Vec<PDH_FMT_COUNTERVALUE_ITEM_W>,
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
            performance: null_mut(),
            package: null_mut(),
            processors: null_mut(),
            items: Vec::new(),
            query: null_mut(),
            volumes: Value::Null,
        };
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut s.query) == 0 {
                // Register each independently. FanControl's service may only
                // expose temperatures and fans, and not every CPU has RAPL.
                for (path, handle) in [
                    (
                        w!(r"\Processor Information(_Total)\% Processor Performance"),
                        &mut s.performance,
                    ),
                    (
                        w!(r"\Energy Meter(RAPL_Package0_PKG)\Power"),
                        &mut s.package,
                    ),
                    (w!(r"\Processor(*)\% Processor Time"), &mut s.processors),
                ] {
                    let mut counter = null_mut();
                    if PdhAddEnglishCounterW(s.query, path, 0, &mut counter) == 0 {
                        *handle = counter;
                    }
                }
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
    fn busiest_processor(&mut self) -> Option<f64> {
        if self.processors.is_null() {
            return None;
        }
        // PDH writes the values and their UTF-16 instance names into one
        // aligned buffer. Reuse it for the lifetime of this sampling session.
        let mut count = 0;
        for _ in 0..2 {
            let mut size = size_of_val(self.items.as_slice()) as u32;
            let buf = if size > 0 {
                self.items.as_mut_ptr()
            } else {
                null_mut()
            };
            let rc = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.processors,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    buf,
                )
            };
            if rc == PDH_MORE_DATA && (1..=256 * 1024).contains(&size) {
                let n = (size as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
                self.items.resize(n, PDH_FMT_COUNTERVALUE_ITEM_W::default());
                continue;
            }
            if rc != 0 {
                return None;
            }
            return self
                .items
                .get(..count as usize)?
                .iter()
                .filter_map(|item| unsafe {
                    // Numeric instances only. _Total is an average.
                    if item.FmtValue.CStatus > 1
                        || item.szName.is_null()
                        || !(48..=57).contains(&*item.szName)
                    {
                        return None;
                    }
                    let value = item.FmtValue.Anonymous.doubleValue;
                    (0.0..=100.0).contains(&value).then_some(value)
                })
                .reduce(f64::max)
                .map(|n| rounded(n, 10.));
        }
        None
    }
    fn counters(&mut self) -> (Option<f64>, Option<f64>, Option<f64>) {
        if self.query.is_null() || unsafe { PdhCollectQueryData(self.query) } != 0 {
            return (None, None, None);
        }
        let frequency = counter_value(self.performance).and_then(|performance| {
            let ghz = self.mhz * performance / 100000.;
            (ghz > 0. && ghz < 15.).then(|| rounded(ghz, 100.))
        });
        (
            frequency,
            counter_value(self.package),
            self.busiest_processor(),
        )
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
        let (clock, milliwatts, busiest) = self.counters();
        let frame = json!({
         "cpu":self.cpu(),"gpu":g.load,"ram":ram.then_some(mem.dwMemoryLoad),
         "cpuTemp":fan[0],"gpuTemp":g.temp,"cpuClock":clock,"gpuClock":g.clock,
         "cpuW":package_watts(milliwatts,fan[1]),"gpuW":g.watts,"coreMax":busiest.or(fan[2]),"vram":g.used,"videoTotal":g.total,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_meter_works_without_fancontrol_power() {
        assert_eq!(package_watts(Some(80105.28), None), Some(80.1));
        assert_eq!(package_watts(Some(107630.), Some(77.)), Some(107.6));
    }

    #[test]
    fn missing_or_invalid_meter_uses_only_valid_fancontrol_data() {
        for bad in [
            None,
            Some(0.),
            Some(-1.),
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(3e6),
        ] {
            assert_eq!(package_watts(bad, Some(42.3)), Some(42.3));
            assert_eq!(package_watts(bad, None), None);
            assert_eq!(package_watts(bad, Some(0.)), None);
        }
    }
}
