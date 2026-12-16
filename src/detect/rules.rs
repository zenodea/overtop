use super::{Frame, Owner};
use crate::model::*;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::process::Command;

const MIB: f64 = 1_048_576.0;
/// How many seconds a load has to last before it is worth a word.
const LASTING: i64 = 10;

#[derive(Default)]
struct Baseline {
    count: u32,
    mean: f64,
    variance: f64,
    over: Option<(&'static str, i64)>, // what it has been beyond, and since when
}

impl Baseline {
    // Exponential moving statistics: compare against the previous samples, then learn. A value
    // beyond them teaches nothing until it has lasted; then it is the new normal.
    fn check(
        &mut self,
        value: Option<f64>,
        limit: u64,
        cpu: bool,
        at: i64,
        who: &Owner,
        label: &str,
    ) -> Option<Event> {
        let Some(value) = value.filter(|v| v.is_finite() && *v >= 0.) else {
            *self = Self::default();
            return None;
        };
        let old = self.mean;
        let delta = value - old;
        let spike =
            self.count >= 10 && delta > (4. * self.variance.sqrt()).max(if cpu { 40. } else { 1. });
        let (metric, unit) = if cpu {
            ("CPU", "%")
        } else {
            ("Upload", " MiB/s")
        };
        let (action, reason) = if limit > 0 && value >= limit as f64 {
            ("threshold", format!("configured threshold {limit}{unit}"))
        } else if spike {
            (
                "anomaly",
                format!(
                    "recent mean {old:.2}{unit}; >4 standard deviations above baseline for {LASTING} s"
                ),
            )
        } else {
            self.over = None;
            self.learn(value);
            return None;
        };
        let since = match self.over {
            Some((was, since)) if was == action => since,
            _ => at,
        };
        self.over = Some((action, since));
        if action == "threshold" {
            self.learn(value);
        }
        if at - since < LASTING {
            return None;
        }
        if action == "anomaly" {
            *self = Self::default();
        }
        let mut event = who.event(
            at,
            "detection",
            action,
            metric,
            format!("{metric} {action} · {label}"),
        );
        event.detail = format!("{label}: {value:.2}{unit}; {reason}");
        Some(event)
    }

    fn learn(&mut self, value: f64) {
        let delta = value - self.mean;
        let weight = if self.count == 0 { 1. } else { 0.1 };
        self.mean += weight * delta;
        self.variance = (1. - weight) * (self.variance + weight * delta * delta);
        self.count = self.count.saturating_add(1);
    }
}

#[derive(Default)]
struct Threats {
    path: String,
    checked: i64,
    ips: HashSet<IpAddr>,
    error: Option<String>,
}

impl Threats {
    fn read(path: &str) -> Result<HashSet<IpAddr>, String> {
        const MAX: u64 = 1 << 20;
        if !std::path::Path::new(path).is_file() {
            return Err("Expected a local regular file".into());
        }
        let mut text = String::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX + 1).read_to_string(&mut text))
            .map_err(|e| e.to_string())?;
        if text.len() > MAX as usize {
            return Err("IP list exceeds 1 MiB".into());
        }
        let mut ips = HashSet::new();
        for (i, line) in text.lines().enumerate() {
            let entry = line.split('#').next().unwrap_or_default().trim();
            if !entry.is_empty() {
                let ip: IpAddr = entry
                    .parse()
                    .map_err(|_| format!("Expected one IP address on line {}", i + 1))?;
                ips.insert(ip);
            }
        }
        Ok(ips)
    }

    fn refresh(&mut self, path: &str, s: &mut Snapshot) {
        if self.path != path || !(0..60).contains(&s.at.saturating_sub(self.checked)) {
            self.checked = s.at;
            self.path = path.into();
            match Self::read(path) {
                Ok(ips) => {
                    self.ips = ips;
                    self.error = None;
                }
                Err(e) => {
                    self.ips.clear();
                    self.error = Some(e);
                }
            }
        }
        if let Some(error) = &self.error {
            s.source("Local IP list", "unavailable", error);
        } else {
            s.source(
                "Local IP list",
                "ok",
                format!("{} exact IP addresses", self.ips.len()),
            );
        }
    }
}

