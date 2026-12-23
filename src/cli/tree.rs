//! Retained relationships, not necessarily simultaneous or still running.
use super::{Event, ProcessMeta, Query, Store, Value, clean};
use std::collections::{HashMap, HashSet, hash_map::Entry};

const MAX_EVENTS: usize = 50_000;
type Key = (u32, i64);

struct Node {
    first_at: i64,
    parent: Option<Key>,
    latest: Event,
}

#[derive(Default)]
struct Tree {
    nodes: HashMap<Key, Node>,
    truncated: bool,
}

pub(super) fn render(
    store: &Store,
    since: i64,
    until: i64,
    q: &Query<'_>,
) -> Result<String, String> {
    let mut tree = Tree::default();
    // A long-running process may have no lifecycle event inside this window.
    if let Some(sample) = store.series(since, until, 1)?.pop() {
        let starts: HashMap<_, _> = sample.processes.iter().map(|p| (p.pid, p.start)).collect();
        for p in sample.processes {
            tree.observe(Event {
                pid: Some(p.pid),
                start: p.start,
                process: Some(ProcessMeta::new(&p, starts.get(&p.ppid).copied())),
                app: p.name,
                ..Event::new(sample.at, "process", "sampled", "Stored sample")
            });
        }
    }
    let mut count = 0;
    store.visit_events(since, until, "process", |e| {
        count += 1;
        if count > MAX_EVENTS {
            tree.truncated = true;
            return false;
        }
        if matches!(
            e.action.as_str(),
            "observed" | "started" | "changed" | "stopped"
        ) {
            tree.observe(e);
        }
        true
    })?;
    tree.output(q)
}

impl Tree {
    fn observe(&mut self, e: Event) {
        let Some(pid) = e.pid.filter(|&pid| pid != 0 && e.start > 0) else {
            return;
        };
        let parent = e.process.as_ref().and_then(|p| {
            let start = p.parent_start?;
            (p.ppid != 0 && pid != p.ppid && start > 0 && start <= e.start)
                .then_some((p.ppid, start))
        });
        match self.nodes.entry((pid, e.start)) {
            Entry::Vacant(slot) => {
                slot.insert(Node {
                    first_at: e.at,
                    parent,
                    latest: e,
                });
            }
            Entry::Occupied(mut slot) => {
                let node = slot.get_mut();
                // A later reparenting (e.g. to init) must not replace the first observed link.
                if e.at <= node.first_at {
                    node.first_at = e.at;
                    if e.process.is_some() {
                        node.parent = parent;
                    }
                }
                if e.at > node.latest.at
                    || (e.at == node.latest.at
                        && node.latest.action == "sampled"
                        && e.process.is_some())
                {
                    node.latest = e;
                }
            }
        }
    }

