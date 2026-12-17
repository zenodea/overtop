use super::*;
use std::ffi::{c_char, c_void};

// <sys/proc_info.h>, <sys/resource.h>; fields not consulted retain their ABI sizes.
#[repr(C)]
#[derive(Default)]
struct BsdInfo {
    flags_status_exit: [u32; 3],
    pid: u32,
    ppid: u32,
    uid: u32,
    gid: u32,
    ruid: u32,
    rgid: u32,
    svuid: u32,
    svgid: u32,
    reserved: u32,
    comm: [u8; 16],
    name: [u8; 32],
    files_and_groups: [u32; 5],
    nice: i32,
    start: i64,
    micros: u64,
}

#[repr(C)]
#[derive(Default)]
struct TaskInfo {
    memory_and_times: [u64; 6],
    counters: [i32; 9],
    threads: i32,
    running_priority: [i32; 2],
}

#[repr(C)]
#[derive(Default)]
struct UsageV2 {
    uuid: [u8; 16],
    counters: [u64; 16],
    bytes: [u64; 2],
}

unsafe extern "C" {
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, buffersize: i32) -> i32;
    fn proc_pidpath(pid: i32, buffer: *mut c_void, size: u32) -> i32;
    fn proc_name(pid: i32, buffer: *mut c_void, size: u32) -> i32;
    fn proc_pid_rusage(pid: i32, flavor: i32, info: *mut UsageV2) -> i32;
    fn timegm(tm: *mut Tm) -> i64;
}

fn path(pid: i32) -> Option<String> {
    let mut buf = [0u8; 4096];
    let n = unsafe { proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let exe = std::str::from_utf8(buf.get(..n as usize)?).ok()?;
    exe.starts_with('/').then(|| exe.to_string())
}

fn bsd_info(pid: i32) -> Option<BsdInfo> {
    let mut info = BsdInfo::default();
    let size = size_of::<BsdInfo>() as i32;
    let n = unsafe { proc_pidinfo(pid, 3, 0, (&raw mut info).cast(), size) }; // PROC_PIDTBSDINFO
    (n == size
        && info.pid == pid as u32
        && info.start > 0
        && info.uid == info.ruid
        && info.uid == info.svuid)
        .then_some(info)
}

/// Recheck credentials and high-resolution birth time across the separate path lookup.
pub(crate) fn identity(pid: u32) -> Option<(u32, u32, i64, String, i32)> {
    let pid = i32::try_from(pid).ok().filter(|&pid| pid > 0)?;
    let first = bsd_info(pid)?;
    let exe = path(pid)?;
    let last = bsd_info(pid)?;
    (first.start == last.start && first.micros == last.micros && first.uid == last.uid)
        .then_some((last.ppid, last.uid, last.start, exe, last.nice))
}

// BSD struct tm. ps uses strftime("%c"); force UTC and C locale in output().
#[repr(C)]
#[derive(Default)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    day: i32,
    month: i32,
    year: i32,
    weekday: i32,
    yearday: i32,
    dst: i32,
    offset: i64,
    zone: *const c_char,
}

fn process(row: &str) -> Option<Process> {
    let fields: [&str; 13] = row.split_whitespace().collect::<Vec<_>>().try_into().ok()?;
    let [
        pid,
        ppid,
        user,
        state,
        cpu,
        rss,
        vsz,
        nice,
        _,
        month,
        day,
        clock,
        year,
    ] = fields;
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut time = clock.split(':');
    let mut tm = Tm {
        month: months.iter().position(|&m| m == month)? as i32,
        day: day.parse().ok()?,
        year: year.parse::<i32>().ok()?.checked_sub(1900)?,
        hour: time.next()?.parse().ok()?,
        min: time.next()?.parse().ok()?,
        sec: time.next()?.parse().ok()?,
        ..Tm::default()
    };
    let start = unsafe { timegm(&mut tm) };
    let pid = pid.parse::<u32>().ok()?;
    if start <= 0 || pid == 0 || pid > i32::MAX as u32 {
        return None;
    }
    Some(Process {
        pid,
        ppid: ppid.parse().ok()?,
        user: user.into(),
        // ps adds flags, such as TN for a paused process with a low priority. U waits for a disk.
        state: state.get(..1)?.replace('U', "D"),
        start,
        cpu: cpu
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.),
        ram: rss.parse::<u64>().ok()?.checked_mul(1024)?,
        virtual_mem: vsz.parse::<u64>().ok()?.checked_mul(1024)?,
        nice: nice.parse().ok()?,
        ..Process::default()
    })
}

pub(super) fn sample(
    s: &mut Snapshot,
    io: &mut HashMap<(u32, i64), [u64; 2]>,
    elapsed: Option<f64>,
) {
    // Apple ps is entitled to see task stats across users. Never ask it for argv or environment.
    let rows = output(
        "/bin/ps",
        &["-axww", "-o", "pid,ppid,uid,state,pcpu,rss,vsz,nice,lstart"],
    );
    let old = std::mem::take(io);
    let rows = match rows {
        Ok(rows) => rows,
        Err(e) => {
            s.source("Processes", "unavailable", e);
            return;
        }
    };
    for mut p in rows.lines().filter_map(process) {
        let pid = p.pid as i32;
        p.exe = path(pid).unwrap_or_default();
        if p.exe.is_empty() {
            let mut buf = [0u8; 64];
            let n = unsafe { proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
            if n <= 0 || n as usize > buf.len() {
                continue;
            }
            p.name = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
        } else {
            p.name = p.exe.rsplit('/').next().unwrap().to_owned();
        }
        if p.ppid == std::process::id() && p.exe == "/bin/ps" {
            continue;
        }
        let mut task = TaskInfo::default();
        let size = size_of::<TaskInfo>() as i32;
        if unsafe { proc_pidinfo(pid, 4, 0, (&raw mut task).cast(), size) } == size {
            p.threads = task.threads.max(0) as u32;
        }
        let mut usage = UsageV2::default();
        if unsafe { proc_pid_rusage(pid, 2, &mut usage) } == 0 {
            let key = (p.pid, p.start);
            if let Some(prev) = old.get(&key) {
                p.read_bps = rate(usage.bytes[0], prev[0], elapsed);
                p.write_bps = rate(usage.bytes[1], prev[1], elapsed);
            }
            io.insert(key, usage.bytes);
        }
        s.processes.push(p);
    }
    if s.processes.is_empty() {
        s.source("Processes", "unavailable", "No readable ps rows");
    } else {
        s.source("Processes", "partial", "ps + libproc; CPU per core, numeric UID. Protected tasks may lack names, threads or I/O; no GPU per process");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utc_ps_start_and_units() {
        let p = process(" 71 1 501 Ss  12.5  16 2048 -2 Thu Jan  1 01:01:01 1970").unwrap();
        assert_eq!(p.start, 3661);
        assert_eq!(
            (p.cpu, p.ram, p.virtual_mem, p.nice),
            (Some(12.5), 16384, 2097152, -2)
        );
        assert_eq!(p.state, "S");
        let paused = process("71 1 501 TN 0 16 2048 5 Thu Jan  1 01:01:01 1970").unwrap();
        assert_eq!(paused.state, "T");
        assert!(process("PID PPID UID").is_none());
        assert_eq!(
            (
                size_of::<BsdInfo>(),
                size_of::<TaskInfo>(),
                size_of::<UsageV2>()
            ),
            (136, 96, 160)
        );
    }
}
