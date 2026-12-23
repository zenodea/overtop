//! Best-effort fingerprints of files on disk, never commands from history.
//! Only the recorder does this work. A stalled filesystem can occupy one worker,
//! but cannot delay sampling or cause a backlog of more workers.
use crate::{
    command::{Capture, capture},
    model::*,
};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::process::Command;
use std::thread::{self, JoinHandle};

const MAX_BYTES: u64 = 256 << 20;
const MAX_PATHS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

fn stamp(m: Metadata) -> Option<Stamp> {
    (m.is_file() && m.mode() & 0o111 != 0 && (1..=MAX_BYTES).contains(&m.len())).then(|| Stamp {
        dev: m.dev(),
        ino: m.ino(),
        size: m.len(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}

fn executable(path: &str) -> Option<Stamp> {
    stamp(fs::symlink_metadata(path).ok()?)
}

fn digest(path: &str, expected: Stamp) -> Option<String> {
    // O_NOFOLLOW | O_NONBLOCK: fail closed if replaced by a symlink or FIFO.
    #[cfg(target_os = "macos")]
    const FLAGS: i32 = 0x100 | 4;
    #[cfg(target_os = "linux")]
    const FLAGS: i32 = 0x20000 | 0x800;
    let file = File::options()
        .read(true)
        .custom_flags(FLAGS)
        .open(path)
        .ok()?;
    if stamp(file.metadata().ok()?)? != expected {
        return None;
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut cmd = Command::new("/usr/bin/openssl");
        cmd.args(["dgst", "-sha256", "-r"]);
        cmd
    };
    #[cfg(target_os = "linux")]
    let mut cmd = Command::new("/usr/bin/sha256sum");
    let out = capture(cmd.env_clear(), Capture::FromFile(file), 1500, 256).ok()?;
    let hash = std::str::from_utf8(&out).ok()?.split_whitespace().next()?;
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
}

#[cfg(target_os = "macos")]
fn signing(path: &str) -> Option<String> {
    // Don't let a multiline path look like another codesign display field.
    if path.contains(char::is_control) {
        return None;
    }
    let out = capture(
        Command::new("/usr/bin/codesign")
            .env_clear()
            .args(["-dvv", path]),
        Capture::Stderr,
        500,
        16 * 1024,
    )
    .ok()?;
    let text = std::str::from_utf8(&out).ok()?;
    let fields = [
        "Identifier=",
        "TeamIdentifier=",
        "Authority=",
        "Signature=adhoc",
    ]
    .iter()
    .filter_map(|prefix| {
        text.lines()
            .find(|line| line.starts_with(prefix) && line.len() <= 256)
    })
    .collect::<Vec<_>>();
    (!fields.is_empty()).then(|| fields.join(" · "))
}

struct Check {
    event: Event,
    stamp: Option<Stamp>,
}

fn inspect(mut checks: Vec<Check>) -> Vec<Check> {
    let mut remaining = MAX_BYTES;
    let mut attempts = 0;
    let mut count = 0;
    for check in &mut checks {
        let event = &mut check.event;
        let path = &event.process.as_ref().unwrap().exe;
        let previous = check.stamp.take();
        count += 1;
        let Some(id) = executable(path) else { continue };
        if Some(id) == previous {
            check.stamp = previous;
            continue;
        }
        // A Linux task can see a different file at the same path in its mount namespace.
        #[cfg(target_os = "linux")]
        if event.pid.is_some_and(|pid| {
            fs::metadata(format!("/proc/{pid}/exe"))
                .ok()
                .and_then(stamp)
                != Some(id)
        }) {
            continue;
        }
        if id.size > remaining || attempts == 8 {
            count -= 1;
            break;
        }
        remaining -= id.size;
        attempts += 1;
        let Some(hash) = digest(path, id) else {
            continue;
        };
        #[cfg(target_os = "macos")]
        let signing = signing(path);
        if executable(path) == Some(id) {
            check.stamp = Some(id);
            event.resource = hash;
            #[cfg(target_os = "macos")]
            if let Some(signing) = signing {
                event.detail = signing;
            }
        }
    }
    checks.truncate(count);
    checks
}

#[derive(Default)]
pub(super) struct Cache {
    checked: HashMap<String, (i64, Option<Stamp>)>,
    worker: Option<JoinHandle<Vec<Check>>>,
}

impl Cache {
    pub(super) fn update(&mut self, s: &Snapshot, events: &mut Vec<Event>) {
        if let Some(worker) = &self.worker
            && !worker.is_finished()
        {
            return;
        }
        if let Some(worker) = self.worker.take()
            && let Ok(results) = worker.join()
        {
            for Check { event, stamp } in results {
                let path = &event.process.as_ref().unwrap().exe;
                self.checked.insert(path.clone(), (event.at, stamp));
                if !event.resource.is_empty() {
                    events.push(event);
                }
            }
        }
        self.checked.retain(|_, (at, _)| s.at.abs_diff(*at) < 3600);
        let mut selected = HashSet::new();
        let mut checks = Vec::new();
        for p in &s.processes {
            if p.ppid == std::process::id()
                || !p.exe.starts_with('/')
                || p.exe.len() > 4096
                || p.exe.contains('�')
                || p.exe.ends_with(" (deleted)")
            {
                continue;
            }
            let previous = self.checked.get(&p.exe);
            if previous.is_some_and(|(at, _)| s.at.abs_diff(*at) < 300)
                || (previous.is_none() && self.checked.len() + checks.len() >= MAX_PATHS)
                || !selected.insert(&p.exe)
            {
                continue;
            }
            let parent = s.process(p.ppid).map(|parent| parent.start);
            let event = Event {
                app: p.name.clone(),
                pid: Some(p.pid),
                start: p.start,
                process: Some(ProcessMeta::new(p, parent)),
                ..Event::new(
                    s.at,
                    "process",
                    "fingerprinted",
                    "Executable SHA-256 observed on disk",
                )
            };
            checks.push(Check {
                event,
                stamp: previous.and_then(|(_, stamp)| *stamp),
            });
            if checks.len() == 32 {
                break;
            }
        }
        if !checks.is_empty() {
            self.worker = thread::Builder::new().spawn(move || inspect(checks)).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn recheck_only_rehashes_changed_files_and_rejects_links() {
        let dir = std::env::temp_dir().join(format!("overtop-fingerprint-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("app with spaces");
        let path = exe.to_str().unwrap();
        fs::write(&exe, b"abc").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let p = Process {
            exe: path.into(),
            ..Process::default()
        };
        let check = |stamp| Check {
            event: Event {
                process: Some(ProcessMeta::new(&p, None)),
                ..Event::default()
            },
            stamp,
        };
        let first = inspect(vec![check(None)]).pop().unwrap();
        assert_eq!(
            first.event.resource,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let unchanged = inspect(vec![check(first.stamp)]).pop().unwrap();
        assert!(unchanged.event.resource.is_empty());
        assert_eq!(unchanged.stamp, first.stamp);
        fs::write(&exe, b"updated").unwrap();
        assert!(digest(path, first.stamp.unwrap()).is_none());
        let changed = inspect(vec![check(unchanged.stamp)]).pop().unwrap();
        assert_eq!(changed.event.resource.len(), 64);
        assert_ne!(changed.event.resource, first.event.resource);
        fs::remove_file(&exe).unwrap();
        assert!(executable(path).is_none());
        symlink("/bin/sh", &exe).unwrap();
        assert!(executable(path).is_none());
        assert!(digest(path, changed.stamp.unwrap()).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reads_only_signing_description_from_local_system_tool() {
        let info = signing("/usr/bin/true").unwrap();
        assert!(info.contains("Identifier="));
        assert!(!info.contains("Executable="));
    }
}
