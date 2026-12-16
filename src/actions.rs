//! On-demand metadata and explicitly confirmed controls. Never inspect argv or open a target's files.
use crate::model::*;
use std::path::Path;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{apply, details};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{apply, details};

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn details(_: &Process) -> Result<Vec<Metric>, String> {
    Err("Process inspection unavailable on this platform".into())
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn apply(_: &Process, _: &str) -> Result<String, String> {
    Err("Process controls unavailable on this platform".into())
}

const STALE: &str = "Process exited, changed, or identity unavailable; refresh the live view";
const OWNER: &str = "Only your own unprivileged processes can be controlled";
const LIMIT: usize = 32;

fn metric(name: impl Into<String>, value: &str) -> Metric {
    Metric {
        name: name.into(),
        value: value
            .chars()
            .filter(|c| !c.is_control())
            .take(512)
            .collect(),
    }
}

fn verify(p: &Process, start: i64, exe: &Path) -> Result<(), String> {
    if start <= 0 || start != p.start || !exe.is_absolute() || exe.to_str() != Some(&p.exe) {
        return Err(STALE.into());
    }
    Ok(())
}

unsafe extern "C" {
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn setpriority(which: i32, who: u32, priority: i32) -> i32;
}

fn guard(p: &Process, parent: impl Fn(u32) -> Option<u32>) -> Result<u32, String> {
    let pid = p.pid;
    let exe = p.exe.strip_suffix(" (deleted)").unwrap_or(&p.exe);
    if !(2..=i32::MAX as u32).contains(&pid)
        || matches!(
            exe.rsplit('/').next().unwrap_or_default(),
            "init"
                | "systemd"
                | "launchd"
                | "loginwindow"
                | "WindowServer"
                | "dbus-daemon"
                | "dbus-broker"
                | "gnome-shell"
                | "kwin_wayland"
                | "kwin_x11"
                | "Xorg"
                | "Xwayland"
                | "sway"
                | "Hyprland"
                | "overtop"
        )
    {
        return Err("Protected process".into());
    }
    let mut ancestor = std::process::id();
    for _ in 0..128 {
        if ancestor == pid {
            return Err("Cannot control Overtop or its ancestors".into());
        }
        if ancestor <= 1 {
            // SAFETY: these libc calls have no arguments or preconditions.
            let (uid, euid) = unsafe { (getuid(), geteuid()) };
            if uid == 0 || uid != euid {
                return Err(OWNER.into());
            }
            return Ok(uid);
        }
        ancestor = parent(ancestor).ok_or("Cannot verify parent chain")?;
    }
    Err("Cannot verify parent chain".into())
}

fn checked(result: i32, message: &str) -> Result<String, String> {
    if result == 0 {
        Ok(message.into())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

fn nice(pid: u32, current: i32, action: &str) -> Result<String, String> {
    let next = current + if action == "nice+" { 1 } else { -1 };
    if !(-20..=19).contains(&next) {
        return Err("Nice value already at limit".into());
    }
    let message = format!("Nice set to {next} for PID {pid}");
    // SAFETY: PRIO_PROCESS (0), positive verified PID and a bounded priority.
    checked(unsafe { setpriority(0, pid, next) }, &message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_stale_identity_and_terminal_controls() {
        let p = Process {
            start: 42,
            exe: "/demo".into(),
            ..Process::default()
        };
        assert!(verify(&p, 42, Path::new("/demo")).is_ok());
        assert!(verify(&p, 43, Path::new("/demo")).is_err());
        assert!(verify(&p, 42, Path::new("/other")).is_err());
        assert_eq!(metric("File", "a\x1b\nb").value, "ab");
        assert_eq!(metric("File", &"λ".repeat(600)).value.chars().count(), 512);
    }

    #[test]
    fn never_targets_groups_self_ancestors_or_session_services() {
        let mut p = Process::default();
        for pid in [0, 1, u32::MAX, std::process::id()] {
            p.pid = pid;
            assert!(guard(&p, |_| panic!()).is_err());
        }
        p.pid = 88;
        assert!(guard(&p, |_| Some(88)).unwrap_err().contains("ancestors"));
        assert!(guard(&p, |_| None).is_err());
        p.exe = "/usr/lib/systemd/systemd (deleted)".into();
        assert!(guard(&p, |_| panic!()).is_err());
    }
}
