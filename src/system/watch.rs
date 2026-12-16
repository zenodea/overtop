//! Selected paths only. Never open files or enumerate directories.
use crate::model::*;
use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;

#[derive(PartialEq)]
pub(super) struct Stamp {
    change: (u64, u64, u64, i64, i64, i64, i64),
    pub(super) access: (i64, i64),
}

impl From<Metadata> for Stamp {
    fn from(m: Metadata) -> Self {
        Self {
            change: (
                m.dev(),
                m.ino(),
                m.size(),
                m.ctime(),
                m.ctime_nsec(),
                m.mtime(),
                m.mtime_nsec(),
            ),
            access: (m.atime(), m.atime_nsec()),
        }
    }
}

#[derive(Default)]
pub struct Watch(BTreeMap<String, Option<Stamp>>);

impl Watch {
    pub fn sample(&mut self, s: &mut Snapshot, paths: &[String], events: &mut Vec<Event>) {
        let old = std::mem::take(&mut self.0);
        if paths.is_empty() {
            s.source("Watched paths", "disabled", "No paths selected");
            return;
        }
        // Keep missing paths in the baseline, but drop inaccessible and deselected ones.
        for path in paths {
            let current = match fs::metadata(path) {
                Ok(meta) => Some(Stamp::from(meta)),
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                Err(_) => continue,
            };
            let change = match (old.get(path), &current) {
                (Some(None), Some(_)) => Some(("created", "Watched path appeared")),
                (Some(Some(_)), None) => Some(("removed", "Watched path disappeared")),
                (Some(Some(prev)), Some(next)) if prev.change != next.change => {
                    Some(("changed", "Watched path metadata changed"))
                }
                (Some(Some(prev)), Some(next)) if prev.access != next.access => {
                    Some(("accessed", "Watched path access timestamp changed"))
                }
                _ => None,
            };
            if let Some((action, title)) = change {
                let mut e = Event::new(s.at, "system", action, title);
                e.resource = "Watched path".into();
                e.detail = path.chars().filter(|c| !c.is_control()).take(512).collect();
                events.push(e);
            }
            self.0.insert(path.clone(), current);
        }
        let present = self.0.values().flatten().count();
        s.system.push(Metric {
            name: "Watched paths present".into(),
            value: present.to_string(),
        });
        let state = if self.0.is_empty() {
            "unavailable"
        } else {
            "partial"
        };
        s.source("Watched paths", state, format!("{present}/{} present; nonrecursive stat only. Access times may be suppressed or delayed; no attribution", paths.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selected_metadata_changes_emit_events() {
        let root =
            std::env::temp_dir().join(format!("overtop-watch-{}-{}", std::process::id(), now()));
        fs::create_dir(&root).unwrap();
        let file = root.join("one");
        let paths = [file.display().to_string()];
        let mut watch = Watch::default();
        let mut s = Snapshot::default();
        let mut events = vec![];
        watch.sample(&mut s, &paths, &mut events);
        fs::write(&file, "test-secret").unwrap();
        watch.sample(&mut s, &paths, &mut events);
        watch.sample(&mut s, &paths, &mut events);
        // Simulate a read independently of mount noatime/relatime settings.
        watch
            .0
            .get_mut(&paths[0])
            .unwrap()
            .as_mut()
            .unwrap()
            .access
            .0 -= 1;
        watch.sample(&mut s, &paths, &mut events);
        fs::write(&file, "test-secret-2").unwrap();
        watch.sample(&mut s, &paths, &mut events);
        fs::remove_file(&file).unwrap();
        watch.sample(&mut s, &paths, &mut events);
        watch.sample(&mut s, &[], &mut events);
        fs::write(&file, "test-secret-3").unwrap();
        watch.sample(&mut s, &paths, &mut events);
        fs::remove_dir_all(root).unwrap();
        assert_eq!(
            events.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
            ["created", "accessed", "changed", "removed"]
        );
        assert!(
            events
                .iter()
                .all(|e| e.detail == paths[0] && e.pid.is_none())
        );
    }
}
