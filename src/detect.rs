//! Compare adjacent observations only. Loss of visibility is not evidence of a stop.
use crate::model::*;
use std::collections::HashMap;
use std::sync::Arc;

mod rules;
#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
struct Owner {
    pid: Option<u32>,
    start: i64,
    app: String,
    process: Option<Arc<ProcessMeta>>,
    observed_since: i64,
}

impl Eq for Owner {}

impl PartialEq for Owner {
    fn eq(&self, other: &Self) -> bool {
        self.identity() == other.identity()
    }
}

impl std::hash::Hash for Owner {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.identity().hash(state);
    }
}

impl Owner {
    // A process can rename itself mid-session. Fall back to its label only without a stable ID.
    fn identity(&self) -> (Option<u32>, i64, &str) {
        (
            self.pid,
            self.start,
            if self.start == 0 { &self.app } else { "" },
        )
    }

    fn event(&self, at: i64, kind: &str, action: &str, resource: &str, title: String) -> Event {
        Event {
            pid: self.pid,
            start: self.start,
            app: self.app.clone(),
            process: self.process.as_deref().cloned(),
            resource: resource.into(),
            ..Event::new(at, kind, action, title)
        }
    }

    fn lifecycle(&self, at: i64, action: &str) -> Event {
        let mut event = self.event(
            at,
            "process",
            action,
            "",
            format!("{} {action}", self.label()),
        );
        event.observed_since = Some(self.observed_since);
        event
    }

    fn label(&self) -> &str {
        if self.app.is_empty() {
            "Unknown app"
        } else {
            &self.app
        }
    }
}

#[derive(Hash, Eq, PartialEq)]
struct Session {
    owner: Owner,
    resource: String,
    source: String,
    device: String,
}

impl Session {
    fn event(&self, at: i64, action: &str, status: &str) -> Event {
        let activity = match status {
            "open" => "device handle",
            "streaming" => "stream",
            "granted" => "grant",
            _ => "observation",
        };
        let mut event = self.owner.event(
            at,
            "privacy",
            action,
            &self.resource,
            format!(
                "{} · {} {activity} {action}",
                self.owner.label(),
                self.resource
            ),
        );
        event.access_status = status.into();
        event.observed_since = Some(at);
        event.detail = format!("{status} via {}", self.source);
        if !self.device.is_empty() {
            event.detail.push_str(&format!(" · {}", self.device));
        }
        event
    }
}

type Endpoints = (String, String, String); // protocol, local, remote

#[derive(Default)]
struct Frame {
    at: i64,
    sources: HashMap<String, String>,
    processes: HashMap<u32, Owner>,
    privacy: bool,
    network: bool,
    sessions: HashMap<Session, (String, i64)>,
    sockets: HashMap<Endpoints, (Owner, String)>,
}

impl Frame {
    fn owner(&self, pid: Option<u32>, app: &str) -> Owner {
        if let Some(p) = pid.and_then(|pid| self.processes.get(&pid)) {
            return p.clone();
        }
        Owner {
            pid,
            app: app.into(),
            ..Owner::default()
        }
    }

    // A partial source may still provide reliable positive observations (e.g. PipeWire).
    fn continuous(&self, prev: &Self, name: &str) -> bool {
        let state = self.sources.get(name);
        state == prev.sources.get(name)
            && !matches!(state.map(String::as_str), Some("unavailable" | "disabled"))
    }

    fn session_covered(&self, prev: &Self, key: &Session) -> bool {
        self.privacy
            && prev.privacy
            && self.continuous(prev, "Privacy")
            && self.continuous(prev, &key.source)
            && self.continuous(prev, &key.resource)
            && (key.owner.pid.is_none() || self.continuous(prev, "Processes"))
    }

    fn diff_access(&mut self, prev: &mut Self, access: &mut [Access], events: &mut Vec<Event>) {
        if !self.privacy {
            return;
        }
        for a in access {
            let key = Session {
                owner: self.owner(a.pid, &a.app),
                resource: a.resource.clone(),
                source: a.source.clone(),
                device: a.device.clone(),
            };
            if let Some((_, since)) = self.sessions.get(&key) {
                a.since = *since;
                continue;
            }
            let covered = self.session_covered(prev, &key);
            a.since = self.at;
            // A timed-out scan can still positively identify the same open handle.
            match prev.sessions.remove(&key) {
                Some((status, since)) if status == a.status => a.since = since,
                Some(_) => events.push(key.event(self.at, "changed", &a.status)),
                None => events.push(key.event(
                    self.at,
                    if covered { "started" } else { "observed" },
                    &a.status,
                )),
            }
            self.sessions.insert(key, (a.status.clone(), a.since));
        }
        for (key, (status, since)) in &prev.sessions {
            if self.session_covered(prev, key) {
                let mut event = key.event(self.at, "stopped", status);
                event.observed_since = Some(*since);
                let duration = self.at.saturating_sub(*since);
                event
                    .detail
                    .push_str(&format!(" · no longer observed after ~{duration}s"));
                events.push(event);
            }
        }
    }

