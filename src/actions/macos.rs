use super::*;
use crate::macos::identity;
use std::ffi::{CStr, c_void};

#[link(name = "proc")]
unsafe extern "C" {
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buf: *mut c_void, size: i32) -> i32;
    fn proc_pidfdinfo(pid: i32, fd: i32, flavor: i32, buf: *mut c_void, size: i32) -> i32;
}
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

fn target(p: &Process) -> Result<(u32, i32), String> {
    let (_, uid, start, exe, nice) = identity(p.pid).ok_or(STALE)?;
    verify(p, start, Path::new(&exe))?;
    Ok((uid, nice))
}

pub fn details(p: &Process) -> Result<Vec<Metric>, String> {
    target(p)?;
    let pid = p.pid as i32;
    let mut rows = Vec::new();
    // Darwin sys/proc_info.h: proc_taskinfo has six u64 counters then twelve i32 fields.
    let mut task = [0i32; 24];
    let size = size_of_val(&task) as i32;
    // SAFETY: PROC_PIDTASKINFO writes at most `size` bytes into this initialized buffer.
    if unsafe { proc_pidinfo(pid, 4, 0, task.as_mut_ptr().cast(), size) } == size {
        rows.push(metric(
            "Threads",
            &format!("{} ({} running)", task[21], task[22]),
        ));
        rows.push(metric("Context switches", &task[20].to_string()));
    } else {
        rows.push(metric("Threads", "Unavailable"));
    }
    let mut fds = [[0i32; 2]; LIMIT]; // proc_fdinfo: fd and kind
    // SAFETY: PROC_PIDLISTFDS receives the array's byte length, not an element count.
    let bytes =
        unsafe { proc_pidinfo(pid, 1, 0, fds.as_mut_ptr().cast(), size_of_val(&fds) as i32) };
    for [fd, kind] in fds.into_iter().take(bytes.max(0) as usize / 8) {
        if kind != 1 {
            continue;
        } // PROX_FDTYPE_VNODE
        // vnode_fdinfowithpath ends with MAXPATHLEN bytes after proc_fileinfo and vnode_info.
        let mut info = [0u8; 24 + 152 + 1024];
        let size = info.len() as i32;
        // SAFETY: PROC_PIDFDVNODEPATHINFO receives a writable buffer of the supplied size.
        if unsafe { proc_pidfdinfo(pid, fd, 2, info.as_mut_ptr().cast(), size) } == size
            && let Ok(path) = CStr::from_bytes_until_nul(&info[176..])
            && path.to_bytes().starts_with(b"/")
        {
            rows.push(metric(format!("File {fd}"), &path.to_string_lossy()));
        }
    }
    if bytes <= 0 {
        rows.push(metric("Open files", "Unavailable"));
    } else if bytes as usize == size_of_val(&fds) {
        rows.push(metric(
            "Open files",
            &format!("First {LIMIT} entries sampled"),
        ));
    }
    // libproc queries take numeric PIDs. Discard the entire sample if identity changed.
    target(p)?;
    Ok(rows)
}

pub fn apply(p: &Process, action: &str) -> Result<String, String> {
    let uid = guard(p, |pid| Some(identity(pid)?.0))?;
    let (owner, current) = target(p)?;
    if uid != owner {
        return Err(OWNER.into());
    }
    let (sig, message) = match action {
        "pause" => (17, "SIGSTOP sent"),
        "resume" => (19, "SIGCONT sent"),
        "terminate" => (15, "SIGTERM sent"),
        "kill" => (9, "SIGKILL sent"),
        "nice+" | "nice-" => return nice(p.pid, current, action),
        _ if action.starts_with("affinity:") => {
            return Err("CPU pinning unavailable on macOS".into());
        }
        _ => return Err("Unknown process action".into()),
    };
    // SAFETY: verified positive PID and Darwin signal number. macOS has no pidfd equivalent.
    checked(unsafe { kill(p.pid as i32, sig) }, message)
}
