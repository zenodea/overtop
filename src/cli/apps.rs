//! Summarize retained evidence only. Never stat, hash or run a historical path.
use super::*;
use std::collections::HashMap;
use std::net::SocketAddr;

record!(Version {
    at: i64, sha256: String, signing: Option<String>,
});
record!(Device {
    resource: String,
    status: String,
    first_seen: i64,
    last_seen: i64,
});
record!(Peer {
    remote: String,
    first_seen: i64,
    last_seen: i64,
});
record!(App {
    name: String, exe: Option<String>, users: Vec<String>, first_seen: i64, last_seen: i64,
    sha256_changes: Option<u64>, fingerprints: Vec<Version>, privacy: Vec<Device>, destinations: Vec<Peer>, limited: Vec<String>,
});

const MAX_APPS: usize = 8192;
const MAX_ITEMS: usize = 64;

impl App {
    fn room(&mut self, len: usize, field: &str) -> bool {
        if len < MAX_ITEMS {
            return true;
        }
        if !self.limited.iter().any(|f| f == field) {
            self.limited.push(field.into());
        }
        false
    }

    fn privacy(&mut self, resource: &str, status: &str, at: i64) {
        if !matches!(status, "open" | "streaming") {
            return;
        }
        if let Some(d) = self
            .privacy
            .iter_mut()
            .find(|d| d.resource == resource && d.status == status)
        {
            d.first_seen = d.first_seen.min(at);
            d.last_seen = d.last_seen.max(at);
        } else if self.room(self.privacy.len(), "privacy") {
            self.privacy.push(Device {
                resource: resource.into(),
                status: status.into(),
                first_seen: at,
                last_seen: at,
            });
        }
    }

    fn peer(&mut self, remote: &str, at: i64) {
        let Ok(addr) = remote.parse::<SocketAddr>() else {
            return;
        };
        if addr.ip().is_unspecified() || addr.port() == 0 {
            return;
        }
        if let Some(p) = self.destinations.iter_mut().find(|p| p.remote == remote) {
            p.first_seen = p.first_seen.min(at);
            p.last_seen = p.last_seen.max(at);
        } else if self.room(self.destinations.len(), "destinations") {
            self.destinations.push(Peer {
                remote: remote.into(),
                first_seen: at,
                last_seen: at,
            });
        }
    }

    fn human(&self) -> String {
        let mut lines = vec![format!(
            "{}–{}  {}  {}  users: {}",
            self.first_seen,
            self.last_seen,
            self.name,
            self.exe.as_deref().unwrap_or("(label only)"),
            self.users.join(", ")
        )];
        if let Some(changes) = self.sha256_changes {
            lines.push(format!("  Observed SHA-256 changes: {changes}"));
        }
        for v in &self.fingerprints {
            lines.push(format!(
                "  {} SHA-256 {}  {}",
                v.at,
                v.sha256,
                v.signing.as_deref().unwrap_or("")
            ));
        }
        for d in &self.privacy {
            lines.push(format!(
                "  {}–{}  {} {}",
                d.first_seen, d.last_seen, d.resource, d.status
            ));
        }
        for p in &self.destinations {
            lines.push(format!(
                "  {}–{}  peer {}",
                p.first_seen, p.last_seen, p.remote
            ));
        }
        if !self.limited.is_empty() {
            lines.push(format!("  Limited: {}", self.limited.join(", ")));
        }
        lines
            .iter()
            .map(|s| clean(s))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Default)]
struct History {
    query: String,
    // An unverified label must never join a path, even if their text is identical.
    apps: HashMap<(bool, String), App>,
}

impl History {
    fn observe(&mut self, at: i64, name: &str, exe: &str, user: &str) -> Option<&mut App> {
        if (name.is_empty() && exe.is_empty()) || self.apps.len() > MAX_APPS {
            return None;
        }
        if !self.query.is_empty()
            && ![name, exe]
                .iter()
                .any(|v| v.to_lowercase().contains(&self.query))
        {
            return None;
        }
        let by_label = exe.is_empty();
        let key = if by_label { name } else { exe };
        let app = self
            .apps
            .entry((by_label, key.into()))
            .or_insert_with(|| App {
                name: name.into(),
                exe: (!by_label).then(|| exe.into()),
                first_seen: at,
                last_seen: at,
                ..App::default()
            });
        app.first_seen = app.first_seen.min(at);
        app.last_seen = app.last_seen.max(at);
        if !user.is_empty()
            && !app.users.iter().any(|u| u == user)
            && app.room(app.users.len(), "users")
        {
            app.users.push(user.into());
        }
        Some(app)
    }

    fn event(&mut self, e: Event) {
        if !matches!(e.kind.as_str(), "process" | "privacy" | "network")
            || matches!(e.action.as_str(), "stopped" | "closed")
        {
            return;
        }
        let (exe, user) = e
            .process
            .as_ref()
            .map_or(("", ""), |p| (p.exe.as_str(), p.user.as_str()));
        let Some(app) = self.observe(e.at, &e.app, exe, user) else {
            return;
        };
        match e.kind.as_str() {
            "privacy" => app.privacy(&e.resource, &e.access_status, e.at),
            "network" => app.peer(&e.resource, e.at),
            // Events arrive newest first. Keep transitions, not repeated scans of the same file.
            "process"
                if e.action == "fingerprinted"
                    && !exe.is_empty()
                    && app
                        .fingerprints
                        .last()
                        .is_none_or(|v| v.sha256 != e.resource)
                    && app.room(app.fingerprints.len(), "fingerprints") =>
            {
                app.sha256_changes = Some(app.fingerprints.len() as u64);
                app.fingerprints.push(Version {
                    at: e.at,
                    sha256: e.resource,
                    signing: (!e.detail.is_empty()).then_some(e.detail),
                });
            }
            _ => {}
        }
    }

