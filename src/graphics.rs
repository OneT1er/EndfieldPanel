use crate::system::{GIB, rounded};
use std::{
    ffi::{c_char, c_void},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::w,
};

#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}
#[derive(Default)]
pub struct Metrics {
    pub load: Option<u32>,
    pub clock: Option<f64>,
    pub temp: Option<f64>,
    pub watts: Option<f64>,
    pub used: Option<f64>,
    pub total: Option<f64>,
}
type Device = *mut c_void;
type NoArg = unsafe extern "C" fn() -> i32;
type Handle = unsafe extern "C" fn(u32, *mut Device) -> i32;
type Name = unsafe extern "C" fn(Device, *mut c_char, u32) -> i32;
type Single = unsafe extern "C" fn(Device, *mut u32) -> i32;
type Indexed = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type MemoryInfo = unsafe extern "C" fn(Device, *mut Memory) -> i32;
struct Module(HMODULE);
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
struct Nvml {
    _lib: Module,
    device: Device,
    shutdown: NoArg,
    load: Single,
    clock: Indexed,
    temp: Indexed,
    power: Single,
    mem: MemoryInfo,
}
impl Nvml {
    fn load(name: &mut String) -> Option<Self> {
        unsafe {
            let h = LoadLibraryExW(w!("nvml.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if h.is_null() {
                return None;
            }
            let lib = Module(h);
            macro_rules! function {
                ($name:literal,$ty:ty) => {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(
                        GetProcAddress(h, concat!($name, "\0").as_ptr())?,
                    )
                };
            }
            let init = function!("nvmlInit_v2", NoArg);
            let shutdown = function!("nvmlShutdown", NoArg);
            let handle = function!("nvmlDeviceGetHandleByIndex_v2", Handle);
            let get_name = function!("nvmlDeviceGetName", Name);
            let load = function!("nvmlDeviceGetUtilizationRates", Single);
            let clock = function!("nvmlDeviceGetClockInfo", Indexed);
            let temp = function!("nvmlDeviceGetTemperature", Indexed);
            let power = function!("nvmlDeviceGetPowerUsage", Single);
            let mem = function!("nvmlDeviceGetMemoryInfo", MemoryInfo);
            if init() != 0 {
                return None;
            }
            let mut device = null_mut();
            if handle(0, &mut device) != 0 || device.is_null() {
                shutdown();
                return None;
            }
            let mut buf = [0u8; 128];
            if get_name(device, buf.as_mut_ptr().cast(), 128) == 0 {
                *name = String::from_utf8_lossy(
                    &buf[..buf.iter().position(|b| *b == 0).unwrap_or(128)],
                )
                .into_owned();
            }
            Some(Self {
                _lib: lib,
                device,
                shutdown,
                load,
                clock,
                temp,
                power,
                mem,
            })
        }
    }
}
impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}
pub struct Gpu {
    compact: Option<crate::compact::Compact>,
    pub name: String,
    api: Option<Nvml>,
    retry: Instant,
}
impl Gpu {
    pub fn new() -> Self {
        let compact = if std::env::args().any(|x| x == "--compact") {
            crate::compact::Compact::open()
        } else {
            None
        };
        Self {
            name: if compact.is_some() {
                "NVIDIA GeForce RTX 5070 Ti"
            } else {
                "NVIDIA GPU"
            }
            .into(),
            compact,
            api: None,
            retry: Instant::now(),
        }
    }
    pub fn read(&mut self, temperature: Option<f64>) -> Metrics {
        if let Some(api) = self.compact.as_mut() {
            if let Some(m) = api.read(temperature) {
                return m;
            }
            self.compact = None;
        }
        let mut out = Metrics {
            temp: temperature,
            ..Default::default()
        };
        if self.api.is_none() && Instant::now() >= self.retry {
            self.retry = Instant::now() + Duration::from_secs(30);
            self.api = Nvml::load(&mut self.name);
        }
        let Some(a) = self.api.as_ref() else {
            return out;
        };
        let mut util = [0u32; 2];
        let mut mem = Memory::default();
        let mut v = 0;
        let h = a.device;
        unsafe {
            if (a.load)(h, util.as_mut_ptr()) == 0 && util[0] <= 100 {
                out.load = Some(util[0])
            }
            if (a.clock)(h, 0, &mut v) == 0 && (1..15000).contains(&v) {
                out.clock = Some(rounded(v as f64 / 1000., 100.))
            }
            if out.temp.is_none() && (a.temp)(h, 0, &mut v) == 0 && v <= 150 {
                out.temp = Some(v as f64)
            }
            if (a.power)(h, &mut v) == 0 && v < 3000000 {
                out.watts = Some(rounded(v as f64 / 1000., 10.))
            }
            if (a.mem)(h, &mut mem) == 0 && mem.total > 0 && mem.used <= mem.total {
                out.used = Some(rounded(mem.used as f64 / GIB, 100.));
                out.total = Some(rounded(mem.total as f64 / GIB, 100.))
            }
        }
        if out.load.is_none() && out.clock.is_none() {
            self.api = None;
            self.retry = Instant::now() + Duration::from_secs(30)
        }
        out
    }
}
