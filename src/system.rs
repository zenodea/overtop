//! Poll local device and file metadata. A missing observation is not a removal.
use crate::{command::output, model::*};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use watch::{Stamp, Watch};

mod journal;
mod watch;

#[derive(Default)]
pub struct Collector {
    boot: Option<(u64, Instant)>,
    usb: Option<BTreeMap<PathBuf, String>>,
    startup: Option<BTreeMap<PathBuf, Stamp>>,
    watched: Watch,
    data_control: Option<bool>,
    formats: Option<u64>,
    journal: journal::Journal,
}

impl Collector {
    pub fn sample(&mut self, s: &mut Snapshot, cfg: &Settings, events: &mut Vec<Event>) {
        let at = s.at;
        let uptime = s.hardware.uptime;
        // /proc/uptime includes suspend; Linux CLOCK_MONOTONIC (Instant) does not.
        if uptime == 0 {
            s.source("Power", "unavailable", "No boot uptime");
        } else {
            s.source(
                "Power",
                "partial",
                "Resumes inferred from boot and monotonic clock differences of at least 3s",
            );
        }
        if let Some((before, clock)) = self.boot.replace((uptime, Instant::now())) {
            let sleep = uptime
                .saturating_sub(before)
                .saturating_sub(clock.elapsed().as_secs());
            if before != 0 && sleep >= 3 {
                events.push(event(
                    at,
                    "Power",
                    "resumed",
                    "Possible resume from sleep",
                    format!("Boot clock advanced ~{sleep}s more than monotonic time"),
                ));
            }
        }
        match usb_devices() {
            Ok(devices) => {
                metric(s, "USB devices", devices.len());
                s.source(
                    "USB",
                    "ok",
                    "Polled sysfs ports and vendor:product IDs; no serials",
                );
                inventory(&mut self.usb, devices, events, at, |port, id, action| {
                    event(
                        at,
                        "USB",
                        action,
                        format!("USB device {action}"),
                        format!("Port {} · {id}", port.display()),
                    )
                });
            }
            Err(e) => {
                self.usb = None;
                s.source("USB", "unavailable", format!("sysfs scan: {e}"));
            }
        }
        match startup_entries() {
            Ok(entries) => {
                let desktop = entries.keys().filter(|p| extension(p, "desktop")).count();
                metric(s, "Autostart files", desktop);
                metric(s, "User service files/links", entries.len() - desktop);
                s.source("Startup", "partial", "XDG autostart and systemd user unit files/links in standard paths; not execution or enabled state");
                inventory(&mut self.startup, entries, events, at, |path, _, action| {
                    let kind = if extension(path, "desktop") {
                        "Autostart entry"
                    } else {
                        "User service entry"
                    };
                    event(
                        at,
                        "Startup",
                        action,
                        format!("{kind} {action}"),
                        path.display().to_string(),
                    )
                });
            }
            Err(e) => {
                self.startup = None;
                s.source(
                    "Startup",
                    "unavailable",
                    format!("Incomplete startup scan: {e}"),
                );
            }
        }
        self.watched.sample(s, &cfg.watch_paths, events);
        self.clipboard(s, cfg.privacy, events);
        self.journal.sample(s, cfg.system_logs, events);
    }