    fn sample(&mut self, s: &Snapshot) {
        let mut processes = HashMap::new();
        for p in &s.processes {
            self.observe(s.at, &p.name, &p.exe, &p.user);
            processes.insert(p.pid, p);
        }
        let owner = |pid: Option<u32>| {
            pid.and_then(|pid| processes.get(&pid))
                .map_or("", |p| p.exe.as_str())
        };
        for a in &s.access {
            if let Some(app) = self.observe(s.at, &a.app, owner(a.pid), "") {
                app.privacy(&a.resource, &a.status, s.at);
            }
        }
        for c in &s.connections {
            if let Some(app) = self.observe(s.at, &c.app, owner(c.pid), "") {
                app.peer(&c.remote, s.at);
            }
        }
    }
}

impl Query<'_> {
    pub(super) fn apps(&self, store: &Store, since: i64, until: i64) -> Result<String, String> {
        let mut history = History {
            query: self.query.to_lowercase(),
            ..Default::default()
        };
        // Boundary samples include processes and ongoing sessions with no transition in range.
        let first = store.sample_time(since, until, false)?;
        let last = store.sample_time(since, until, true)?;
        if let Some(at) = last
            && let Some(s) = store.series(at, at, 1)?.pop()
        {
            history.sample(&s);
        }
        store.visit_events(since, until, "", |e| {
            history.event(e);
            history.apps.len() <= MAX_APPS
        })?;
        if let Some(at) = first
            && first != last
            && let Some(s) = store.series(at, at, 1)?.pop()
        {
            history.sample(&s);
        }
        if history.apps.len() > MAX_APPS {
            return Err("Too many applications; narrow --since or --query".into());
        }
        let mut apps = history.apps.into_values().collect::<Vec<_>>();
        apps.sort_by(|a, b| {
            b.last_seen
                .cmp(&a.last_seen)
                .then(a.name.cmp(&b.name))
                .then(a.exe.cmp(&b.exe))
        });
        apps.truncate(self.limit);
        Ok(self.rows(
            apps,
            "FIRST–LAST  APP  EXECUTABLE  USERS · observed only; signing unverified",
            App::human,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_label_is_not_the_same_executable_or_a_verified_owner() {
        let mut history = History::default();
        let name = "bad\n\x1b[2J";
        for path in ["/a", "/b", ""] {
            history.observe(20, name, path, "1000").unwrap();
        }
        assert_eq!(history.apps.len(), 3);
        let app = history.observe(10, name, "", "1000").unwrap();
        assert_eq!(app.exe, None);
        assert_eq!((app.first_seen, app.last_seen), (10, 20));
        assert!(!app.human().contains(['\n', '\x1b']));
        app.privacy("input", "granted", 20);
        assert!(app.privacy.is_empty());
        app.peer("0.0.0.0:0", 20);
        assert!(app.destinations.is_empty());
        for port in 1..=MAX_ITEMS + 1 {
            app.peer(&format!("[::1]:{port}"), 20);
        }
        assert_eq!(app.destinations.len(), MAX_ITEMS);
        assert_eq!(app.limited, ["destinations"]);
    }

    #[test]
    fn read_only_range_combines_transitions_and_boundary_samples() {
        let dir = std::env::temp_dir().join(format!("overtop-apps-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("db");
        let mut writer = Store::open(&db, true).unwrap();
        let p = Process {
            pid: 9,
            start: 4,
            exe: "/test/Editor".into(),
            name: "Editor".into(),
            user: "99".into(),
            ..Default::default()
        };
        let event = |at, kind: &str, action: &str, resource: String| Event {
            app: p.name.clone(),
            pid: Some(9),
            start: 4,
            process: Some(ProcessMeta::new(&p, None)),
            resource,
            ..Event::new(at, kind, action, "test")
        };
        let s = Snapshot {
            at: 10,
            processes: vec![p.clone()],
            access: vec![Access {
                resource: "camera".into(),
                status: "open".into(),
                pid: Some(9),
                ..Default::default()
            }],
            ..Default::default()
        };
        writer.save(&s, &[], &Settings::default()).unwrap();
        let events = [
            event(8, "network", "opened", "127.0.0.1:80".into()),
            event(11, "process", "fingerprinted", "a".repeat(64)),
            event(12, "process", "fingerprinted", "b".repeat(64)),
            event(13, "process", "fingerprinted", "b".repeat(64)),
            event(15, "network", "opened", "[::1]:443".into()),
        ];
        writer
            .save(
                &Snapshot {
                    at: 30,
                    processes: vec![p.clone()],
                    ..Default::default()
                },
                &events,
                &Settings::default(),
            )
            .unwrap();
        let args = [
            "apps", "--json", "--query", "edit", "--since", "10", "--at", "30",
        ]
        .map(String::from);
        let q = Query::parse(&args, 100).unwrap();
        assert_eq!(q.range, Some((10, 30)));
        let data = q.apps(&Store::open(&db, false).unwrap(), 10, 30).unwrap();
        assert!(data.contains(r#""first_seen":10,"last_seen":30,"sha256_changes":1"#));
        assert!(data.contains(r#""at":13"#) && !data.contains(r#""at":12"#));
        assert!(data.contains("camera") && data.contains("[::1]:443"));
        assert!(!data.contains("127.0.0.1"));
        drop(writer);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