    fn diff_processes(
        &mut self,
        prev: Option<&Self>,
        processes: &[Process],
        events: &mut Vec<Event>,
    ) {
        let covered = prev.filter(|last| self.continuous(last, "Processes"));
        let starts: HashMap<_, _> = processes.iter().map(|p| (p.pid, p.start)).collect();
        for p in processes {
            // Ignore this monitor's own helpers, not unrelated processes with similar names.
            if p.ppid == std::process::id() {
                continue;
            }
            let old = covered
                .and_then(|last| last.processes.get(&p.pid))
                .filter(|old| old.start == p.start);
            let owner = Owner {
                pid: Some(p.pid),
                start: p.start,
                app: p.name.clone(),
                process: Some(Arc::new(ProcessMeta::new(p, starts.get(&p.ppid).copied()))),
                observed_since: old.map_or(self.at, |old| old.observed_since),
            };
            match old {
                None => events.push(owner.lifecycle(
                    self.at,
                    if covered.is_some() {
                        "started"
                    } else {
                        "observed"
                    },
                )),
                Some(old) if old.app != owner.app || old.process != owner.process => {
                    events.push(owner.lifecycle(self.at, "changed"));
                }
                _ => {}
            }
            self.processes.insert(p.pid, owner);
        }
        if let Some(prev) = covered {
            for (pid, old) in &prev.processes {
                if self.processes.get(pid).is_none_or(|p| p.start != old.start) {
                    events.push(old.lifecycle(self.at, "stopped"));
                }
            }
        }
    }

    fn diff_network(
        &mut self,
        prev: &mut Self,
        connections: &[Connection],
        events: &mut Vec<Event>,
    ) {
        if !self.network {
            return;
        }
        // A missing socket table could otherwise close and reopen an entire address family.
        let covered = prev.network
            && self.continuous(prev, "Network")
            && self.continuous(prev, "Sockets")
            && !self.sources.get("Sockets").is_some_and(|s| s == "partial");
        let mut emit =
            |(protocol, local, remote): &Endpoints, owner: &Owner, state: &str, action: &str| {
                let mut event = owner.event(
                    self.at,
                    "network",
                    action,
                    remote,
                    format!("{protocol} socket {action} · {local} → {remote}"),
                );
                event.detail = format!("{state} · {}", owner.label());
                events.push(event);
            };
        for c in connections {
            let key = (c.protocol.clone(), c.local.clone(), c.remote.clone());
            let owner = self.owner(c.pid, &c.app);
            if covered && !self.sockets.contains_key(&key) {
                if let Some((old, state)) = prev.sockets.remove(&key) {
                    // A TCP socket can outlive its owner; loss of attribution isn't a new socket.
                    if old.start != 0
                        && owner.start != 0
                        && (old.pid, old.start) != (owner.pid, owner.start)
                    {
                        emit(&key, &old, &state, "closed");
                        emit(&key, &owner, &c.state, "opened");
                    } else if state != c.state {
                        emit(&key, &owner, &c.state, "changed");
                    }
                } else {
                    emit(&key, &owner, &c.state, "opened");
                }
            }
            self.sockets.insert(key, (owner, c.state.clone()));
        }
        if covered {
            for (key, (owner, state)) in &prev.sockets {
                emit(key, owner, state, "closed");
            }
        }
    }
}

pub struct Engine {
    prev: Option<Frame>,
    rules: rules::Rules,
}

impl Engine {
    pub fn new(history: &[Event]) -> Self {
        Self {
            prev: None,
            rules: rules::Rules::new(history),
        }
    }

    pub fn update(&mut self, s: &mut Snapshot, cfg: &Settings, events: &mut Vec<Event>) {
        let mut prev = self.prev.take();
        if let Some(last) = &prev {
            let elapsed = s.at.saturating_sub(last.at);
            if elapsed < 0 || elapsed > (cfg.interval as i64 * 3).max(10) {
                let mut event = Event::new(s.at, "monitoring", "gap", "Monitoring continuity lost");
                event.level = "warning".into();
                event.detail =
                    format!("Sample clock delta {elapsed}s; activity between samples is unknown");
                events.push(event);
                prev = None;
            }
        }
        self.rules.prepare(s, cfg, prev.is_none());
        let mut frame = Frame {
            at: s.at,
            privacy: cfg.privacy,
            network: cfg.network,
            ..Frame::default()
        };
        for source in &s.sources {
            if let Some(old) = prev.as_ref().and_then(|p| p.sources.get(&source.name))
                && old != &source.state
            {
                let down = matches!(source.state.as_str(), "unavailable" | "partial")
                    && old != "unavailable";
                let mut event = Event::new(
                    s.at,
                    "monitoring",
                    if down { "degraded" } else { "changed" },
                    format!("{}: {old} → {}", source.name, source.state),
                );
                event.level = if down { "warning" } else { "info" }.into();
                event.resource = source.name.clone();
                event.detail = source.detail.clone();
                events.push(event);
            }
            frame
                .sources
                .insert(source.name.clone(), source.state.clone());
        }
        frame.diff_processes(prev.as_ref(), &s.processes, events);
        let mut prev = prev.unwrap_or_default();
        frame.diff_network(&mut prev, &s.connections, events);
        frame.diff_access(&mut prev, &mut s.access, events);
        self.rules.inspect(s, cfg, &frame, events);
        self.prev = Some(frame);
    }
}
