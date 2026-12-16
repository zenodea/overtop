use super::*;
use std::ffi::c_long;
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::PathBuf;

unsafe extern "C" {
    fn sysconf(name: i32) -> c_long;
    fn syscall(number: c_long, ...) -> c_long;
    fn sched_setaffinity(pid: i32, size: usize, mask: *const usize) -> i32;
}

fn field<'a>(status: &'a str, key: &str) -> Option<&'a str> {
    status
        .lines()
        .find_map(|s| s.strip_prefix(key))
        .map(str::trim)
}

// comm can contain spaces, ')' and even invalid UTF-8. Fields after it start with #3.
fn stat(line: &[u8]) -> Option<(u32, i32, i64)> {
    let rest = line.rsplit(|b| *b == b')').next()?;
    let mut fields = std::str::from_utf8(rest).ok()?.split_ascii_whitespace();
    let ppid = fields.nth(1)?.parse().ok()?;
    let nice = fields.nth(14)?.parse().ok()?;
    let ticks = fields.nth(2)?.parse().ok()?;
    Some((ppid, nice, ticks))
}

fn start_time(ticks: i64) -> Option<i64> {
    let mut system = String::new();
    File::open("/proc/stat")
        .ok()?
        .take(1 << 20)
        .read_to_string(&mut system)
        .ok()?;
    let boot: i64 = field(&system, "btime ")?.parse().ok()?;
    // SAFETY: _SC_CLK_TCK is 2 on Linux.
    let hz = unsafe { sysconf(2) } as i64;
    if hz <= 0 || ticks < 0 {
        return None;
    }
    boot.checked_add(ticks / hz)
}

struct Target {
    handle: File,
    dir: PathBuf,
    status: String,
    nice: i32,
}

fn target(p: &Process) -> Result<Target, String> {
    // Keep all reads and signals on the same proc directory, even across PID reuse.
    let handle = File::open(format!("/proc/{}", p.pid)).map_err(|_| STALE)?;
    let dir = PathBuf::from(format!("/proc/self/fd/{}", handle.as_raw_fd()));
    let (_, nice, ticks) = stat(&fs::read(dir.join("stat")).map_err(|_| STALE)?).ok_or(STALE)?;
    let start = start_time(ticks).ok_or(STALE)?;
    let status = fs::read_to_string(dir.join("status")).map_err(|_| STALE)?;
    if field(&status, "Tgid:").and_then(|v| v.parse().ok()) != Some(p.pid) {
        return Err(STALE.into());
    }
    verify(
        p,
        start,
        &fs::read_link(dir.join("exe")).map_err(|_| STALE)?,
    )?;
    Ok(Target {
        handle,
        dir,
        status,
        nice,
    })
}

pub fn details(p: &Process) -> Result<Vec<Metric>, String> {
    let t = target(p)?;
    let mut rows = Vec::new();
    for (key, label) in [
        ("Cpus_allowed_list:", "CPU affinity"),
        ("Threads:", "Threads"),
        ("VmHWM:", "Peak RSS"),
        ("VmSwap:", "Swap"),
    ] {
        if let Some(v) = field(&t.status, key) {
            rows.push(metric(label, v));
        }
    }
    for (dir, label) in [("fd", "Open files"), ("task", "Thread list")] {
        let Ok(entries) = fs::read_dir(t.dir.join(dir)) else {
            rows.push(metric(label, "Unavailable"));
            continue;
        };
        let before = rows.len();
        for (i, e) in entries.take(LIMIT + 1).enumerate() {
            if i == LIMIT {
                rows.push(metric(label, &format!("First {LIMIT} entries sampled")));
                break;
            }
            let Ok(e) = e else { continue };
            let id = e.file_name();
            let id = id.to_string_lossy();
            if dir == "fd" {
                if let Ok(path) = fs::read_link(e.path())
                    && path.is_absolute()
                {
                    rows.push(metric(format!("File {id}"), &path.to_string_lossy()));
                }
            } else if let Ok(s) = fs::read_to_string(e.path().join("status")) {
                let name = field(&s, "Name:").unwrap_or("?");
                let state = field(&s, "State:").unwrap_or("?");
                rows.push(metric(format!("Thread {id}"), &format!("{name} · {state}")));
            }
        }
        if rows.len() == before {
            rows.push(metric(label, "None visible"));
        }
    }
    Ok(rows)
}

fn unprivileged(status: &str, uid: u32) -> bool {
    let Some(ids) = field(status, "Uid:") else {
        return false;
    };
    ids.split_ascii_whitespace()
        .map(|s| s.parse::<u32>().ok())
        .eq([Some(uid); 4])
        && field(status, "CapPrm:").and_then(|v| u64::from_str_radix(v, 16).ok()) == Some(0)
}

