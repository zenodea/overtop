//! Inspectors describe the data, not terminal coordinates. The same fields stack on small screens.
mod layout;
use super::*;
use crate::terminal::{clip, width, wrap};
use render::{chart, frame, line};

struct Fact(String, String, Style);

enum Block {
    Section(&'static str),
    Field(Fact),
    Pair(Fact, Fact),
    Endpoints(String, String),
    Trend(Fact, String),
}

pub(super) struct Dialog {
    kind: String,
    title: String,
    badge: String,
    tone: Style,
    time: String,
    blocks: Vec<Block>,
    // A live connection is pinned to its endpoints and owner, never a sorted row number.
    socket: Option<(Connection, Option<i64>)>,
    pub scroll: usize,
    pub max_scroll: usize,
    rail: (usize, usize, usize),
}

fn fact(label: impl Into<String>, value: impl ToString, style: Style) -> Fact {
    let text = value.to_string();
    if text.trim().is_empty() || text == "—" {
        Fact(label.into(), dash(), Dim)
    } else {
        Fact(label.into(), text, style)
    }
}

impl Dialog {
    fn new(
        kind: &str,
        title: impl Into<String>,
        badge: impl Into<String>,
        tone: Style,
        at: i64,
    ) -> Self {
        Self {
            kind: kind.to_uppercase(),
            title: title.into(),
            badge: badge.into(),
            tone,
            time: if at > 0 {
                format!("Sample {} UTC", clock(at))
            } else {
                String::new()
            },
            blocks: vec![],
            socket: None,
            scroll: 0,
            max_scroll: 0,
            rail: (0, 0, 0),
        }
    }
    fn section(&mut self, label: &'static str) {
        self.blocks.push(Block::Section(label));
    }
    fn field(&mut self, label: impl Into<String>, value: impl ToString, style: Style) {
        self.blocks.push(Block::Field(fact(label, value, style)));
    }
    fn pair(&mut self, a: Fact, b: Fact) {
        self.blocks.push(Block::Pair(a, b));
    }
    fn trend(&mut self, label: &str, value: String, style: Style, graph: String) {
        self.blocks
            .push(Block::Trend(fact(label, value, style), graph));
    }

    fn attribution(&mut self, app: &str, resource: &str) {
        if app.ends_with(" (reported)") {
            self.field(
                "Attribution",
                "PipeWire supplied the app name. The owning process could not be verified.",
                Blue,
            );
        }
        if resource == "Screen" {
            self.field(
                "Screen stream",
                "A stream alone does not show whether it was saved or sent.",
                Normal,
            );
        }
    }

    pub(super) fn help() -> Self {
        let mut d = Self::new("Overtop", "Keyboard shortcuts", "?", Accent, 0);
        for (keys, desc) in [
            ("1–9", "Open page"),
            ("Tab  ← →", "Change section"),
            ("↑ ↓  j k", "Move selection"),
            ("Enter", "Inspect or change setting"),
            ("Esc", "Close or clear filter"),
            ("/", "Filter current window"),
            (
                "Header letter",
                "Sort by that column · repeat to reverse. Click works too.",
            ),
            (
                "f then letter",
                "Filter just that process column · or f then click its header",
            ),
            ("s", "Cycle process sort"),
            ("!", "Process action · retype the PID to confirm"),
            ("d", "Dismiss a finding for this session"),
            (
                "t",
                "Timeline · arrows, wheel or click · Enter views the sample",
            ),
            (
                "T",
                "Precise jump to event, Unix time or duration ago (5m, 1h)",
            ),
            ("Space", "Freeze or resume"),
            ("← →  L", "Step through history · L returns to live"),
            ("c", "Check monitoring coverage"),
            ("q", "Quit the dashboard"),
        ] {
            d.field(keys, desc, Normal);
        }
        d.section("READING THE DASHBOARD");
        d.field(
            "Session only",
            "No background writer. Use overtop daemon to save history.",
            Normal,
        );
        d.field(
            "Units",
            "UTC times · — unknown · B, K, M and G use powers of 1024.",
            Normal,
        );
        d.field(
            "Graphs",
            "Overview waves follow recent peaks, except RAM (0–100%). Meters always use 0–100%.",
            Normal,
        );
        d.field(
            "Open",
            "Device handle, not proof of recording. Partial coverage can miss activity.",
            Normal,
        );
        d.field(
            "Overlap",
            "Traffic during capture does not establish what was transmitted.",
            Normal,
        );
        d.field(
            "History",
            "The dashboard shows a bounded window. Use the CLI for older records.",
            Normal,
        );
        d
    }
}

pub(super) fn socket_color(state: &str) -> Style {
    match state {
        "ESTABLISHED" => Good,
        "LISTEN" => Blue,
        "UNCONN" => Dim,
        "SYN_SENT" | "SYN_RECV" => Warn,
        _ => Normal,
    }
}
fn same_socket(c: &Connection, other: &Connection) -> bool {
    c.protocol == other.protocol
        && c.local == other.local
        && c.remote == other.remote
        && c.since == other.since
        && c.pid == other.pid
}
fn owner_start(s: &Snapshot, c: &Connection) -> Option<i64> {
    c.pid.and_then(|pid| s.process(pid)).map(|p| p.start)
}

impl App {
    pub(super) fn refresh_socket(&mut self) {
        let Some(d) = &self.dialog else {
            return;
        };
        let Some((key, owner)) = &d.socket else {
            return;
        };
        let s = &self.update.snapshot;
        let Some(c) = s
            .connections
            .iter()
            .find(|c| same_socket(key, c) && owner_start(s, c) == *owner)
        else {
            let d = self.dialog.as_mut().unwrap();
            d.socket = None;
            d.time = format!("Last seen {}", d.time.trim_start_matches("Sample "));
            d.badge = "No longer observed".into();
            d.tone = Warn;
            return;
        };
        let mut next = self.connection_dialog(c);
        next.scroll = d.scroll;
        self.dialog = Some(next);
    }

