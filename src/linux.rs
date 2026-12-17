//! Read-only Linux samples. A missing baseline or a reset counter is not zero activity.
use crate::model::*;
use std::{
    collections::HashMap,
    ffi::{c_int, c_long},
    fs,
    path::Path,
    time::Instant,
};

mod gpu;

unsafe extern "C" {
    fn sysconf(name: c_int) -> c_long;
    fn getpagesize() -> c_int;
}

#[derive(Default)]
pub struct Collector {
    last: Option<Instant>,
    cpu: HashMap<String, (u64, u64)>,
    tasks: HashMap<(u32, u64), Counters>,
    disks: HashMap<String, Io>,
    drm: gpu::Clients,
}

struct Counters {
    ticks: u64,
    io: Option<Io>,
}

type Io = (u64, u64);

fn text(path: impl AsRef<Path>) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_owned())
}

fn entries(path: impl AsRef<Path>) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(path).into_iter().flatten().flatten()
}

fn field<'a>(data: &'a str, key: &str) -> Option<&'a str> {
    data.lines()
        .find_map(|line| line.strip_prefix(key))
        .map(str::trim)
}

fn number(value: &str) -> Option<u64> {
    value.split_whitespace().next()?.parse().ok()
}

fn rate(old: u64, new: u64, seconds: f64) -> Option<u64> {
    let delta = new.checked_sub(old)?;
    (seconds > 0.0).then(|| (delta as f64 / seconds).round() as u64)
}

impl Collector {
    pub fn sample(&mut self, s: &mut Snapshot, _cfg: &Settings, _events: &mut Vec<Event>) {
        let now = Instant::now();
        let elapsed = self
            .last
            .replace(now)
            .map_or(0., |t| (now - t).as_secs_f64());
        let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
        let mut h = Hardware::default();
        self.cpu(&stat, &mut h);
        let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        memory(&info, &mut h);
        if let Some(free) = field(&info, "MemFree:").and_then(number) {
            s.system.push(Metric {
                name: "Memory · Free".into(),
                value: format!("{} bytes", free * 1024),
            });
        }
        let info = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        for path in drives(&info).into_iter().take(8) {
            if let Some((used, total)) = space(&path).filter(|v| v.1 > 0) {
                s.system.push(Metric {
                    name: format!("Storage · {path}"),
                    value: format!("{used} of {total} bytes"),
                });
            }
        }
        h.uptime = text("/proc/uptime")
            .and_then(|v| v.split('.').next()?.parse().ok())
            .unwrap_or_default();
        h.load = text("/proc/loadavg")
            .unwrap_or_default()
            .split_whitespace()
            .take(3)
            .filter_map(|v| v.parse().ok())
            .collect();
        h.mhz = frequency();
        h.sensors = sensors();
        self.disk(&mut h, elapsed);
        let missing = [
            (self.cpu.is_empty(), "CPU"),
            (h.ram_total == 0, "RAM"),
            (h.disk_total.is_none(), "root size"),
            (self.disks.is_empty(), "disk counters"),
            (h.mhz.is_none(), "frequency"),
            (h.sensors.is_empty(), "sensors"),
        ]
        .into_iter()
        .filter_map(|(absent, name)| absent.then_some(name))
        .collect::<Vec<_>>();
        let mut detail = "Disk usage: /; I/O: whole devices; rates need two samples".to_owned();
        if !missing.is_empty() {
            detail.push_str(&format!(". Missing: {}", missing.join(", ")));
        }
        s.hardware = h;
        s.source(
            "Hardware",
            if missing.is_empty() { "ok" } else { "partial" },
            detail,
        );
        let boot = field(&stat, "btime ").and_then(number);
        self.processes(s, boot, elapsed);
        self.drm = gpu::sample(s, &self.drm, elapsed);
    }