#[derive(Default)]
pub(super) struct Rules {
    seen: HashMap<(String, String), i64>,
    recent: HashMap<(String, String, String), i64>,
    processes: HashMap<(u32, i64), [Baseline; 2]>,
    cpu: Baseline,
    interfaces: HashMap<String, Baseline>,
    threats: Threats,
    notified: Option<i64>,
}

fn identity(event: &Event) -> (String, String, String) {
    (
        event.action.clone(),
        event.app.clone(),
        event.resource.clone(),
    )
}

impl Rules {
    pub(super) fn new(history: &[Event]) -> Self {
        let mut rules = Self::default();
        for e in history {
            if e.kind == "privacy" || (e.kind == "detection" && e.action == "first_seen") {
                rules
                    .seen
                    .entry((e.app.clone(), e.resource.clone()))
                    .or_insert(e.at);
            }
            if e.kind == "detection" {
                rules.recent.entry(identity(e)).or_insert(e.at);
            }
        }
        rules
    }

    pub(super) fn prepare(&mut self, s: &mut Snapshot, cfg: &Settings, reset: bool) {
        if reset || !cfg.detections {
            self.processes.clear();
            self.cpu = Baseline::default();
            self.interfaces.clear();
        }
        if cfg.detections && cfg.network && !cfg.threat_list.is_empty() {
            self.threats.refresh(&cfg.threat_list, s);
        } else {
            self.threats = Threats::default();
        }
    }

