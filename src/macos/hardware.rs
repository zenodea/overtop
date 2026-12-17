use super::*;
use std::{
    ffi::{CStr, c_char, c_void},
    ptr,
};

// Stable prefix of <mach/vm_statistics.h> vm_statistics64 through REV1.
#[repr(C)]
#[derive(Default)]
struct Vm {
    free_active_inactive: [u32; 3],
    wired: u32,
    events: [u64; 9],
    purgeable: u32,
    speculative: u32,
    compression_events: [u64; 4],
    compressed: u32,
    throttled: u32,
    external: u32,
    internal: u32,
    uncompressed: u64,
}

unsafe extern "C" {
    fn sysctlbyname(
        name: *const c_char,
        out: *mut c_void,
        size: *mut usize,
        new: *mut c_void,
        len: usize,
    ) -> i32;
    fn getpagesize() -> i32;
    fn getloadavg(out: *mut f64, count: i32) -> i32;
    fn mach_host_self() -> u32;
    static mach_task_self_: u32;
    fn mach_port_deallocate(task: u32, port: u32) -> i32;
    fn host_statistics64(host: u32, flavor: i32, stats: *mut Vm, words: *mut u32) -> i32;
    fn host_processor_info(
        host: u32,
        flavor: i32,
        cpus: *mut u32,
        data: *mut *mut [u32; 4],
        words: *mut u32,
    ) -> i32;
    fn vm_deallocate(task: u32, addr: usize, size: usize) -> i32;
}