    fn connection_dialog(&self, c: &Connection) -> Dialog {
        let s = &self.update.snapshot;
        let listener = matches!(c.state.as_str(), "LISTEN" | "UNCONN");
        let app = if c.app.is_empty() {
            "Unknown app"
        } else {
            &c.app
        };
        let name = c
            .pid
            .map_or_else(|| app.into(), |pid| format!("{app}  ·  PID {pid}"));
        let owner = owner_start(s, c);
        let mut d = Dialog::new(
            if listener {
                "Network / Bound socket"
            } else {
                "Network / Connection"
            },
            name,
            format!("{}  ● {}", c.protocol, c.state),
            socket_color(&c.state),
            s.at,
        );
        if listener {
            d.field("Bind address", &c.local, Blue);
            d.field("Peer", &c.remote, Dim);
        } else {
            d.blocks
                .push(Block::Endpoints(c.local.clone(), c.remote.clone()));
        }
        d.section("TRAFFIC");
        for (label, ink, value) in [
            ("↓ Download", Blue, c.rx_bps),
            ("↑ Upload", Purple, c.tx_bps),
        ] {
            let graph = chart(
                self,
                32,
                |snap| {
                    if snap.at < c.since || owner_start(snap, c) != owner {
                        return None;
                    }
                    let conn = snap
                        .connections
                        .iter()
                        .find(|other| same_socket(c, other))?;
                    if ink == Blue {
                        conn.rx_bps
                    } else {
                        conn.tx_bps
                    }
                    .map(|v| v as f64)
                },
                None,
            );
            d.trend(label, rate(value), ink, graph);
        }
        d.section("OBSERVATION");
        d.pair(
            fact("First seen", timestamp(c.since), Normal),
            fact(
                "Duration",
                if c.since > 0 {
                    age(s.at - c.since)
                } else {
                    dash()
                },
                Bold,
            ),
        );
        let (access, style) = match c.pid {
            None => ("Unknown · no process attribution".into(), Dim),
            Some(_)
                if s.sources
                    .iter()
                    .any(|c| c.name == "Privacy" && c.state == "disabled") =>
            {
                ("Monitoring disabled".into(), Dim)
            }
            Some(pid) => {
                let mut found = vec![];
                for a in s.access.iter().filter(|a| a.pid == Some(pid)) {
                    let entry = format!("{} · {}", a.resource, a.status);
                    if !found.contains(&entry) {
                        found.push(entry);
                    }
                }
                if found.is_empty() {
                    ("None observed".into(), Normal)
                } else {
                    (found.join("   "), Accent)
                }
            }
        };
        d.field("Device access", access, style);
        if self.mode == Mode::Live {
            d.socket = Some((c.clone(), owner));
        }
        d
    }