    fn cpu(&mut self, stat: &str, h: &mut Hardware) {
        let old = std::mem::take(&mut self.cpu);
        let mut cores = Some(Vec::new());
        for line in stat.lines().take_while(|l| l.starts_with("cpu")) {
            let mut fields = line.split_whitespace();
            let Some(id) = fields.next() else { continue };
            // guest and guest_nice are already included in user and nice.
            let ticks: Vec<u64> = fields.take(8).filter_map(|n| n.parse().ok()).collect();
            if ticks.len() < 5 {
                continue;
            }
            let total = ticks.iter().sum::<u64>();
            let idle = ticks[3] + ticks[4];
            self.cpu.insert(id.to_owned(), (total, idle));
            let pct = old.get(id).and_then(|&(prev, prev_idle)| {
                let dt = total.checked_sub(prev)?;
                let busy = dt.saturating_sub(idle.saturating_sub(prev_idle));
                (dt > 0).then(|| busy as f64 * 100. / dt as f64)
            });
            if id == "cpu" {
                h.cpu = pct;
            } else if let Some(value) = pct {
                if let Some(v) = &mut cores {
                    v.push(value);
                }
            } else {
                // Don't shift subsequent core indices if one lacks a baseline.
                cores = None;
            }
        }
        h.cores = cores.unwrap_or_default();
    }

    fn processes(&mut self, s: &mut Snapshot, boot: Option<u64>, elapsed: f64) {
        let old = std::mem::take(&mut self.tasks);
        s.processes.clear();
        // SAFETY: Linux _SC_CLK_TCK = 2; neither libc call takes pointers.
        let (hz, page) = unsafe { (sysconf(2), getpagesize()) };
        if let Some(boot) = boot
            && hz > 0
            && page > 0
        {
            for dir in entries("/proc") {
                if dir.file_name().to_string_lossy().parse::<u32>().is_err() {
                    continue;
                }
                let root = dir.path();
                let Ok(raw) = fs::read(root.join("stat")) else {
                    continue;
                };
                let Some((mut p, started, ticks)) =
                    process_stat(&String::from_utf8_lossy(&raw), boot, hz as u64, page as u64)
                else {
                    continue;
                };
                p.exe = fs::read_link(root.join("exe"))
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Ok(status) = fs::read(root.join("status")) {
                    p.user = field(&String::from_utf8_lossy(&status), "Uid:")
                        .and_then(|v| v.split_whitespace().nth(1))
                        .unwrap_or_default()
                        .to_owned();
                }
                let io = fs::read_to_string(root.join("io")).ok().and_then(|v| {
                    Some((
                        number(field(&v, "read_bytes:")?)?,
                        number(field(&v, "write_bytes:")?)?,
                    ))
                });
                // PID alone (or even start rounded to seconds) can be reused.
                let key = (p.pid, started);
                if let Some(prev) = old.get(&key)
                    && elapsed > 0.
                {
                    p.cpu = ticks
                        .checked_sub(prev.ticks)
                        .map(|dt| 100. * dt as f64 / (hz as f64 * elapsed));
                    if let (Some(a), Some(b)) = (prev.io, io) {
                        p.read_bps = rate(a.0, b.0, elapsed);
                        p.write_bps = rate(a.1, b.1, elapsed);
                    }
                }
                self.tasks.insert(key, Counters { ticks, io });
                s.processes.push(p);
            }
        }
        s.processes.sort_unstable_by_key(|p| p.pid);
        let count = s.processes.len();
        let io_count = self.tasks.values().filter(|c| c.io.is_some()).count();
        let state = if count == 0 {
            "unavailable"
        } else if io_count < count {
            "partial"
        } else {
            "ok"
        };
        s.source("Processes", state, format!("{count} visible PIDs; I/O readable for {io_count}. CPU: 100% per logical core. Other users' paths and counters may be hidden."));
    }