type Mask = [usize; 1024 / usize::BITS as usize];
fn cpu_mask(list: &str) -> Result<Mask, String> {
    const INVALID: &str = "Expected CPU IDs 0–1023, e.g. 0,2-4";
    if list.len() > 4096 {
        return Err(INVALID.into());
    }
    let mut mask = [0; 1024 / usize::BITS as usize];
    for item in list.split(',').map(str::trim) {
        let (lo, hi) = item.split_once('-').unwrap_or((item, item));
        let lo = lo.parse::<usize>().map_err(|_| INVALID)?;
        let hi = hi.parse::<usize>().map_err(|_| INVALID)?;
        if hi >= 1024 || hi < lo {
            return Err(INVALID.into());
        }
        for cpu in lo..=hi {
            let bits = usize::BITS as usize;
            mask[cpu / bits] |= 1 << (cpu % bits);
        }
    }
    Ok(mask)
}

fn signal(handle: &File, action: &str) -> Result<String, String> {
    // Only use the syscall and signal numbers on matching Linux ABIs.
    if !cfg!(any(
        target_arch = "x86",
        target_arch = "arm",
        target_arch = "aarch64",
        all(target_arch = "x86_64", target_pointer_width = "64"),
        target_arch = "riscv64",
        target_arch = "loongarch64",
        target_arch = "powerpc64",
        target_arch = "s390x"
    )) {
        return Err("Process signals unavailable on this architecture".into());
    }
    let (sig, msg) = match action {
        "pause" => (19, "SIGSTOP sent"),
        "resume" => (18, "SIGCONT sent"),
        "terminate" => (15, "SIGTERM sent"),
        "kill" => (9, "SIGKILL sent"),
        _ => return Err("Unknown process action".into()),
    };
    // SAFETY: pidfd_send_signal accepts an open /proc/PID directory, null siginfo and zero flags.
    // Do not fall back to kill(pid) on old kernels; that can signal a recycled PID.
    let result = unsafe { syscall(424, handle.as_raw_fd(), sig, std::ptr::null::<u8>(), 0u32) };
    checked(result as i32, msg)
}

pub fn apply(p: &Process, action: &str) -> Result<String, String> {
    let mask = action.strip_prefix("affinity:").map(cpu_mask).transpose()?;
    if fs::read_link("/proc/self").ok() != Some(PathBuf::from(std::process::id().to_string())) {
        return Err("Cannot verify PID namespace".into());
    }
    let uid = guard(p, |pid| {
        Some(stat(&fs::read(format!("/proc/{pid}/stat")).ok()?)?.0)
    })?;
    let t = target(p)?;
    if !unprivileged(&t.status, uid) {
        return Err(OWNER.into());
    }
    // Scheduling uses numeric thread IDs, not pidfds. Act only on the just-verified leader.
    if let Some(mask) = mask {
        // SAFETY: the mask is a live, initialized array of native words of the supplied size.
        let result = unsafe { sched_setaffinity(p.pid as i32, size_of_val(&mask), mask.as_ptr()) };
        checked(result, "Main-thread CPU affinity updated")?;
        let s = fs::read_to_string(t.dir.join("status")).unwrap_or_default();
        let actual = field(&s, "Cpus_allowed_list:").unwrap_or("updated");
        Ok(format!("Main-thread CPU affinity: {actual}"))
    } else if matches!(action, "nice+" | "nice-") {
        nice(p.pid, t.nice, action).map(|s| format!("{s} (main thread)"))
    } else {
        signal(&t.handle, action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn robust_stat_and_ownership() {
        let line = b"1 (a) \xff ) S 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 -3 20 21 202";
        assert_eq!(stat(line), Some((4, -3, 202)));
        let s = "Uid:\t9 9 9 9\nCapPrm:\t0000";
        assert!(unprivileged(s, 9));
        assert!(!unprivileged(s, 8));
        assert!(!unprivileged(&s.replace("0000", "0001"), 9));
        assert!(!unprivileged(&s.replace("9 9", "9 0"), 9));
        assert!(!unprivileged("Uid: 9", 9));
    }

    #[test]
    fn affinity_ranges_across_words() {
        let mask = cpu_mask("0, 2-4,64,1023").unwrap();
        assert_eq!(mask[0], 29);
        assert_eq!(mask[64 / usize::BITS as usize], 1);
        assert_eq!(mask.last().unwrap().leading_zeros(), 0);
        for list in [
            "",
            "-1",
            "12,",
            "x",
            "2-1",
            "1024",
            "1-99999999999999999999",
        ] {
            assert!(cpu_mask(list).is_err());
        }
    }

    #[test]
    fn bounded_live_metadata_without_signals() {
        let (_, _, ticks) = stat(&fs::read("/proc/self/stat").unwrap()).unwrap();
        let mut p = Process {
            pid: std::process::id(),
            start: start_time(ticks).unwrap(),
            exe: fs::read_link("/proc/self/exe")
                .unwrap()
                .to_string_lossy()
                .into(),
            ..Process::default()
        };
        let metrics = details(&p).unwrap();
        assert!(metrics.len() <= 4 + 2 * (LIMIT + 1));
        assert!(metrics.iter().any(|m| m.name.starts_with("Thread ")));
        assert!(metrics.iter().any(|m| m.name == "CPU affinity"));
        p.start -= 1;
        assert!(details(&p).is_err());
    }
}
