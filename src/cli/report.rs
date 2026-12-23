//! Aggregate events, not samples: retention can thin snapshots and miss short-lived apps.
use super::{Event, Store, Value, human::clean, quote};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Report {
    prior_app: bool,
    prior_network: bool,
    first: Option<i64>,
    last: Option<i64>,
    events: usize,
    apps: BTreeSet<String>,
    new_apps: BTreeSet<String>,
    peers: BTreeSet<String>,
    new_peers: BTreeSet<String>,
    first_access: usize,
    opens: usize,
    listeners: usize,
    access: BTreeSet<String>,
    findings: BTreeMap<String, usize>,
    security: usize,
    fingerprints: BTreeMap<String, String>,
    changed_paths: BTreeSet<String>,
    startup: usize,
    examples: Vec<String>,
}

impl Report {
    // Input is newest first. An older observation disqualifies a name from 'new'.
    fn observe(&mut self, e: Event, since: i64) {
        if e.at < since {
            self.prior_app |=
                !e.app.is_empty() && matches!(e.kind.as_str(), "process" | "network" | "privacy");
            self.new_apps.remove(&e.app);
            if e.kind == "network" {
                self.prior_network = true;
                self.new_peers.remove(&e.resource);
            }
            return;
        }
        self.events += 1;
        self.first = Some(e.at);
        self.last.get_or_insert(e.at);
        if !e.app.is_empty() && matches!(e.kind.as_str(), "process" | "network" | "privacy") {
            self.apps.insert(e.app.clone());
            if e.kind == "process" && e.action == "started" && e.start >= since {
                self.new_apps.insert(e.app.clone());
            }
        }
        match e.kind.as_str() {
            "network" if e.action == "opened" => {
                self.opens += 1;
                if e.detail.starts_with("LISTEN ") || e.detail.starts_with("UNCONN ") {
                    self.listeners += 1;
                }
                if !e.resource.is_empty()
                    && !e.resource.ends_with(":0")
                    && e.resource != "*"
                    && self.peers.insert(e.resource.clone())
                {
                    self.new_peers.insert(e.resource);
                }
            }
            "process" if e.action == "fingerprinted" => {
                if let Some(p) = e.process
                    && !p.exe.is_empty()
                    && !e.resource.is_empty()
                    && self
                        .fingerprints
                        .entry(p.exe.clone())
                        .or_insert_with(|| e.resource.clone())
                        != &e.resource
                {
                    self.changed_paths.insert(p.exe);
                }
            }
            "privacy" if matches!(e.action.as_str(), "started" | "observed" | "changed") => {
                let name = if e.app.is_empty() {
                    "(unknown)"
                } else {
                    &e.app
                };
                self.access.insert(format!("{}: {name}", e.resource));
            }
            "detection" | "monitoring" => {
                if e.kind == "detection" && e.action == "first_seen" {
                    self.first_access += 1;
                }
                let category = e.category().unwrap_or("other");
                *self
                    .findings
                    .entry(format!("{category}/{}", e.level))
                    .or_default() += 1;
                if category == "security" {
                    self.security += 1;
                    self.example(e);
                }
            }
            "system"
                if matches!(
                    e.resource.as_str(),
                    "Startup" | "LaunchAgents" | "LaunchDaemons"
                ) =>
            {
                self.startup += 1;
                self.example(e);
            }
            _ => {}
        }
    }

    fn example(&mut self, e: Event) {
        if self.examples.len() < 10 {
            self.examples
                .push(format!("{} {} {}", e.at, e.title, e.detail));
        }
    }