    fn disk(&mut self, h: &mut Hardware, elapsed: f64) {
        if let Some((used, total)) = space("/") {
            h.disk_used = Some(used);
            h.disk_total = Some(total);
        }
        let old = std::mem::take(&mut self.disks);
        // Exclude partitions and stacked virtual devices (dm, loop, md) to avoid double counting.
        for dir in entries("/sys/block") {
            let root = dir.path();
            if !root.join("device").exists() {
                continue;
            }
            let Some(stats) = text(root.join("stat")) else {
                continue;
            };
            let mut fields = stats.split_whitespace();
            if let (Some(r), Some(w)) = (
                fields.nth(2).and_then(number),
                fields.nth(3).and_then(number),
            ) {
                self.disks
                    .insert(dir.file_name().to_string_lossy().into_owned(), (r, w));
            }
        }
        if !self.disks.is_empty() && old.len() == self.disks.len() {
            let delta = self
                .disks
                .iter()
                .try_fold((0u64, 0u64), |(read, written), (name, now)| {
                    let prev = old.get(name)?;
                    Some((
                        read + now.0.checked_sub(prev.0)?,
                        written + now.1.checked_sub(prev.1)?,
                    ))
                });
            if let Some((r, w)) = delta {
                // Linux block stats count 512-byte sectors, regardless of native block size.
                h.read_bps = rate(0, r * 512, elapsed);
                h.write_bps = rate(0, w * 512, elapsed);
            }
        }
    }
}

fn process_stat(raw: &str, boot: u64, hz: u64, page: u64) -> Option<(Process, u64, u64)> {
    // comm is unescaped and may itself contain spaces, parentheses and newlines.
    let (pid, rest) = raw.split_once('(')?;
    let (name, rest) = rest.rsplit_once(')')?;
    let f: Vec<_> = rest.split_whitespace().take(22).collect(); // starts at field 3 (state)
    if f.len() < 22 {
        return None;
    }
    let ticks = number(f[11])? + number(f[12])?;
    let started = number(f[19])?;
    let p = Process {
        pid: pid.trim().parse().ok()?,
        name: name.into(),
        state: f[0].into(),
        ppid: f[1].parse().ok()?,
        nice: f[16].parse().ok()?,
        threads: f[17].parse().ok()?,
        start: (boot + started / hz) as i64,
        virtual_mem: number(f[20])?,
        ram: f[21].parse::<i64>().ok()?.max(0) as u64 * page,
        ..Process::default()
    };
    Some((p, started, ticks))
}

fn memory(data: &str, h: &mut Hardware) {
    let bytes = |key| Some(number(field(data, key)?)? * 1024);
    h.ram_total = bytes("MemTotal:").unwrap_or_default();
    h.ram_used = h.ram_total.saturating_sub(
        bytes("MemAvailable:")
            .or_else(|| bytes("MemFree:"))
            .unwrap_or_default(),
    );
    h.cached = bytes("Cached:");
    h.swap_total = bytes("SwapTotal:").unwrap_or_default();
    h.swap_used = h
        .swap_total
        .saturating_sub(bytes("SwapFree:").unwrap_or_default());
}

fn frequency() -> Option<u64> {
    let mhz: Vec<f64> = fs::read_to_string("/proc/cpuinfo")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            l.strip_prefix("cpu MHz")?
                .split_once(':')?
                .1
                .trim()
                .parse()
                .ok()
        })
        .collect();
    if !mhz.is_empty() {
        return Some((mhz.iter().sum::<f64>() / mhz.len() as f64).round() as u64);
    }
    Some(
        number(&text(
            "/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
        )?)? / 1000,
    )
}

/// Where each local drive is mounted. Network drives are left out: asking a lost one for its
/// size can hang. A drive that is mounted more than once counts once, at its shortest path.
fn drives(info: &str) -> Vec<String> {
    let mut all: Vec<(String, &str)> = info
        .lines()
        .filter_map(|l| {
            let (mount, device) = l.split_once(" - ")?;
            let mut device = device.split(' ');
            let (kind, source) = (device.next()?, device.next()?);
            let real = source.starts_with("/dev/") && !source.starts_with("/dev/loop");
            let path = mount.split(' ').nth(4)?.replace("\\040", " ");
            (real && !matches!(kind, "squashfs" | "devtmpfs")).then_some((path, source))
        })
        .collect();
    all.sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
    let mut seen = std::collections::HashSet::new();
    all.retain(|v| seen.insert(v.1));
    all.into_iter().map(|v| v.0).collect()
}

