use super::*;
use std::collections::{BTreeMap, HashMap};

pub(super) const PAGES: [&str; 8] = [
    "Overview",
    "Processes",
    "Network",
    "System",
    "Privacy",
    "Graphs",
    "History",
    "Settings",
];
pub(super) const OVERVIEW: usize = 0;
pub(super) const PROCESSES: usize = 1;
pub(super) const NETWORK: usize = 2;
pub(super) const SYSTEM: usize = 3;
pub(super) const PRIVACY: usize = 4;
pub(super) const GRAPHS: usize = 5;
/// From here on pages open with a key of their own and have no tab while they are closed.
pub(super) const HISTORY: usize = 6;
pub(super) const SETTINGS: usize = 7;
/// The sections of a page. Overview shows both of its tables at once.
pub(super) fn tabs(page: usize) -> &'static [&'static str] {
    match page {
        OVERVIEW => &["Apps", "Connections"],
        PROCESSES => &["Processes", "Tree", "I/O"],
        NETWORK => &[
            "Connections",
            "Listeners",
            "Interfaces",
            "Packets",
            "Hosts",
            "Diagnostics",
        ],
        HISTORY => &[
            "All",
            "Findings",
            "Privacy",
            "Network",
            "Process",
            "System",
            "Monitoring",
            "Log",
        ],
        SETTINGS => &["Settings", "Storage", "Coverage"],
        _ => &[""],
    }
}

pub(super) fn bytes(n: u64) -> String {
    let mut x = n as f64;
    for unit in ["B", "K", "M", "G", "T", "P"] {
        if x < 1024.0 {
            return if x >= 100. || unit == "B" {
                format!("{x:.0}{unit}")
            } else {
                format!("{x:.1}{unit}")
            };
        }
        x /= 1024.;
    }
    format!("{x:.1}E")
}
pub(super) fn size(n: Option<u64>) -> String {
    n.map(bytes).unwrap_or_else(dash)
}
pub(super) fn rate(n: Option<u64>) -> String {
    n.map(|v| format!("{}/s", bytes(v))).unwrap_or_else(dash)
}
pub(super) fn pct(n: Option<f64>) -> String {
    n.map(|v| format!("{v:.1}%")).unwrap_or_else(dash)
}
pub(super) fn dash() -> String {
    "—".to_owned()
}
pub(super) fn age(n: i64) -> String {
    match n {
        ..0 => dash(),
        0..60 => format!("{n}s"),
        60..3600 => format!("{}m {:02}s", n / 60, n % 60),
        3600..86400 => format!("{}h {:02}m", n / 3600, n / 60 % 60),
        _ => format!("{}d {}h", n / 86400, n / 3600 % 24),
    }
}
/// Seconds between UTC and the clock on the wall at that moment, summer time included.
pub(super) fn zone(at: i64) -> i64 {
    // The start of libc's `struct tm`, the same on Linux and macOS, with room to spare.
    #[repr(C)]
    struct Tm {
        fields: [i32; 9],
        offset: isize,
        spare: [usize; 4],
    }
    unsafe extern "C" {
        fn localtime_r(at: *const i64, tm: *mut Tm) -> *mut Tm;
    }
    if cfg!(test) {
        return 0;
    }
    let mut tm = Tm {
        fields: [0; 9],
        offset: 0,
        spare: [0; 4],
    };
    // SAFETY: both pointers are valid for the call, and the buffer is larger than libc writes.
    if unsafe { localtime_r(&at, &mut tm) }.is_null() {
        return 0;
    }
    tm.offset as i64
}
pub(super) fn clock(at: i64) -> String {
    let at = at + zone(at);
    format!("{:02}:{:02}:{:02}", at / 3600 % 24, at / 60 % 60, at % 60)
}
// Civil date from days since the Unix epoch; H. Hinnant's Gregorian era algorithm.
pub(super) fn timestamp(at: i64) -> String {
    if at <= 0 {
        return dash();
    }
    let time = clock(at);
    let at = at + zone(at);
    let z = at / 86400 + 719468;
    let era = z / 146097;
    let d = z % 146097;
    let y = (d - d / 1460 + d / 36524 - d / 146096) / 365;
    let day = d - (365 * y + y / 4 - y / 100);
    let m = (5 * day + 2) / 153;
    let date = day - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = y + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{date:02} {time}")
}
/// What went through the real cards. A VPN or a bridge passes the same bytes on once more.
pub(super) fn total_net(s: &Snapshot, upload: bool, real: impl Fn(&str) -> bool) -> Option<u64> {
    let any = s.interfaces.iter().any(|i| real(&i.name));
    s.interfaces
        .iter()
        .filter(|i| !i.name.starts_with("lo") && (!any || real(&i.name)))
        .filter_map(|i| if upload { i.tx_bps } else { i.rx_bps })
        .reduce(u64::saturating_add)
}
pub(super) fn color(state: &str) -> Style {
    match state {
        "ok" => Good,
        "critical" => Bad,
        "warning" | "partial" | "unavailable" => Warn,
        "notice" | "open" | "streaming" => Accent,
        _ => Dim,
    }
}
pub(super) fn evidence(s: &Snapshot, resource: &str) -> (String, Style) {
    if s.sources
        .iter()
        .any(|src| src.name == "Privacy" && src.state == "disabled")
    {
        return ("disabled".into(), Dim);
    }
    match s
        .sources
        .iter()
        .find(|c| c.name == resource)
        .map(|c| c.state.as_str())
    {
        Some("ok") => ("Idle".into(), Good),
        Some(state) => (state.into(), color(state)),
        None => ("unobserved".into(), Dim),
    }
}
pub(super) fn last_access<'a>(events: &'a [Event], resource: &str) -> Option<&'a Event> {
    events.iter().find(|e| {
        (e.kind == "privacy" || (resource == "Clipboard" && e.kind == "system"))
            && e.resource == resource
    })
}
// Indices refer to the same sample used to build the table. Only format the opened inspector.
pub(super) enum Subject {
    Cells,
    Event(usize),
    Connection(usize),
}