fn sysctl<const N: usize>(key: &CStr) -> Option<([u8; N], usize)> {
    let mut bytes = [0; N];
    let mut len = N;
    let rc = unsafe {
        sysctlbyname(
            key.as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len <= N).then_some((bytes, len))
}

fn ticks(host: u32) -> Vec<[u32; 4]> {
    let (mut data, mut count, mut words) = (ptr::null_mut(), 0, 0);
    // PROCESSOR_CPU_LOAD_INFO returns a caller-owned array of user/system/idle/nice ticks.
    let rc = unsafe { host_processor_info(host, 2, &mut count, &mut data, &mut words) };
    if rc != 0 || data.is_null() {
        return vec![];
    }
    let result = if words == count.saturating_mul(4) {
        unsafe { std::slice::from_raw_parts(data, count as usize) }.to_vec()
    } else {
        vec![]
    };
    unsafe {
        vm_deallocate(mach_task_self_, data as usize, words as usize * 4);
    }
    result
}

fn cpu_usage(h: &mut Hardware, ticks: &[[u32; 4]], prev: &[[u32; 4]]) {
    if ticks.len() != prev.len() || ticks.is_empty() {
        return;
    }
    let (mut total, mut busy) = (0u64, 0u64);
    for (new, old) in ticks.iter().zip(prev) {
        let delta: [u64; 4] = std::array::from_fn(|i| new[i].wrapping_sub(old[i]) as u64);
        let all = delta.iter().sum::<u64>();
        if all == 0 {
            // A parked core may have no ticks; don't invent its load or lose the aggregate.
            continue;
        }
        total += all;
        busy += all - delta[2];
        h.cores.push((all - delta[2]) as f64 * 100. / all as f64);
    }
    if h.cores.len() != ticks.len() {
        h.cores.clear();
    }
    if total != 0 {
        h.cpu = Some(busy as f64 * 100. / total as f64);
    }
}

fn disk(out: &str) -> Option<(u64, u64)> {
    let mut columns = out.lines().nth(1)?.split_whitespace().skip(1);
    let total = columns.next()?.parse::<u64>().ok()?.checked_mul(1024)?;
    let used = columns.next()?.parse::<u64>().ok()?.checked_mul(1024)?;
    (used <= total).then_some((total, used))
}

/// The number after "key"= in a line of ioreg output.
fn number(line: &str, key: &str) -> Option<u64> {
    let rest = line.split_once(&format!("\"{key}\"="))?.1;
    let end = rest.find(|c: char| !c.is_ascii_digit());
    rest[..end.unwrap_or(rest.len())].parse().ok()
}

/// The busiest graphics chip, in percent.
fn gpu(out: &str) -> Option<f64> {
    out.lines()
        .filter_map(|line| number(line, "Device Utilization %"))
        .max()
        .map(|v| v.min(100) as f64)
}

/// Bytes read and written per whole device. Disk images are left out, because their traffic also
/// reaches the disk that holds the file.
fn drives(out: &str) -> HashMap<String, [u64; 2]> {
    out.split("+-o IOBlockStorageDriver ")
        .skip(1)
        .filter(|driver| {
            !driver.lines().any(|line| {
                let line = line.to_lowercase();
                line.contains("+-o") && (line.contains("udif") || line.contains("disk image"))
            })
        })
        .filter_map(|driver| {
            let id = driver.split_once(" id ")?.1.split(',').next()?;
            let stats = driver.lines().find(|l| l.contains("\"Statistics\" ="))?;
            let bytes = [
                number(stats, "Bytes (Read)")?,
                number(stats, "Bytes (Write)")?,
            ];
            Some((id.to_owned(), bytes))
        })
        .collect()
}

fn ioreg(class: &str, depth: &str) -> Result<String, String> {
    output("/usr/sbin/ioreg", &["-r", "-c", class, "-d", depth, "-w0"])
}

pub(super) fn sample(
    s: &mut Snapshot,
    prev: &mut Vec<[u32; 4]>,
    io: &mut HashMap<String, [u64; 2]>,
    elapsed: Option<f64>,
) {
    let h = &mut s.hardware;
    let host = unsafe { mach_host_self() };
    let new = ticks(host);
    cpu_usage(h, &new, prev);
    *prev = new;
    let mut vm = Vm::default();
    let mut words = (size_of::<Vm>() / 4) as u32;
    let rc = unsafe { host_statistics64(host, 4, &mut vm, &mut words) }; // HOST_VM_INFO64
    unsafe {
        mach_port_deallocate(mach_task_self_, host);
    }
    if let Some((bytes, 8)) = sysctl::<8>(c"hw.memsize")
        && rc == 0
        && words >= 36
    {
        let pages = u64::from(vm.internal.saturating_sub(vm.purgeable))
            + u64::from(vm.wired)
            + u64::from(vm.compressed);
        let page_size = unsafe { getpagesize() } as u64;
        h.ram_total = u64::from_ne_bytes(bytes);
        h.ram_used = pages * page_size;
        h.cached = Some((u64::from(vm.external) + u64::from(vm.purgeable)) * page_size);
    }
    // Darwin xsw_usage starts with three 64-bit byte counters: total, available, used.
    let swap = sysctl::<32>(c"vm.swapusage");
    if let Some((bytes, 32)) = swap {
        h.swap_total = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
        h.swap_used = u64::from_ne_bytes(bytes[16..24].try_into().unwrap());
    }
    if let Some((bytes, 16)) = sysctl::<16>(c"kern.boottime") {
        h.uptime =
            s.at.saturating_sub(i64::from_ne_bytes(bytes[..8].try_into().unwrap()))
                .max(0) as u64;
    }
    let mut load = [0.; 3];
    if unsafe { getloadavg(load.as_mut_ptr(), 3) } == 3 {
        h.load = load.into();
    }
    let path = if std::path::Path::new("/System/Volumes/Data").exists() {
        "/System/Volumes/Data"
    } else {
        "/"
    };
    if let Some((total, used)) = output("/bin/df", &["-kP", path])
        .ok()
        .and_then(|out| disk(&out))
    {
        h.disk_total = Some(total);
        h.disk_used = Some(used);
    }
    h.gpu = ioreg("IOAccelerator", "1").ok().and_then(|out| gpu(&out));
    let new =
        ioreg("IOBlockStorageDriver", "2").map_or_else(|_| HashMap::new(), |out| drives(&out));
    for (id, bytes) in &new {
        let Some(old) = io.get(id) else { continue };
        for (i, total) in [&mut h.read_bps, &mut h.write_bps].into_iter().enumerate() {
            if let Some(bps) = rate(bytes[i], old[i], elapsed) {
                *total = Some(total.unwrap_or(0).saturating_add(bps));
            }
        }
    }
    *io = new;
    let detail = if h.ram_total == 0 {
        "VM statistics unavailable"
    } else if prev.is_empty() {
        "CPU counters unavailable"
    } else if !matches!(swap, Some((_, 32))) {
        "Swap usage unavailable"
    } else if h.disk_total.is_none() {
        "Disk capacity unavailable"
    } else if h.gpu.is_none() {
        "GPU load unavailable"
    } else if io.is_empty() {
        "Whole-disk I/O unavailable"
    } else {
        "Mach CPU/VM; df data volume; ioreg GPU load and disk I/O; SMC temperatures and fans where recognized"
    };
    s.source("Hardware", "partial", detail);
    for (name, key) in [
        ("macOS", c"kern.osproductversion"),
        ("Darwin", c"kern.osrelease"),
        ("Model", c"hw.model"),
        ("CPU", c"machdep.cpu.brand_string"),
    ] {
        if let Some((bytes, n)) = sysctl::<256>(key) {
            let value = String::from_utf8_lossy(&bytes[..n])
                .trim_end_matches('\0')
                .to_owned();
            s.system.push(Metric {
                name: name.into(),
                value,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mach_ticks_and_kib() {
        let mut h = Hardware::default();
        cpu_usage(&mut h, &[[5, 2, 3, 0]], &[]);
        assert_eq!(h.cpu, None);
        cpu_usage(&mut h, &[[5, 2, 3, 0], [0, 0, 10, 0]], &[[0; 4]; 2]);
        assert_eq!(h.cores, [70., 0.]);
        assert_eq!(h.cpu, Some(35.));
        let mut h = Hardware::default();
        cpu_usage(&mut h, &[[1, 0, 1, 0], [0; 4]], &[[0; 4]; 2]);
        assert_eq!(h.cpu, Some(50.));
        assert!(h.cores.is_empty());
        assert_eq!(
            disk("header\n/dev/disk3 100 55 45 55% /"),
            Some((102400, 56320))
        );
        assert_eq!(disk("oops"), None);
    }
    #[test]
    fn ioreg_gpu_and_drives() {
        let stats =
            r#""PerformanceStatistics" = {"Tiler Utilization %"=6,"Device Utilization %"=8}"#;
        assert_eq!(gpu(stats), Some(8.));
        assert_eq!(gpu("{}"), None);
        let out = r#"
+-o IOBlockStorageDriver  <class IOBlockStorageDriver, id 0x1, registered>
  | {
  |   "Statistics" = {"Operations (Write)"=9,"Bytes (Read)"=400,"Bytes (Write)"=28}
  | }
  +-o APPLE SSD Media  <class IOMedia, id 0x2, registered>
+-o IOBlockStorageDriver  <class IOBlockStorageDriver, id 0x3, registered>
  | {
  |   "Statistics" = {"Bytes (Read)"=7,"Bytes (Write)"=0}
  | }
  +-o Apple UDIF read-only compressed (zlib) Media  <class IOMedia, id 0x4, registered>
"#;
        assert_eq!(drives(out), HashMap::from([("0x1".into(), [400, 28])]));
        assert!(drives("").is_empty());
    }
}