    fn clipboard(&mut self, s: &mut Snapshot, enabled: bool, events: &mut Vec<Event>) {
        if !enabled {
            self.formats = None;
            self.data_control = None;
            s.source("Clipboard", "disabled", "Privacy monitoring off");
            return;
        }
        // Without data-control wl-paste may create a surface and steal focus.
        let supported = *self.data_control.get_or_insert_with(|| {
            const PROTOCOL: &str = "zwlr_data_control_manager_v1";
            env::var_os("WAYLAND_DISPLAY").is_some()
                && output(
                    Command::new("wayland-info").args(["-i", PROTOCOL]),
                    200,
                    8192,
                )
                .is_ok_and(|v| String::from_utf8_lossy(&v).contains(PROTOCOL))
        });
        if !supported {
            s.source(
                "Clipboard",
                "unavailable",
                "Requires wayland-info and wlroots data-control; no clipboard contents requested",
            );
            return;
        }
        let Ok(types) = output(Command::new("wl-paste").arg("--list-types"), 150, 8192) else {
            self.formats = None;
            s.source(
                "Clipboard",
                "unavailable",
                "No offered formats or wl-paste unavailable",
            );
            return;
        };
        let hash = format_hash(&types);
        if self.formats.replace(hash).is_some_and(|prev| prev != hash) {
            events.push(event(
                s.at,
                "Clipboard",
                "changed",
                "Clipboard formats changed",
                "Offered types changed; contents and source unknown".into(),
            ));
        }
        s.source("Clipboard", "partial", "Wayland format changes only; same-format copies and reads invisible. No contents collected");
    }
}

fn format_hash(types: &[u8]) -> u64 {
    let mut offered = types
        .split(|&b| b == b'\n')
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>();
    offered.sort_unstable();
    offered.dedup();
    let mut hash = DefaultHasher::new();
    offered.hash(&mut hash);
    hash.finish()
}

fn event(at: i64, resource: &str, action: &str, title: impl Into<String>, detail: String) -> Event {
    let mut e = Event::new(at, "system", action, title);
    e.resource = resource.into();
    e.detail = detail
        .chars()
        .filter(|c| !c.is_control())
        .take(512)
        .collect();
    e
}

fn metric(s: &mut Snapshot, name: &str, count: usize) {
    s.system.push(Metric {
        name: name.into(),
        value: count.to_string(),
    });
}

fn inventory<V: PartialEq>(
    previous: &mut Option<BTreeMap<PathBuf, V>>,
    next: BTreeMap<PathBuf, V>,
    events: &mut Vec<Event>,
    at: i64,
    make: impl Fn(&Path, &V, &str) -> Event,
) {
    if let Some(old) = previous {
        let mut changes = next
            .iter()
            .filter_map(|(key, v)| match old.get(key) {
                None => Some((key, v, "added")),
                Some(prior) if prior != v => Some((key, v, "changed")),
                _ => None,
            })
            .chain(
                old.iter()
                    .filter(|(k, _)| !next.contains_key(*k))
                    .map(|(k, v)| (k, v, "removed")),
            );
        for (key, v, action) in changes.by_ref().take(32) {
            events.push(make(key, v, action));
        }
        if changes.next().is_some() {
            events.push(event(
                at,
                "Inventory",
                "limited",
                "Inventory changes limited",
                "Only the first 32 changes shown".into(),
            ));
        }
    }
    *previous = Some(next);
}

fn usb_devices() -> io::Result<BTreeMap<PathBuf, String>> {
    let mut devices = BTreeMap::new();
    for entry in fs::read_dir("/sys/bus/usb/devices")? {
        let entry = entry?;
        let name = entry.file_name();
        let port = name.to_string_lossy();
        // Skip root hubs (usb1) and individual interfaces (1-2:1.0).
        if port.contains('-') && !port.contains(':') {
            let vendor = fs::read_to_string(entry.path().join("idVendor"))?;
            let product = fs::read_to_string(entry.path().join("idProduct"))?;
            devices.insert(
                PathBuf::from(name),
                format!("{}:{}", vendor.trim(), product.trim()),
            );
        }
    }
    Ok(devices)
}

fn extension(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|s| s == ext)
}

fn startup_entries() -> io::Result<BTreeMap<PathBuf, Stamp>> {
    let mut entries = BTreeMap::new();
    let mut dirs = vec![
        PathBuf::from("/etc/xdg/autostart"),
        PathBuf::from("/etc/systemd/user"),
        PathBuf::from("/usr/lib/systemd/user"),
    ];
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        let xdg = |key, default| {
            env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(default))
        };
        let config = xdg("XDG_CONFIG_HOME", ".config");
        dirs.push(config.join("autostart"));
        dirs.push(config.join("systemd/user"));
        dirs.push(xdg("XDG_DATA_HOME", ".local/share").join("systemd/user"));
    }
    let mut remaining = 4096;
    for dir in dirs {
        scan(&dir, &mut entries, &mut remaining)?;
    }
    Ok(entries)
}