    fn render(self, since: i64, until: i64, section: &str, json: bool) -> String {
        let mut fields = Vec::new();
        let mut add = |key: &str, value: String| {
            fields.push(if json {
                format!("{}:{value}", quote(key))
            } else {
                format!("{}: {}", key.replace('_', " "), clean(&value))
            })
        };
        let list = |rows: Vec<String>| {
            if json {
                rows.json()
            } else if rows.is_empty() {
                "none recorded".into()
            } else {
                rows.join("; ")
            }
        };
        add("since", since.to_string());
        add("until", until.to_string());
        add("events_in_window", self.events.to_string());
        add("first_event", self.first.json());
        add("last_event", self.last.json());
        if section.is_empty() {
            add("distinct_app_names", self.apps.len().to_string());
            let counts = self
                .findings
                .iter()
                .map(|(k, v)| {
                    if json {
                        format!("{}:{v}", quote(k))
                    } else {
                        format!("{k}: {v}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            add("findings", format!("{{{counts}}}"));
        }
        let compare = |baseline: bool, count: usize| {
            if baseline {
                count.to_string()
            } else if json {
                "null".into()
            } else {
                "unknown (no earlier events)".into()
            }
        };
        if section.is_empty() || section == "new-apps" {
            add(
                "new_app_names",
                compare(self.prior_app, self.new_apps.len()),
            );
            add(
                "new_app_examples",
                list(
                    self.new_apps
                        .into_iter()
                        .take(if self.prior_app { 20 } else { 0 })
                        .collect(),
                ),
            );
        }
        if section.is_empty() || section == "privacy" {
            add("first_seen_privacy_notices", self.first_access.to_string());
            add("privacy_app_resource_pairs", self.access.len().to_string());
            add(
                "privacy_examples",
                list(self.access.into_iter().take(20).collect()),
            );
        }
        if section.is_empty() || section == "network" {
            add("socket_opens", self.opens.to_string());
            add("listener_opens", self.listeners.to_string());
            add("distinct_remote_endpoints", self.peers.len().to_string());
            add(
                "new_remote_endpoints",
                compare(self.prior_network, self.new_peers.len()),
            );
        }
        if section.is_empty() || section == "security" {
            add("security_detections", self.security.to_string());
            add("fingerprinted_paths", self.fingerprints.len().to_string());
            add("changed_paths", self.changed_paths.len().to_string());
            add(
                "changed_path_examples",
                list(self.changed_paths.into_iter().take(10).collect()),
            );
            add("startup_change_events", self.startup.to_string());
            add("security_examples", list(self.examples));
        }
        let note = "Retained events only; gaps are possible. New means no earlier retained event for that app name or remote endpoint.";
        add("scope", if json { quote(note) } else { note.into() });
        if json {
            format!("{{{}}}", fields.join(","))
        } else {
            fields.join("\n")
        }
    }
}

pub(super) fn run(
    store: &Store,
    since: i64,
    until: i64,
    section: &str,
    json: bool,
) -> Result<String, String> {
    let mut report = Report::default();
    store.visit_events(0, until, "", |e| {
        if e.at < since
            && (!matches!(section, "" | "new-apps")
                || (report.prior_app && report.new_apps.is_empty()))
            && (!matches!(section, "" | "network")
                || (report.prior_network && report.new_peers.is_empty()))
        {
            return false;
        }
        report.observe(e, since);
        true
    })?;
    Ok(report.render(since, until, section, json))
}

#[cfg(test)]
mod tests {
    use super::super::Query;
    use super::*;

    #[test]
    fn flags_and_relative_window() {
        let args = ["report", "--at", "700000", "--privacy"].map(String::from);
        let q = Query::parse(&args, 800000).unwrap();
        assert_eq!(q.range, Some((95200, 700000)));
        assert_eq!(q.section, "privacy");
        for args in [
            ["report", "--security", "--network"],
            ["history", "--privacy", "--json"],
        ] {
            assert!(Query::parse(&args.map(String::from), 0).is_err());
        }
    }

    #[test]
    fn retained_baseline_and_section_isolation() {
        let mut r = Report::default();
        for (at, name) in [(15, "old"), (13, "new\""), (12, "old"), (9, "old")] {
            let mut e = Event::new(at, "process", "started", "start");
            e.app = name.into();
            e.start = at;
            r.observe(e, 10);
        }
        let output = r.render(10, 20, "new-apps", true);
        assert!(output.contains(r#""new_app_examples":["new\""]"#));
        assert!(output.contains(r#""events_in_window":3"#));
        assert!(!output.contains("socket_opens"));
    }

    #[test]
    fn count_changed_paths_not_repeated_fingerprints() {
        let mut report = Report::default();
        for digest in ["b", "b", "a", "a"] {
            let mut event = Event::new(10, "process", "fingerprinted", "test");
            event.process = Some(crate::model::ProcessMeta {
                exe: "/test".into(),
                ..Default::default()
            });
            event.resource = digest.repeat(64);
            report.observe(event, 0);
        }
        assert_eq!(report.changed_paths.len(), 1);
    }

    #[test]
    fn no_baseline_is_not_proof_everything_is_new() {
        let output = Report::default().render(0, 100, "", true);
        assert!(output.contains(r#""new_remote_endpoints":null"#));
        assert!(output.contains(r#""new_app_names":null"#));
    }

    #[test]
    fn separates_listener_privacy_and_startup_observations() {
        let mut r = Report::default();
        for (kind, action, resource) in [
            ("network", "opened", "0.0.0.0:0"),
            ("privacy", "observed", "Input"),
            ("privacy", "stopped", "Input"),
            ("system", "changed", "LaunchAgents"),
            ("system", "added", "Startup"),
        ] {
            let mut e = Event::new(10, kind, action, "unsafe\x1b[31m");
            e.resource = resource.into();
            e.detail = "LISTEN · test".into();
            r.observe(e, 0);
        }
        assert_eq!(
            (r.listeners, r.peers.len(), r.access.len(), r.startup),
            (1, 0, 1, 2)
        );
        assert!(!r.render(0, 10, "", false).contains('\x1b'));
    }
}