    fn output(mut self, q: &Query<'_>) -> Result<String, String> {
        let mut matches =
            self.nodes.keys().copied().filter(|&(pid, start)| {
                pid == q.pid && q.start.is_none_or(|wanted| wanted == start)
            });
        let Some(target) = matches.next() else {
            let hint = if self.truncated {
                "; scan truncated, narrow --at/--since"
            } else {
                ""
            };
            return Err(format!(
                "PID {} not found with a known matching start in recorded history{hint}",
                q.pid
            ));
        };
        if matches.next().is_some() {
            return Err(format!(
                "PID {} has multiple recorded starts; specify --start EPOCH",
                q.pid
            ));
        }
        let mut children: HashMap<Key, Vec<Key>> = HashMap::new();
        for (&key, node) in &self.nodes {
            if let Some(parent) = node.parent {
                children.entry(parent).or_default().push(key);
            }
        }
        // Reserve the target, then prefer its nearest ancestors. Never recurse on stored data.
        let mut seen = HashSet::from([target]);
        let mut rows = Vec::new();
        let mut key = target;
        while let Some(parent) = self.nodes[&key]
            .parent
            .filter(|p| self.nodes.contains_key(p))
        {
            if seen.len() == q.limit || !seen.insert(parent) {
                self.truncated = true;
                break;
            }
            rows.push((parent, "ancestor", rows.len() + 1));
            key = parent;
        }
        rows.reverse();
        let mut stack = vec![(target, 0)];
        while let Some((key, depth)) = stack.pop() {
            if rows.len() == q.limit {
                self.truncated = true;
                break;
            }
            if depth != 0 && !seen.insert(key) {
                self.truncated = true;
                continue;
            }
            rows.push((key, if depth == 0 { "target" } else { "descendant" }, depth));
            if let Some(mut kids) = children.remove(&key) {
                kids.sort_unstable_by_key(|&(pid, start)| (start, pid));
                stack.extend(kids.into_iter().rev().map(|child| (child, depth + 1)));
            }
        }
        let mut lines = Vec::new();
        for (key, relation, distance) in rows {
            let node = &self.nodes[&key];
            let e = &node.latest;
            if q.json {
                lines.push(format!(
                    r#"{{"relation":"{relation}","distance":{distance},"first_at":{},"parent_pid":{},"parent_start":{},"latest":{}}}"#,
                    node.first_at, node.parent.map(|p| p.0).json(), node.parent.map(|p| p.1).json(), e.json()
                ));
            } else {
                let parent = node
                    .parent
                    .map_or_else(|| "-".into(), |(pid, start)| format!("{pid}@{start}"));
                let detail = e
                    .process
                    .as_ref()
                    .map_or_else(String::new, |p| format!(" {} {}", p.user, p.exe));
                let indent = if relation == "descendant" {
                    "  ".repeat(distance.min(24))
                } else {
                    String::new()
                };
                lines.push(clean(&format!(
                    "{indent}{relation} {distance}  {}@{}  parent={parent}  {}..{} {}  {}{detail}",
                    key.0, key.1, node.first_at, e.at, e.action, e.app
                )));
            }
        }
        if q.json {
            Ok(format!(
                r#"{{"truncated":{},"nodes":[{}]}}"#,
                self.truncated,
                lines.join(",")
            ))
        } else {
            if self.truncated {
                lines.push("Tree truncated by scan/row limit or cyclic observations.".into());
            }
            Ok(lines.join("\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Process, Settings, Snapshot};

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    fn event(pid: u32, start: i64, ppid: u32, parent_start: i64) -> Event {
        Event {
            pid: Some(pid),
            start,
            app: format!("app{pid}\x1b"),
            process: Some(ProcessMeta {
                ppid,
                parent_start: Some(parent_start),
                ..Default::default()
            }),
            ..Event::new(start, "process", "started", "")
        }
    }

    #[test]
    fn history_keeps_the_original_link_and_distinguishes_reused_parents() {
        let path = std::env::temp_dir().join(format!("overtop-tree-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let db = path.join("history");
        let mut store = Store::open(&db, true).unwrap();
        let sample = Snapshot {
            at: 20,
            processes: vec![Process {
                pid: 1,
                start: 1,
                name: "ancestor".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut stopped = event(3, 6, 1, 1);
        stopped.at = 9;
        stopped.action = "stopped".into();
        let mut fingerprint = event(2, 5, 1, 1);
        fingerprint.action = "fingerprinted".into();
        fingerprint.at = 15;
        let events = [
            event(2, 5, 1, 1),
            event(3, 6, 2, 5),
            event(4, 7, 3, 6),
            stopped,
            event(2, 10, 1, 1),
            event(5, 11, 2, 10),
            fingerprint,
        ];
        store.save(&sample, &events, &Settings::default()).unwrap();
        drop(store);
        let store = Store::open(&db, false).unwrap();
        let run = |s| {
            let argv = args(s);
            let q = Query::parse(&argv, 20)?;
            let (since, until) = q.range.unwrap();
            render(&store, since, until, &q)
        };
        assert!(run("tree --pid 2").unwrap_err().contains("--start"));
        assert!(run("tree --pid 2 --start 7").is_err());
        assert!(run("tree --pid 2 --start 5 --since 10").is_err());
        let text = run("tree --pid 2 --start 5").unwrap();
        assert!(text.contains("ancestor 1  1@1"));
        assert!(text.contains("target 0  2@5"));
        assert!(text.contains("descendant 1  3@6  parent=2@5  6..9 stopped"));
        assert!(text.contains("descendant 2  4@7"));
        assert!(
            !text.contains("app5") && !text.contains('\x1b') && !text.contains("fingerprinted")
        );
        let json = run("tree --pid 2 --at 9 --limit 1 --json").unwrap();
        assert!(json.contains(r#""truncated":true"#));
        assert!(json.contains(r#""relation":"target""#));
        assert!(json.contains("app2\\u001b"));
        assert!(!json.contains("app3"));
        drop(store);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn cycles_and_invalid_queries_are_bounded() {
        for line in [
            "tree",
            "tree --pid 0",
            "tree --pid 1 --start 0",
            "tree --pid 1 --start 9 --at 8",
            "tree --pid 1 --limit 0",
            "inspect --pid 1 --start 1",
        ] {
            assert!(Query::parse(&args(line), 20).is_err());
        }
        let mut tree = Tree::default();
        tree.observe(event(2, 5, 3, 5));
        tree.observe(event(3, 5, 2, 5));
        tree.observe(event(4, 0, 2, 5));
        let text = tree
            .output(&Query::parse(&args("tree --pid 2"), 20).unwrap())
            .unwrap();
        assert!(text.contains("truncated"));
        assert_eq!(text.matches("app2").count(), 1);
        assert_eq!(text.matches("app3").count(), 1);
        assert!(!text.contains("app4"));
    }
}