fn scan(
    dir: &Path,
    entries: &mut BTreeMap<PathBuf, Stamp>,
    remaining: &mut usize,
) -> io::Result<()> {
    let files = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    let ext = if dir.ends_with("autostart") {
        "desktop"
    } else {
        "service"
    };
    for file in files {
        *remaining = remaining
            .checked_sub(1)
            .ok_or_else(|| io::Error::other("Startup scan limit exceeded"))?;
        let file = file?;
        let path = file.path();
        if dir.ends_with("systemd/user")
            && (extension(&path, "wants") || extension(&path, "requires"))
            && file.file_type()?.is_dir()
        {
            scan(&path, entries, remaining)?;
        } else if extension(&path, ext) {
            let metadata = file.metadata()?;
            if !metadata.is_dir() {
                let mut stamp = Stamp::from(metadata);
                stamp.access = (0, 0); // Opening a startup file does not change the configuration.
                entries.insert(path, stamp);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_requires_a_baseline_and_limits_bursts() {
        let mut previous = None;
        let mut events = vec![];
        let make = |_: &Path, _: &i32, action: &str| Event::new(1, "system", action, "device");
        inventory(
            &mut previous,
            BTreeMap::from([("a".into(), 1), ("b".into(), 2)]),
            &mut events,
            1,
            make,
        );
        assert!(events.is_empty());
        inventory(
            &mut previous,
            BTreeMap::from([("b".into(), 3), ("c".into(), 4)]),
            &mut events,
            1,
            make,
        );
        assert_eq!(
            events.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
            ["changed", "added", "removed"]
        );
        events.clear();
        inventory(
            &mut previous,
            (0..50).map(|i| (PathBuf::from(i.to_string()), i)).collect(),
            &mut events,
            1,
            make,
        );
        assert_eq!(events.len(), 33);
        assert_eq!(events.last().unwrap().action, "limited");
    }

    #[test]
    fn startup_scans_units_and_enablement_links_only() {
        let root =
            env::temp_dir().join(format!("overtop-startup-{}-{}", std::process::id(), now()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("systemd/user");
        let wants = dir.join("default.target.wants");
        fs::create_dir_all(&wants).unwrap();
        fs::write(dir.join("one.service"), "[Service]\nExecStart=example").unwrap();
        fs::write(dir.join("other.txt"), "").unwrap();
        std::os::unix::fs::symlink("../one.service", wants.join("one.service")).unwrap();
        let mut entries = BTreeMap::new();
        scan(&dir, &mut entries, &mut 10).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(scan(&dir, &mut entries, &mut 1).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn clipboard_format_order_does_not_matter() {
        assert_eq!(
            format_hash(b"text/html\ntext/plain\n"),
            format_hash(b"text/plain\ntext/html")
        );
        assert_ne!(format_hash(b"text/plain"), format_hash(b"image/png"));
    }

    #[test]
    fn disabled_sources_do_not_poll_and_suspend_is_inferred() {
        let mut collector = Collector {
            boot: Some((5, Instant::now())),
            ..Collector::default()
        };
        let mut s = Snapshot::default();
        s.hardware.uptime = 65;
        let mut events = vec![];
        collector.sample(
            &mut s,
            &Settings {
                privacy: false,
                ..Settings::default()
            },
            &mut events,
        );
        for name in ["Journal", "Clipboard", "Watched paths"] {
            assert!(
                s.sources
                    .iter()
                    .any(|src| src.name == name && src.state == "disabled")
            );
        }
        assert!(collector.data_control.is_none());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "resumed");
    }
}