/// Used and total bytes of the drive a path is on.
fn space(path: &str) -> Option<(u64, u64)> {
    // Linux statvfs starts with bsize, frsize, blocks, bfree. 32-bit libc ABIs differ.
    #[cfg(target_pointer_width = "64")]
    {
        unsafe extern "C" {
            fn statvfs(path: *const std::ffi::c_char, buf: *mut u64) -> c_int;
        }
        let path = std::ffi::CString::new(path).ok()?;
        let mut buf = [0u64; 32];
        // SAFETY: NUL-terminated path, aligned storage exceeds Linux glibc/musl statvfs.
        if unsafe { statvfs(path.as_ptr(), buf.as_mut_ptr()) } == 0 {
            return Some((
                buf[2].checked_sub(buf[3])?.checked_mul(buf[1])?,
                buf[2].checked_mul(buf[1])?,
            ));
        }
    }
    None
}

fn sensors() -> Vec<Metric> {
    let mut out = vec![];
    for supply in entries("/sys/class/power_supply") {
        let path = supply.path();
        if text(path.join("type")).as_deref() != Some("Battery") {
            continue;
        }
        if let Some(percent) = text(path.join("capacity")).and_then(|v| number(&v)) {
            let status = text(path.join("status")).unwrap_or_default();
            out.push(Metric {
                name: format!("Battery {}", supply.file_name().to_string_lossy()),
                value: format!("{percent}% {status}"),
            });
        }
    }
    let mut temperatures = 0;
    for hwmon in entries("/sys/class/hwmon") {
        let path = hwmon.path();
        let Some(chip) = text(path.join("name")) else {
            continue;
        };
        for sensor in entries(&path) {
            let file = sensor.file_name();
            let Some(id) = file.to_str().and_then(|v| v.strip_suffix("_input")) else {
                continue;
            };
            if !id.starts_with("temp") && !id.starts_with("fan") {
                continue;
            }
            let Some(raw) = text(sensor.path()).and_then(|v| v.parse::<i64>().ok()) else {
                continue;
            };
            let label = text(path.join(format!("{id}_label"))).unwrap_or_else(|| id.to_owned());
            let value = if id.starts_with("temp") {
                temperatures += 1;
                format!("{:.1} °C", raw as f64 / 1000.)
            } else {
                format!("{raw} RPM")
            };
            out.push(Metric {
                name: format!("{chip} · {label}"),
                value,
            });
        }
    }
    if temperatures == 0 {
        for zone in entries("/sys/class/thermal") {
            let path = zone.path();
            if let (Some(name), Some(raw)) = (
                text(path.join("type")),
                text(path.join("temp")).and_then(|v| v.parse::<i64>().ok()),
            ) {
                out.push(Metric {
                    name,
                    value: format!("{:.1} °C", raw as f64 / 1000.),
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_local_drive_is_listed_once() {
        let info = "\
22 1 0:20 / /proc rw - proc proc rw
30 1 0:30 /@home /home rw shared:1 - btrfs /dev/dm-1 rw
29 1 0:30 /@ / rw shared:1 - btrfs /dev/dm-1 rw
31 1 259:1 / /efi rw shared:2 - vfat /dev/nvme0n1p1 rw
32 1 8:1 / /mnt/My\\040Disk rw - ext4 /dev/sda1 rw
33 1 7:0 / /snap/core ro - squashfs /dev/loop0 ro
34 1 0:50 / /mnt/nas rw - nfs4 192.0.2.1:/share rw";
        assert_eq!(drives(info), ["/", "/efi", "/mnt/My Disk"]);
    }

    #[test]
    fn stat_uses_kernel_field_numbers_even_for_unusual_names() {
        let stat =
            "51 (a) b\n(c) S 50 51 51 0 -1 0 0 0 0 0 33 7 10 11 20 -5 4 0 1250 1048576 100 888";
        let (p, start_ticks, cpu_ticks) = process_stat(stat, 10000, 100, 4096).unwrap();
        assert_eq!((p.pid, p.ppid, p.start), (51, 50, 10012));
        assert_eq!(p.name, "a) b\n(c");
        assert_eq!((start_ticks, cpu_ticks), (1250, 40));
        assert_eq!((p.nice, p.threads), (-5, 4));
        assert_eq!((p.virtual_mem, p.ram), (1048576, 409600));
        assert!(process_stat("51 (exited) Z", 1, 100, 4096).is_none());
    }

    #[test]
    fn cpu_deltas_exclude_guests_and_iowait_and_handle_reset() {
        let mut collector = Collector::default();
        let mut h = Hardware::default();
        let first = "cpu 20 0 0 80 0 0 0 0 10 0\ncpu0 10 0 0 40 0 0 0 0\ncpu1 10 0 0 40 0 0 0 0";
        collector.cpu(first, &mut h);
        assert!(h.cpu.is_none() && h.cores.is_empty());
        collector.cpu(
            "cpu 40 0 5 145 10 0 0 0 20 0\ncpu0 30 0 0 60 10 0 0 0\ncpu1 10 0 5 85 0 0 0 0",
            &mut h,
        );
        assert_eq!(h.cpu, Some(25.));
        assert_eq!(h.cores, vec![40., 10.]);
        collector.cpu(first, &mut h);
        assert!(h.cpu.is_none() && h.cores.is_empty());
        assert_eq!(rate(100, 200, 2.), Some(50));
        assert_eq!(rate(200, 100, 2.), None);
        assert_eq!(rate(100, 100, 0.), None);
    }

    #[test]
    fn memory_uses_available_not_free() {
        let mut h = Hardware::default();
        memory(
            "MemTotal: 100 kB\nMemFree: 10 kB\nMemAvailable: 40 kB\nCached: 20 kB\nSwapTotal: 50 kB\nSwapFree: 25 kB",
            &mut h,
        );
        assert_eq!(
            (h.ram_used, h.swap_used, h.cached),
            (60 * 1024, 25 * 1024, Some(20 * 1024))
        );
    }

    #[test]
    #[ignore = "requires live Linux procfs"]
    fn live_sample() {
        let mut collector = Collector::default();
        for i in 0..2 {
            let timer = Instant::now();
            let mut s = Snapshot {
                at: now(),
                ..Snapshot::default()
            };
            collector.sample(&mut s, &Settings::default(), &mut vec![]);
            let p = s.process(std::process::id()).unwrap();
            let h = &s.hardware;
            eprintln!(
                "{:?}: {} processes, {} with GPU, {} cores, {} sensors, CPU {:?}, GPU {:?}, root {:?}/{:?}, disk {:?} R/s {:?} W/s",
                timer.elapsed(),
                s.processes.len(),
                s.processes.iter().filter(|p| p.gpu.is_some()).count(),
                h.cores.len(),
                h.sensors.len(),
                h.cpu,
                h.gpu,
                h.disk_used,
                h.disk_total,
                h.read_bps,
                h.write_bps
            );
            assert!(p.start > 0 && p.start <= s.at + 1 && p.start >= s.at - h.uptime as i64 - 1);
            assert!(!p.exe.is_empty() && !p.user.is_empty());
            assert!(h.ram_total > 0 && h.ram_used <= h.ram_total);
            if i == 0 {
                assert!(p.cpu.is_none() && h.cpu.is_none() && h.read_bps.is_none());
                std::thread::sleep(std::time::Duration::from_millis(250));
            } else {
                assert!(p.cpu.is_some() && h.cpu.is_some() && !h.cores.is_empty());
                assert!(h.cores.iter().all(|v| (0.0..=100.).contains(v)));
                assert!(h.gpu.is_none_or(|v| (0.0..=100.).contains(&v)));
            }
        }
    }
}