    fn process_dialog(&self, p: &Process) -> Dialog {
        let s = &self.update.snapshot;
        let mut d = Dialog::new("Process", &p.name, format!("PID {}", p.pid), Accent, s.at);
        d.field("Executable", &p.exe, Normal);
        d.pair(
            fact("User / UID", &p.user, Normal),
            fact("Parent PID", p.ppid, Normal),
        );
        d.pair(
            fact("Started", timestamp(p.start), Normal),
            fact(
                "Uptime",
                if p.start > 0 {
                    age(s.at - p.start)
                } else {
                    dash()
                },
                Bold,
            ),
        );
        d.pair(
            fact("State", &p.state, Blue),
            fact(
                "Scheduling",
                format!("{} threads · nice {}", p.threads, p.nice),
                Normal,
            ),
        );
        d.section("RESOURCES");
        let hist = |metric: fn(&Process) -> Option<f64>| {
            chart(
                self,
                32,
                |sample| {
                    sample
                        .process(p.pid)
                        .filter(|old| old.start == p.start)
                        .and_then(metric)
                },
                None,
            )
        };
        d.trend("CPU", pct(p.cpu), Blue, hist(|p| p.cpu));
        d.trend("GPU", pct(p.gpu), Accent, hist(|p| p.gpu));
        d.trend("RAM", bytes(p.ram), Purple, hist(|p| Some(p.ram as f64)));
        d.pair(
            fact("VRAM", size(p.vram), Normal),
            fact("Virtual", bytes(p.virtual_mem), Normal),
        );
        d.pair(
            fact("Disk read", rate(p.read_bps), Blue),
            fact("Disk write", rate(p.write_bps), Purple),
        );
        d.pair(
            fact("↓ Download", rate(p.rx_bps), Blue),
            fact("↑ Upload", rate(p.tx_bps), Purple),
        );
        d.section("DEVICE ACCESS");
        let mut access = s.access.iter().filter(|a| a.pid == Some(p.pid)).peekable();
        if access.peek().is_none() {
            d.field("Access", "None observed", Dim);
        }
        for a in access {
            d.field(
                &a.resource,
                format!(
                    "{} · {} · {} · {}",
                    a.status,
                    a.device,
                    a.source,
                    age(s.at - a.since)
                ),
                Accent,
            );
        }
        let mut sockets = s
            .connections
            .iter()
            .filter(|c| c.pid == Some(p.pid))
            .peekable();
        if sockets.peek().is_some() {
            d.section("CONNECTIONS");
        }
        for c in sockets.take(30) {
            d.field(
                &c.protocol,
                format!("{} ↔ {} · {}", c.local, c.remote, c.state),
                socket_color(&c.state),
            );
        }
        let mut events = self
            .update
            .events
            .iter()
            .filter(|e| e.pid == Some(p.pid) && e.start == p.start)
            .peekable();
        if events.peek().is_some() {
            d.section("RECENT EVENTS");
        }
        for e in events.take(15) {
            d.field(
                timestamp(e.at).split_whitespace().next().unwrap_or("—"),
                format!("{} · {}", clock(e.at), e.title),
                Normal,
            );
        }
        if self.check_live().is_ok() {
            d.section("LIVE METADATA / OPEN FILES");
            match actions::details(p) {
                Ok(metrics) => {
                    for m in metrics {
                        d.field(m.name, m.value, Normal);
                    }
                }
                Err(e) => d.field("Unavailable", e, Warn),
            }
        }
        d
    }

    fn access_dialog(&self, title: &str, indices: &[usize]) -> Dialog {
        let s = &self.update.snapshot;
        let events = &self.update.events;
        let access = indices.first().map(|&i| &s.access[i]);
        let resource = access.map_or(title, |a| a.resource.as_str());
        let (status, tone) = access.map_or_else(
            || evidence(s, resource),
            |a| (a.status.clone(), color(&a.status)),
        );
        let mut d = Dialog::new(
            "Privacy",
            title,
            format!("● {}", status.to_uppercase()),
            tone,
            s.at,
        );
        if let Some(a) = access {
            d.pair(
                fact("App", &a.app, Bold),
                fact("PID", a.pid.map_or_else(dash, |v| v.to_string()), Normal),
            );
            if a.source == "PipeWire" {
                d.attribution(&a.app, resource);
            }
            if resource == "Input" && a.status == "open" {
                d.field("Open devices", "An open input device does not show whether keys or pointer activity were read.", Normal);
            }
            d.pair(
                fact("Source", &a.source, Blue),
                fact("Permission", &a.permission, Normal),
            );
            if indices.len() == 1 {
                d.field("Device", &a.device, Normal);
                d.pair(
                    fact("Observed since", timestamp(a.since), Normal),
                    fact("Duration", age(s.at - a.since), Bold),
                );
            }
            if let Some(p) = a.pid.and_then(|pid| s.process(pid)) {
                d.field("Executable", &p.exe, Normal);
                d.pair(
                    fact("CPU", pct(p.cpu), Blue),
                    fact("↑ Upload", rate(p.tx_bps), Purple),
                );
            }
        }
        if indices.len() > 1 {
            d.section("INPUT DEVICES  /  OBSERVED SINCE");
            for &i in indices {
                let a = &s.access[i];
                d.field(
                    age(s.at - a.since),
                    format!("{}  ·  {}", a.device, timestamp(a.since)),
                    Normal,
                );
            }
        }
        if let Some(c) = s.sources.iter().find(|c| c.name == resource) {
            d.section("COVERAGE");
            d.field(&c.state, &c.detail, Normal);
        }
        d.section("RECENT ACTIVITY");
        if let Some(summary) = stream_summary(s, events, resource) {
            d.field("Usage", summary, Accent);
        }
        if let Some(e) = events.iter().find(|e| {
            e.kind == "privacy" && e.resource == resource && e.access_status == "streaming"
        }) {
            d.field(
                "Last stream",
                format!("{} · {} · {}", timestamp(e.at), e.app, e.action),
                Normal,
            );
        }
        if last_access(events, resource).is_none() {
            d.field("History", "No observations in this window", Dim);
        }
        for e in events
            .iter()
            .filter(|e| {
                e.resource == resource
                    && (e.kind == "privacy" || (resource == "Clipboard" && e.kind == "system"))
            })
            .take(20)
        {
            d.field(
                timestamp(e.at).split_whitespace().next().unwrap_or("—"),
                format!("{} · {} · {} · {}", clock(e.at), e.app, e.action, e.detail),
                Normal,
            );
        }
        d
    }

