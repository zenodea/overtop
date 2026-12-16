use super::*;
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::DirEntryExt,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct System {
    watch: watch::Watch,
    baseline: HashMap<PathBuf, HashSet<u64>>,
}

// Keep inode numbers, never names or contents. Discard oversized/incomplete listings
// rather than treating a missing portion of the directory as removals.
fn entries(path: &Path, suffixes: &[&str]) -> Option<HashSet<u64>> {
    let mut entries = HashSet::new();
    for (n, item) in fs::read_dir(path).ok()?.enumerate() {
        if n >= 4096 {
            return None;
        }
        let item = item.ok()?;
        if item
            .path()
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|ext| suffixes.contains(&ext))
            && item.file_type().ok()?.is_file()
        {
            entries.insert(item.ino());
        }
    }
    Some(entries)
}

impl System {
    pub(super) fn sample(&mut self, s: &mut Snapshot, cfg: &Settings, events: &mut Vec<Event>) {
        self.watch.sample(s, &cfg.watch_paths, events);
        let old = std::mem::take(&mut self.baseline);
        let mut dirs = vec![PathBuf::from("/Library")];
        if let Some(home) = std::env::home_dir() {
            dirs.push(home.join("Library"));
        }
        let mut reports = 0;
        let mut startup = 0;
        let mut startup_dirs = 0;
        for dir in dirs {
            for sub in ["LaunchAgents", "LaunchDaemons", "Logs/DiagnosticReports"] {
                let logs = sub == "Logs/DiagnosticReports";
                if (logs && !cfg.system_logs)
                    || (sub == "LaunchDaemons" && dir != Path::new("/Library"))
                {
                    continue;
                }
                let path = dir.join(sub);
                let extensions: &[&str] = if logs {
                    &["ips", "crash", "hang", "spin", "panic"]
                } else {
                    &["plist"]
                };
                let Some(current) = entries(&path, extensions) else {
                    continue;
                };
                if logs {
                    reports += 1;
                } else {
                    startup_dirs += 1;
                    startup += current.len();
                }
                if let Some(prev) = old.get(&path) {
                    let added = current.difference(prev).count();
                    let removed = prev.difference(&current).count();
                    if logs && added > 0 {
                        let mut e = Event::new(
                            s.at,
                            "log",
                            "observed",
                            format!("New diagnostic reports: {added}"),
                        );
                        e.resource = "DiagnosticReports".into();
                        e.detail = "Report files appeared; contents and cause not inspected".into();
                        events.push(e);
                    } else if !logs && (added > 0 || removed > 0) {
                        let mut e =
                            Event::new(s.at, "system", "changed", format!("{sub} entries changed"));
                        e.resource = sub.into();
                        e.detail = format!(
                            "{added} added, {removed} removed; plist files only, not execution"
                        );
                        events.push(e);
                    }
                }
                self.baseline.insert(path, current);
            }
        }
        if startup_dirs > 0 {
            s.system.push(Metric {
                name: "Launch plists".into(),
                value: startup.to_string(),
            });
        }
        s.source(
            "Startup",
            if startup_dirs > 0 {
                "partial"
            } else {
                "unavailable"
            },
            "Visible LaunchAgents/LaunchDaemons directory entries only; not execution",
        );
        if !cfg.system_logs {
            s.source("System logs", "disabled", "Diagnostic reports off");
        } else {
            s.source("System logs", if reports > 0 { "partial" } else { "unavailable" }, "DiagnosticReports additions only; no report contents, filenames or unified log messages");
        }
    }
}

#[cfg(test)]
#[test]
fn metadata_ignores_unrelated_entries_and_symlinks() {
    let dir = std::env::temp_dir().join(format!("overtop-diagnostics-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::File::create(dir.join("one.ips")).unwrap();
    fs::File::create(dir.join("two.txt")).unwrap();
    std::os::unix::fs::symlink(dir.join("two.txt"), dir.join("link.ips")).unwrap();
    let result = entries(&dir, &["ips"]);
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(result.unwrap().len(), 1);
}