#[derive(Default)]
pub(super) struct Table {
    pub sort: Option<(usize, bool)>, // the column, and whether it is turned around
    pub keys: &'static [char],
    pub headings: Vec<&'static str>,
    pub widths: Vec<usize>,
    pub rows: Vec<Row>,
    pub empty: &'static str,
}
pub(super) struct Row {
    pub sort_value: Option<columns::Number>,
    pub cells: Vec<String>,
    pub style: Style,
    pub pid: Option<u32>,
    pub subject: Subject,
    pub at: Option<i64>,
}
impl Table {
    /// Sort by a column, and light the letters that do so.
    fn order(&mut self, kind: &str, col: usize, reverse: bool) {
        self.keys = columns::keys(kind);
        self.sort = Some((col, reverse));
        columns::order(self, kind, col, reverse);
    }
    fn columns(&mut self, pairs: &[(&'static str, usize)]) {
        for (name, w) in pairs {
            self.headings.push(name);
            self.widths.push(*w);
        }
    }
    fn add(&mut self, cells: Vec<String>, style: Style) -> &mut Row {
        self.rows.push(Row {
            sort_value: None,
            cells,
            style,
            pid: None,
            subject: Subject::Cells,
            at: None,
        });
        self.rows.last_mut().unwrap()
    }
    fn metric(&mut self, name: &str, value: String) {
        self.add(vec![name.into(), value], Accent);
    }
    fn sources(&mut self, s: &Snapshot, heads: &HashMap<String, String>) {
        self.columns(&[
            ("Source", 18),
            ("Coverage", 13),
            ("Now", 17),
            ("Evidence", 32),
        ]);
        for c in &s.sources {
            self.add(
                vec![
                    c.name.clone(),
                    c.state.clone(),
                    heads.get(&c.name).cloned().unwrap_or_default(),
                    c.detail.clone(),
                ],
                color(&c.state),
            );
        }
    }
    fn events(&mut self, events: &[Event], kind: &str, hidden: &[Event]) {
        let findings = kind == "findings";
        self.columns(&[
            ("Time", 10),
            if findings {
                ("Category", 13)
            } else {
                ("Kind", 12)
            },
            ("Level", 10),
            ("Event", 35),
            ("App", 16),
        ]);
        for (index, e) in events.iter().enumerate() {
            let label = if findings {
                let Some(category) = e.category() else {
                    continue;
                };
                category
            } else if kind.is_empty() || e.kind == kind {
                &e.kind
            } else {
                continue;
            };
            if hidden.contains(e) {
                continue;
            }
            // The same finding again is one line, at its latest time.
            let same = |o: &&Event| findings && o.title == e.title && o.category() == Some(label);
            if events[..index].iter().any(|o| same(&o)) {
                continue;
            }
            let times = events[index..].iter().filter(same).count();
            let r = self.add(
                vec![
                    clock(e.at),
                    label.into(),
                    e.level.clone(),
                    counted(&e.title, times.max(1)),
                    e.app.clone(),
                ],
                color(&e.level),
            );
            r.at = Some(e.at);
            r.subject = Subject::Event(index);
        }
        self.empty = "Nothing happened yet";
    }
}
pub(super) fn access_for(s: &Snapshot, pid: u32) -> String {
    let mut resources = BTreeMap::new();
    for a in s.access.iter().filter(|a| a.pid == Some(pid)) {
        *resources.entry(a.resource.as_str()).or_insert(0) += 1;
    }
    resources
        .into_iter()
        .map(|(name, count)| counted(name, count))
        .collect::<Vec<_>>()
        .join(" ")
}
pub(super) fn counted(name: &str, count: usize) -> String {
    if count > 1 {
        format!("{name} ×{count}")
    } else {
        name.into()
    }
}
fn process_table(t: &mut Table, s: &Snapshot, kind: &str, col: usize, reverse: bool) {
    let flow = |v: Option<u64>| v.map_or_else(dash, |v| format!("{}/s", view::amount(v as f64)));
    let io = kind == "I/O";
    t.columns(&[("Process", 22), ("PID", 8)]);
    if io {
        t.columns(&[
            ("Threads", 10),
            ("Nice", 8),
            ("Read", 11),
            ("Write", 11),
            ("Rx", 9),
            ("Tx", 7),
        ]);
    } else {
        t.columns(&[
            ("CPU", 18),
            ("Memory", 9),
            ("GPU", 7),
            ("Rx", 8),
            ("Tx", 9),
            ("Devices", 12),
            ("User", 7),
            ("State", 6),
        ]);
    }
    for p in &s.processes {
        let access = access_for(s, p.pid);
        let style = if access.is_empty() { Normal } else { Accent };
        let mut cells = vec![p.name.clone(), p.pid.to_string()];
        if io {
            cells.extend([p.threads.to_string(), p.nice.to_string()]);
            cells.extend([p.read_bps, p.write_bps, p.rx_bps, p.tx_bps].map(flow));
        } else {
            cells.extend([
                pct(p.cpu),
                view::amount(p.ram as f64),
                pct(p.gpu),
                flow(p.rx_bps),
                flow(p.tx_bps),
                access,
                p.user.clone(),
                p.state.clone(),
            ]);
        }
        let r = t.add(cells, style);
        r.sort_value = columns::number(p, kind, col);
        r.pid = Some(p.pid);
    }
    t.order(kind, col, reverse);
    if kind == "Tree" {
        branch(t, s);
    }
}
/// Put every process below its parent. Siblings keep the order they were sorted into.
fn branch(t: &mut Table, s: &Snapshot) {
    let parent: HashMap<u32, u32> = s.processes.iter().map(|p| (p.pid, p.ppid)).collect();
    let mut children = HashMap::<u32, Vec<usize>>::new();
    let mut pending = vec![];
    let pid = |i: usize, t: &Table| t.rows[i].pid.unwrap_or(0);
    for i in 0..t.rows.len() {
        let up = parent[&pid(i, t)];
        if up == pid(i, t) || !parent.contains_key(&up) {
            pending.push((i, 0));
        } else {
            children.entry(up).or_default().push(i);
        }
    }
    pending.reverse();
    let mut rows: Vec<_> = std::mem::take(&mut t.rows).into_iter().map(Some).collect();
    while let Some((i, depth)) = pending.pop() {
        let Some(mut row) = rows[i].take() else {
            continue;
        };
        if depth > 0 {
            row.cells[0].insert_str(0, &format!("{}└ ", "  ".repeat(depth.min(6) - 1)));
        }
        let below = row.pid.and_then(|pid| children.get(&pid));
        pending.extend(below.into_iter().flatten().rev().map(|&i| (i, depth + 1)));
        t.rows.push(row);
    }
    t.rows.extend(rows.into_iter().flatten()); // two that call each other parent
}
// Merge overlapping windows rather than adding concurrent readers' durations twice.
pub(super) fn stream_summary(s: &Snapshot, events: &[Event], resource: &str) -> Option<String> {
    let midnight = s.at - (s.at + zone(s.at)).rem_euclid(86400);
    let mut windows: Vec<_> = events
        .iter()
        .filter(|e| {
            e.kind == "privacy"
                && e.resource == resource
                && e.access_status == "streaming"
                && e.action == "stopped"
                && e.at >= midnight
                && e.at <= s.at
        })
        .filter_map(|e| Some((e.observed_since?.max(midnight), e.at)))
        .collect();
    windows.extend(
        s.access
            .iter()
            .filter(|a| a.resource == resource && a.status == "streaming")
            .map(|a| (a.since.max(midnight), s.at)),
    );
    if windows.is_empty() {
        return None;
    }
    windows.sort_unstable();
    let mut end = midnight;
    let mut duration = 0;
    for &(start, stop) in &windows {
        duration += (stop - start.max(end)).max(0);
        end = end.max(stop);
    }
    Some(format!(
        "Today · {} observed streams · ~{} active in this window",
        windows.len(),
        age(duration)
    ))
}
// Linux reports each distinct input-device path. Group only like-for-like opens
// from the same attributed process; never merge anonymous streams by app label.
pub(super) fn access_groups(s: &Snapshot, name: &str) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, a) in s
        .access
        .iter()
        .enumerate()
        .filter(|(_, a)| a.resource == name)
    {
        if name == "Input"
            && a.status == "open"
            && a.pid.is_some()
            && let Some(group) = groups.iter_mut().find(|group| {
                let b = &s.access[group[0]];
                b.pid == a.pid
                    && b.app == a.app
                    && b.source == a.source
                    && b.status == a.status
                    && b.permission == a.permission
            })
        {
            group.push(i);
        } else {
            groups.push(vec![i]);
        }
    }
    groups
}
fn network(t: &mut Table, s: &Snapshot, kind: &str, col: usize) {
    let sort = |r: &mut Row, values: &[Option<u64>]| {
        let value = values.get(col).copied().flatten();
        r.sort_value = value.map(columns::Number::Integer);
    };
    match kind {
        "Listeners" => {
            t.columns(&[
                ("App", 20),
                ("Address", 24),
                ("State", 14),
                ("PID", 9),
                ("Age", 10),
                ("Rx", 9),
                ("Tx", 7),
            ]);
            // One program often listens many times on the same address.
            let mut same = HashMap::new();
            for (index, c) in s.connections.iter().enumerate() {
                if matches!(c.state.as_str(), "LISTEN" | "UNCONN") {
                    let key = (c.pid, &c.app, &c.protocol, &c.local, &c.state);
                    same.entry(key).or_insert_with(Vec::new).push(index);
                }
            }
            let mut groups: Vec<_> = same.into_values().collect();
            groups.sort();
            for group in groups {
                let all = || group.iter().map(|&i| &s.connections[i]);
                let c = &s.connections[group[0]];
                let rx = all().filter_map(|c| c.rx_bps).reduce(u64::saturating_add);
                let tx = all().filter_map(|c| c.tx_bps).reduce(u64::saturating_add);
                let old = s.at - all().map(|c| c.since).min().unwrap_or(s.at);
                let app = if c.app.is_empty() { "-" } else { &c.app };
                let r = t.add(
                    vec![
                        app.into(),
                        counted(&c.local, group.len()),
                        format!("{} {}", c.protocol, c.state.to_lowercase()),
                        c.pid.map(|pid| pid.to_string()).unwrap_or_else(dash),
                        age(old),
                        rate(rx),
                        rate(tx),
                    ],
                    Normal,
                );
                r.subject = Subject::Connection(group[0]);
                let (pid, old) = (c.pid.map(u64::from), old.try_into().ok());
                sort(r, &[None, None, None, pid, old, rx, tx]);
            }
        }
        "Interfaces" => {
            t.columns(&[
                ("Interface", 18),
                ("Received", 12),
                ("Sent", 12),
                ("Drops", 10),
                ("Errors", 10),
                ("Rx", 9),
                ("Tx", 7),
            ]);
            for i in &s.interfaces {
                let mut cells = vec![i.name.clone(), bytes(i.rx), bytes(i.tx)];
                cells.extend([i.drops.to_string(), i.errors.to_string()]);
                cells.extend([rate(i.rx_bps), rate(i.tx_bps)]);
                let totals = [i.rx, i.tx, i.drops, i.errors].map(Some);
                let mut values = vec![None];
                values.extend(totals);
                values.extend([i.rx_bps, i.tx_bps]);
                sort(t.add(cells, Normal), &values);
            }
        }
        "Packets" => {
            t.columns(&[
                ("Interface", 18),
                ("Rx packets", 16),
                ("Tx packets", 16),
                ("Drops", 12),
                ("Errors", 12),
            ]);
            for i in &s.interfaces {
                let counts = [i.rx_packets, i.tx_packets, i.drops, i.errors];
                let mut cells = vec![i.name.clone()];
                cells.extend(counts.map(|n| n.to_string()));
                let mut values = vec![None];
                values.extend(counts.map(Some));
                sort(t.add(cells, Normal), &values);
            }
        }
        "Hosts" => {
            t.columns(&[("Host", 35), ("Apps", 28), ("Sockets", 10)]);
            let mut hosts = BTreeMap::<String, (usize, std::collections::BTreeSet<&str>)>::new();
            for c in &s.connections {
                if matches!(c.state.as_str(), "LISTEN" | "UNCONN") {
                    continue;
                }
                let host = c
                    .remote
                    .parse::<std::net::SocketAddr>()
                    .map(|a| a.ip().to_string())
                    .unwrap_or_else(|_| c.remote.clone());
                let (count, apps) = hosts.entry(host).or_default();
                *count += 1;
                apps.insert(&c.app);
            }
            for (host, (n, apps)) in hosts {
                let apps: Vec<_> = apps.into_iter().filter(|a| !a.is_empty()).collect();
                let r = t.add(vec![host, apps.join(", "), n.to_string()], Normal);
                sort(r, &[None, None, Some(n as u64)]);
            }
        }
        _ => {
            t.columns(&[("Diagnostic", 32), ("Value", 42)]);
            for m in &s.system {
                if let Some(name) = m.name.strip_prefix("Network · ") {
                    t.add(vec![name.into(), m.value.clone()], Normal);
                }
            }
            for c in &s.sources {
                if matches!(
                    c.name.as_str(),
                    "Network" | "Interfaces" | "Sockets" | "TCP rates" | "Packet counters"
                ) {
                    t.add(
                        vec![c.name.clone(), format!("{} · {}", c.state, c.detail)],
                        Normal,
                    );
                }
            }
        }
    }
}
impl App {
    pub(super) fn table(&self) -> Table {
        let mut t = Table {
            empty: "Nothing seen yet",
            ..Default::default()
        };
        let s = &self.update.snapshot;
        let e = &self.update.events;
        let tab = self.tab;
        let kind = tabs(self.page)[tab];
        match (self.page, tab) {
            _ if self.live() => (), // a live view draws itself
            (PROCESSES, _) => process_table(&mut t, s, kind, self.sort, self.reverse),
            (NETWORK, _) => {
                network(&mut t, s, kind, self.sort);
                t.order(kind, self.sort, self.reverse);
            }
            (HISTORY, 0) => t.events(e, "", &[]),
            (HISTORY, 1) => t.events(e, "findings", &self.dismissed),
            (HISTORY, _) => t.events(e, &kind.to_lowercase(), &[]),
            (SETTINGS, 2) => t.sources(s, &self.view.heads),
            _ => self.settings_rows(&mut t),
        }
        if !self.query.is_empty() {
            let query = self.query.to_lowercase();
            t.rows.retain(|r| {
                if let Some(col) = self.filter_column {
                    r.cells
                        .get(col)
                        .is_some_and(|v| v.to_lowercase().contains(&query))
                } else {
                    r.cells.iter().any(|v| v.to_lowercase().contains(&query))
                        || self.detail_matches(r, &query)
                }
            });
        }
        t
    }
    fn settings_rows(&self, t: &mut Table) {
        let cfg = &self.update.cfg;
        t.columns(&[("Setting", 28), ("Value", 16), ("Scope", 48)]);
        if self.tab == 1 {
            let path = config::db_path();
            t.metric("Database", path.display().to_string());
            t.metric(
                "File size",
                size(std::fs::metadata(path).ok().map(|m| m.len())),
            );
            t.metric("History budget", format!("{} GiB", cfg.budget_gib));
            t.metric("Retention", format!("{} days", cfg.retention_days));
            t.metric("Config", config::config_path().display().to_string());
            for kind in [
                "privacy",
                "network",
                "process",
                "detection",
                "action",
                "system",
                "log",
                "monitoring",
                "snapshots",
                "all",
            ] {
                let scope = match kind {
                    "all" => "All events and snapshots",
                    "snapshots" => "All metric and activity snapshots",
                    _ => "Events only · snapshots unaffected",
                };
                t.add(
                    vec!["Clear saved history".into(), kind.into(), scope.into()],
                    Warn,
                );
            }
            return;
        }
        for (name, value, info) in [
            (
                "Privacy",
                cfg.privacy,
                "Capture and input-device observations",
            ),
            ("Network", cfg.network, "Interface and socket observations"),
            (
                "Detailed packet counters",
                cfg.detailed,
                "Kernel diagnostics · no packet contents",
            ),
            (
                "System logs",
                cfg.system_logs,
                "Opt in to local log metadata",
            ),
            (
                "Detection engine",
                cfg.detections,
                "Thresholds, local baselines, threat list",
            ),
            (
                "Desktop notifications",
                cfg.notifications,
                "Notices from the monitoring process",
            ),
            ("Color", cfg.color, "Respect NO_COLOR"),
        ] {
            t.add(
                vec![
                    name.into(),
                    if value { "ON" } else { "OFF" }.into(),
                    info.into(),
                ],
                if value { Good } else { Dim },
            );
        }
        for (name, value, info) in [
            ("Sample interval", cfg.interval, "seconds"),
            ("Storage budget", cfg.budget_gib, "GiB"),
            ("Retention", cfg.retention_days, "days"),
            ("High CPU", cfg.cpu_threshold, "percent"),
            ("High upload", cfg.upload_mib, "MiB/s"),
        ] {
            t.add(vec![name.into(), value.to_string(), info.into()], Blue);
        }
        t.metric(
            "Watched paths",
            format!("{} · edit config", cfg.watch_paths.len()),
        );
        t.metric(
            "Local threat list",
            if cfg.threat_list.is_empty() {
                "Off · edit config".into()
            } else {
                cfg.threat_list.clone()
            },
        );
        t.metric("Config", config::config_path().display().to_string());
    }
}