    fn event_dialog(e: &Event) -> Dialog {
        let mut d = Dialog::new(
            &e.kind,
            &e.title,
            e.level.to_uppercase(),
            color(&e.level),
            e.at,
        );
        if !e.detail.is_empty() {
            d.field("Evidence", &e.detail, Normal);
        }
        if matches!(e.kind.as_str(), "privacy" | "detection") {
            d.attribution(&e.app, &e.resource);
        }
        d.section("EVENT");
        d.pair(
            fact("Time", timestamp(e.at), Normal),
            fact("Unix time", e.at, Dim),
        );
        d.pair(
            fact("Action", &e.action, Blue),
            fact("Resource", &e.resource, Normal),
        );
        if !e.app.is_empty() || e.pid.is_some() {
            d.section("PROCESS");
            d.pair(
                fact("App", &e.app, Bold),
                fact(
                    "PID",
                    e.pid.map_or_else(dash, |pid| pid.to_string()),
                    Normal,
                ),
            );
            if e.start > 0 {
                d.field("Process start", timestamp(e.start), Normal);
            }
        }
        d
    }

    pub(super) fn detail_matches(&self, r: &Row, query: &str) -> bool {
        let s = &self.update.snapshot;
        let has = |v: &str| v.to_lowercase().contains(query);
        match &r.subject {
            Subject::Cells => false,
            Subject::Group(exe, ids) => has(exe) || ids.iter().any(|id| has(&id.to_string())),
            Subject::Event(i) => {
                let e = &self.update.events[*i];
                has(&e.detail)
                    || has(&e.resource)
                    || has(&e.action)
                    || has(&timestamp(e.at))
                    || has(&timestamp(e.start))
                    || has(&e.at.to_string())
                    || e.pid.is_some_and(|pid| has(&pid.to_string()))
            }
            Subject::Access(i) => {
                self.access_dialog(&r.cells[0], i)
                    .blocks
                    .iter()
                    .any(|b| match b {
                        Block::Field(Fact(_, v, _)) => has(v),
                        Block::Pair(Fact(_, a, _), Fact(_, b, _)) => has(a) || has(b),
                        _ => false,
                    })
            }
            Subject::Connection(i) => {
                let c = &s.connections[*i];
                has(&timestamp(c.since)) || c.pid.is_some_and(|pid| has(&access_for(s, pid)))
            }
        }
    }

    pub(super) fn describe(&self, r: &Row, headings: &[&str]) -> Dialog {
        let s = &self.update.snapshot;
        if let Some(p) = r.pid.and_then(|id| s.process(id)) {
            return self.process_dialog(p);
        }
        match &r.subject {
            Subject::Connection(i) => self.connection_dialog(&s.connections[*i]),
            Subject::Event(i) => Self::event_dialog(&self.update.events[*i]),
            Subject::Access(i) => self.access_dialog(&r.cells[0], i),
            Subject::Cells | Subject::Group(..) => {
                let mut d = Dialog::new(tabs(self.page)[self.tab], &r.cells[0], "", Accent, s.at);
                for (label, value) in headings.iter().zip(&r.cells).skip(1) {
                    d.field(*label, value, table::column_style(label, value, Normal));
                }
                if let Subject::Group(exe, ids) = &r.subject {
                    d.field("Executable", exe, Normal);
                    d.field(
                        "PIDs",
                        ids.iter()
                            .map(u32::to_string)
                            .collect::<Vec<_>>()
                            .join(", "),
                        Blue,
                    );
                    d.field(
                        "RAM accounting",
                        "Summed resident memory may count shared pages more than once.",
                        Dim,
                    );
                }
                d
            }
        }
    }
}