    pub(super) fn inspect(
        &mut self,
        s: &Snapshot,
        cfg: &Settings,
        frame: &Frame,
        events: &mut Vec<Event>,
    ) {
        let mut alerts = Vec::new();
        let at = s.at;
        let window = cfg.retention_days.saturating_mul(86_400);
        self.seen.retain(|_, last| at.abs_diff(*last) <= window);
        for (session, (status, _)) in &frame.sessions {
            let owner = &session.owner;
            if !matches!(status.as_str(), "streaming" | "open") || owner.app.is_empty() {
                continue;
            }
            let key = (owner.app.clone(), session.resource.clone());
            let new = self.seen.insert(key, at).is_none();
            if !cfg.detections {
                continue;
            }
            if new {
                let mut event = owner.event(
                    at,
                    "detection",
                    "first_seen",
                    &session.resource,
                    format!("First observed: {} · {}", owner.app, session.resource),
                );
                event.detail = format!(
                    "{status} via {}; no earlier observation for this app name and resource in recent history",
                    session.source
                );
                alerts.push(event);
            }
            if cfg.network
                && owner.start > 0
                && let Some(pid) = owner.pid
                && let Some(tx) = s.process(pid).and_then(|p| p.tx_bps).filter(|v| *v > 0)
            {
                let mut event = owner.event(
                    at,
                    "detection",
                    "overlap",
                    &session.resource,
                    format!("{} · {} {status} and upload", owner.app, session.resource),
                );
                event.detail = format!(
                    "{status} via {}; same PID {pid} sent {tx} B/s in this sample. Traffic contents and purpose are unknown.",
                    session.source
                );
                alerts.push(event);
            }
        }
        if !cfg.detections {
            return;
        }
        let system = Owner::default();
        alerts.extend(self.cpu.check(
            s.hardware.cpu,
            cfg.cpu_threshold,
            true,
            at,
            &system,
            "System",
        ));
        self.processes
            .retain(|(pid, start), _| frame.processes.get(pid).is_some_and(|p| p.start == *start));
        for p in &s.processes {
            let Some(owner) = frame.processes.get(&p.pid) else {
                continue;
            };
            if p.start == 0 {
                continue;
            }
            let [cpu, tx] = self.processes.entry((p.pid, p.start)).or_default();
            alerts.extend(cpu.check(p.cpu, 0, true, at, owner, owner.label()));
            let upload = p.tx_bps.filter(|_| cfg.network).map(|v| v as f64 / MIB);
            alerts.extend(tx.check(upload, cfg.upload_mib, false, at, owner, owner.label()));
        }
        self.interfaces
            .retain(|name, _| cfg.network && s.interfaces.iter().any(|i| &i.name == name));
        if cfg.network {
            for iface in &s.interfaces {
                if matches!(iface.name.as_str(), "lo" | "lo0") {
                    continue;
                }
                let tx = self.interfaces.entry(iface.name.clone()).or_default();
                let upload = iface.tx_bps.map(|v| v as f64 / MIB);
                if let Some(mut event) =
                    tx.check(upload, cfg.upload_mib, false, at, &system, &iface.name)
                {
                    event.resource = format!("Upload · {}", iface.name);
                    alerts.push(event);
                }
            }
        }
        if !self.threats.ips.is_empty() {
            for c in &s.connections {
                let Ok(ip) = c
                    .remote
                    .parse::<SocketAddr>()
                    .map(|v| v.ip())
                    .or_else(|_| c.remote.parse::<IpAddr>())
                else {
                    continue;
                };
                if ip.is_unspecified() || !self.threats.ips.contains(&ip) {
                    continue;
                }
                let mut event = frame.owner(c.pid, &c.app).event(
                    at,
                    "detection",
                    "ip_match",
                    &ip.to_string(),
                    format!("Remote IP matches local list · {ip}"),
                );
                event.detail = format!(
                    "{} {} → {} · {}. Exact list match, not proof of malicious activity.",
                    c.protocol, c.local, c.remote, c.state
                );
                alerts.push(event);
            }
        }
        // Require five quiet minutes before repeating the same alert, even across restarts.
        self.recent.retain(|_, last| at.abs_diff(*last) < 300);
        // The whole machine is busy because an app is: the app is the news.
        let told: Vec<_> = (self.recent.iter())
            .filter(|((action, app, _), last)| {
                action == "anomaly" && !app.is_empty() && at.abs_diff(**last) < 60
            })
            .map(|((_, _, what), _)| what.clone())
            .chain(
                (alerts.iter())
                    .filter(|e| e.action == "anomaly" && !e.app.is_empty())
                    .map(|e| e.resource.clone()),
            )
            .collect();
        alerts.retain(|e| {
            let known = || {
                told.iter()
                    .any(|what| e.resource.starts_with(what.as_str()))
            };
            e.action != "anomaly" || !e.app.is_empty() || !known()
        });
        let before = events.len();
        for mut event in alerts {
            if self.recent.insert(identity(&event), at).is_some() {
                continue;
            }
            event.level = if event.action == "first_seen" {
                "notice"
            } else {
                "warning"
            }
            .into();
            events.push(event);
        }
        if cfg.notifications
            && events.len() > before
            && self.notified.is_none_or(|last| at.abs_diff(last) >= 60)
        {
            self.notified = Some(at);
            if let Err(error) = notify() {
                let mut event = Event::new(
                    at,
                    "monitoring",
                    "unavailable",
                    "Desktop notification failed",
                );
                event.detail = error;
                events.push(event);
            }
        }
    }
}

// Keep app names, endpoints and other untrusted/private text out of commands and lock screens.
fn notify() -> Result<(), String> {
    let (program, args) = if cfg!(target_os = "macos") {
        (
            "/usr/bin/osascript",
            [
                "-e",
                r#"display notification "New local detection. Open Overtop for details." with title "Overtop""#,
            ],
        )
    } else {
        (
            "/usr/bin/notify-send",
            ["Overtop", "New local detection. Open Overtop for details."],
        )
    };
    crate::command::output(Command::new(program).args(args), 1000, 1024).map(|_| ())
}
