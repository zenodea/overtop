//! Temperatures and fans from the system management controller (SMC). Only reads keys.
use super::*;
use std::ffi::{c_char, c_void};

// The AppleSMC driver's request record. The kernel checks its size (80 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Request {
    key: u32,
    version: [u16; 3],
    limits: [u32; 4],
    size: u32,
    kind: u32,
    attributes: [u8; 4], // one byte and padding
    result: u8,
    status: u8,
    command: u8,
    index: u32,
    bytes: [u8; 32],
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(port: u32, matching: *mut c_void) -> u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, connection: *mut u32) -> i32;
    fn IOServiceClose(connection: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOConnectCallStructMethod(
        connection: u32,
        selector: u32,
        input: *const Request,
        input_size: usize,
        output: *mut Request,
        output_size: *mut usize,
    ) -> i32;
    static mach_task_self_: u32;
}

struct Smc {
    connection: u32,
    keys: Vec<(&'static str, u32)>, // what it measures and its key
}

impl Drop for Smc {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.connection) };
    }
}

const FLOAT: u32 = u32::from_be_bytes(*b"flt ");

/// What a key measures. Apple publishes no list. Tp followed processor load and Tg graphics load
/// on an M5 Max; keys of other parts are left out rather than guessed.
fn part(key: [u8; 4]) -> Option<&'static str> {
    match &key {
        b"F0Ac" => Some("Fan 1"),
        b"F1Ac" => Some("Fan 2"),
        [b'T', b'p', ..] => Some("CPU"),
        [b'T', b'g', ..] => Some("GPU"),
        _ => None,
    }
}

impl Smc {
    fn open() -> Option<Self> {
        let mut smc = Smc {
            connection: 0,
            keys: vec![],
        };
        // SAFETY: matching consumes its dictionary; the service is released once opened.
        unsafe {
            let service = IOServiceGetMatchingService(0, IOServiceMatching(c"AppleSMC".as_ptr()));
            if service == 0 {
                return None;
            }
            let rc = IOServiceOpen(service, mach_task_self_, 0, &mut smc.connection);
            IOObjectRelease(service);
            if rc != 0 {
                return None;
            }
        }
        let count = u32::from_be_bytes(smc.read(u32::from_be_bytes(*b"#KEY"), 4)?);
        for index in 0..count.min(10_000) {
            let found = smc.call(Request {
                command: 8, // key at index
                index,
                ..Request::default()
            });
            let Some(key) = found.map(|r| r.key) else {
                continue;
            };
            let Some(name) = part(key.to_be_bytes()) else {
                continue;
            };
            let info = smc.call(Request {
                key,
                command: 9, // type and size
                ..Request::default()
            });
            if info.is_some_and(|i| i.kind == FLOAT && i.size == 4) {
                smc.keys.push((name, key));
            }
        }
        (!smc.keys.is_empty()).then_some(smc)
    }

    fn call(&self, input: Request) -> Option<Request> {
        let mut out = Request::default();
        let mut size = size_of::<Request>();
        // SAFETY: both records have the size passed along with them. Selector 2 handles one key.
        let rc = unsafe {
            IOConnectCallStructMethod(self.connection, 2, &input, size, &mut out, &mut size)
        };
        (rc == 0 && out.result == 0).then_some(out)
    }

    fn read(&self, key: u32, size: u32) -> Option<[u8; 4]> {
        let out = self.call(Request {
            key,
            size,
            command: 5, // value
            ..Request::default()
        })?;
        out.bytes[..4].try_into().ok()
    }
}

#[derive(Default)]
pub(super) struct Sensors {
    smc: Option<Option<Smc>>, // finding the keys is slow, so it happens once
}

impl Sensors {
    pub(super) fn sample(&mut self) -> Vec<Metric> {
        let Some(smc) = self.smc.get_or_insert_with(Smc::open) else {
            return vec![];
        };
        let read = |&(name, key): &(&'static str, u32)| {
            Some((name, f32::from_ne_bytes(smc.read(key, 4)?)))
        };
        metrics(&smc.keys.iter().filter_map(read).collect::<Vec<_>>())
    }
}

/// Dozens of unnamed spots per chip say little, so keep the hottest and the average.
fn metrics(values: &[(&str, f32)]) -> Vec<Metric> {
    let mut out = vec![];
    let mut add = |name: String, value: String| out.push(Metric { name, value });
    for chip in ["CPU", "GPU"] {
        // Spots that are switched off report zero or nonsense.
        let spots: Vec<f32> = values
            .iter()
            .filter(|(name, v)| *name == chip && (5. ..130.).contains(v))
            .map(|v| v.1)
            .collect();
        if !spots.is_empty() {
            let hottest = spots.iter().copied().fold(0., f32::max);
            let average = spots.iter().sum::<f32>() / spots.len() as f32;
            add(format!("{chip} · Hottest"), format!("{hottest:.1} °C"));
            add(format!("{chip} · Average"), format!("{average:.1} °C"));
        }
    }
    for (name, v) in values.iter().filter(|(name, _)| name.starts_with("Fan")) {
        if (0. ..20_000.).contains(v) {
            add((*name).into(), format!("{v:.0} RPM"));
        }
    }
    out
}

#[cfg(test)]
#[test]
fn spots_become_two_readings() {
    assert_eq!(size_of::<Request>(), 80);
    assert_eq!(part(*b"Tp0C"), Some("CPU"));
    assert_eq!(part(*b"TVDC"), None);
    let got = metrics(&[
        ("CPU", 40.),
        ("Fan 1", 1002.4),
        ("CPU", 60.),
        ("CPU", 0.),
        ("CPU", -9201.),
    ]);
    let got: Vec<_> = got.iter().map(|m| (&*m.name, &*m.value)).collect();
    assert_eq!(
        got,
        [
            ("CPU · Hottest", "60.0 °C"),
            ("CPU · Average", "50.0 °C"),
            ("Fan 1", "1002 RPM")
        ]
    );
}
