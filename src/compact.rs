//! Optional memory-priority backend for this PC. The high-cost board power and
//! frequency sample is shared with all screens for 4 s. No hardware setters.
use crate::{
    graphics::Metrics,
    system::{GIB, rounded},
};
use std::{
    ffi::{CStr, c_void},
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

type Device = *mut c_void;
type Query = unsafe extern "C" fn(u32) -> *mut c_void;
type Simple = unsafe extern "C" fn() -> i32;
type Enumerate = unsafe extern "C" fn(*mut Device, *mut u32) -> i32;
type Value = unsafe extern "C" fn(Device, *mut c_void) -> i32;
type Temperature = unsafe extern "C" fn(Device, i32, *mut c_void) -> i32;
struct Driver(HMODULE);
impl Drop for Driver {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
pub struct Compact {
    initialized: bool,
    _driver: Driver,
    unload: Simple,
    handle: Device,
    load: Value,
    clock: Value,
    memory: Value,
    power: Value,
    temperature: Temperature,
    next: Instant,
    watts: Option<f64>,
    ghz: Option<f64>,
}
impl Drop for Compact {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                (self.unload)();
            }
        }
    }
}
impl Compact {
    pub fn open() -> Option<Self> {
        unsafe {
            let lib = LoadLibraryExW(w!("nvapi64.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if lib.is_null() {
                return None;
            }
            let driver = Driver(lib);
            let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(
                GetProcAddress(lib, c"nvapi_QueryInterface".as_ptr().cast())?,
            );
            macro_rules! get {
                ($id:literal,$ty:ty) => {{
                    let addr = query($id);
                    if addr.is_null() {
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, $ty>(addr)
                }};
            }
            let init = get!(0x0150e828, Simple);
            let enumerate = get!(0xe5ac921f, Enumerate);
            let name = get!(0xceee8e9f, Value);
            let mut api = Self {
                initialized: false,
                _driver: driver,
                unload: get!(0xd22bdd7e, Simple),
                handle: null_mut(),
                load: get!(0x60ded2ed, Value),
                clock: get!(0xdcb616c3, Value),
                memory: get!(0xc0599498, Value),
                power: get!(0xedcf624e, Value),
                temperature: get!(0xe3640a56, Temperature),
                next: Instant::now(),
                watts: None,
                ghz: None,
            };
            if init() != 0 {
                return None;
            }
            api.initialized = true;
            let mut devices = [null_mut(); 64];
            let mut count = 0;
            if enumerate(devices.as_mut_ptr(), &mut count) != 0
                || count != 1
                || devices[0].is_null()
            {
                return None;
            }
            api.handle = devices[0];
            let mut model = [0u8; 64];
            if name(api.handle, model.as_mut_ptr().cast()) != 0 {
                return None;
            }
            let model = CStr::from_bytes_until_nul(&model).ok()?.to_str().ok()?;
            if model.trim_start_matches("NVIDIA ") != "GeForce RTX 5070 Ti" {
                return None;
            }
            Some(api)
        }
    }
    pub fn read(&mut self, mut temp: Option<f64>) -> Option<Metrics> {
        unsafe {
            let h = self.handle;
            let mut load = [0u32; 18];
            load[0] = 1 << 16 | 72;
            if (self.load)(h, load.as_mut_ptr().cast()) != 0 || load[2] & 1 == 0 || load[3] > 100 {
                return None;
            }
            let mut memory = [0u64; 10];
            memory[0] = 1 << 16 | 80;
            if (self.memory)(h, memory.as_mut_ptr().cast()) != 0
                || memory[1] == 0
                || memory[5] > memory[1]
            {
                return None;
            }
            let now = Instant::now();
            if now >= self.next {
                self.next = now + Duration::from_millis(3500);
                let mut clock = [0u32; 66];
                clock[0] = 3 << 16 | 264;
                if (self.clock)(h, clock.as_mut_ptr().cast()) != 0
                    || clock[2] & 1 == 0
                    || !(1..15_000_000).contains(&clock[3])
                {
                    return None;
                }
                self.ghz = Some(rounded(clock[3] as f64 / 1e6, 100.));
                // Optional ClientPowerTopologyGetStatus V1. Reported in 1/100000 of the
                // board's nominal wattage (300 W as verified locally with nvidia-smi).
                let mut power = [0u32; 18];
                power[0] = 1 << 16 | 72;
                if (self.power)(h, power.as_mut_ptr().cast()) != 0
                    || !(1..=4).contains(&power[1])
                    || power[2] != 0
                    || !(1..=200000).contains(&power[4])
                {
                    return None;
                }
                self.watts = Some(rounded(power[4] as f64 * 300. / 100000., 10.));
            }
            if temp.is_none() {
                let mut data = [0u32; 17];
                data[0] = 2 << 16 | 68;
                if (self.temperature)(h, 15, data.as_mut_ptr().cast()) == 0
                    && data[1] > 0
                    && data[5] <= 150
                {
                    temp = Some(data[5] as f64)
                }
            }
            Some(Metrics {
                load: Some(load[3]),
                clock: self.ghz,
                temp,
                watts: self.watts,
                used: Some(rounded((memory[1] - memory[5]) as f64 / GIB, 100.)),
                total: Some(rounded(memory[1] as f64 / GIB, 100.)),
            })
        }
    }
}
