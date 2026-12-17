//! What the live pages know: one sample after another, folded into apps, connections, devices and
//! their recent history. Nothing here draws. A saved moment is the same thing, replayed.
use super::*;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::Path,
    sync::mpsc,
    thread,
};

/// Seconds on the clock of the world it belongs to, and the value.
pub(super) type Series = VecDeque<(f64, f64)>;

#[derive(Clone, Default)]
pub(super) struct Program {
    pub exe: String,
    pub procs: usize,
    pub cpu: f64, // lightly smoothed, so the list does not shuffle on every sample
    pub gpu: f64,
    pub ram: u64,
    pub rx: u64,
    pub tx: u64,
    pub io: u64, // read and written
    pub devices: Vec<String>,
    pub trend: Series,
    pub flow: [Series; 2], // down, up
    pub born: f64,
    pub seen: usize,
    pub gone: Option<f64>,
}

#[derive(Clone)]
pub(super) struct Conn {
    pub proto: String,
    pub state: String,
    pub sockets: usize,
    pub rx: u64,
    pub tx: u64,
    pub local: String,
    pub pid: Option<u32>,
    pub flow: [Series; 2],
    pub moved: [f64; 2], // bytes down and up since first seen
    pub trend: Series,
    pub born: f64,
    pub since: i64, // first seen by whoever recorded it, which may be long before this session
    pub gone: Option<f64>,
}

#[derive(Clone)]
pub(super) struct Device {
    pub resource: String,
    pub app: String,
    pub status: String,
    pub source: String,
    pub from: f64,
    pub to: Option<f64>,
}

/// One part of the machine that reports temperatures.
#[derive(Clone)]
pub(super) struct Part {
    pub sensors: Vec<(String, f64)>, // hottest first
    pub trend: Series,
    pub low: f64,
    pub high: f64,
}

pub(super) const SENSES: [&str; 7] = [
    "Microphone",
    "Screen",
    "Camera",
    "System audio",
    "Input",
    "Screenshot",
    "Clipboard",
];

/// The desktop receives every key press first, so it always holds the keyboard and mouse.
const DESKTOPS: [&str; 12] = [
    "Hyprland",
    "sway",
    "niri",
    "river",
    "labwc",
    "gnome-shell",
    "kwin_wayland",
    "cosmic-comp",
    "Xorg",
    "systemd-logind",
    // Parts of macOS that handle shortcuts and accessibility.
    "universalaccessd",
    "ViewBridgeAuxiliary",
];

pub(super) fn calm(resource: &str, app: &str) -> bool {
    resource == "Input" && DESKTOPS.contains(&app)
}

/// One app, one name: climb to the first process that runs this executable.
pub(super) fn label(s: &Snapshot, p: &Process) -> Option<String> {
    let file = |p: &Process| {
        p.exe
            .trim_end_matches(" (deleted)")
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string()
    };
    let exe = file(p);
    if p.ram == 0 {
        return None; // kernel threads
    }
    let script = exe.starts_with("node") || exe.starts_with("python");
    let mut root = p;
    while !script
        && !exe.is_empty()
        && let Some(up) = s.process(root.ppid).filter(|q| q.exe == p.exe)
    {
        root = up;
    }
    Some(if root.name.len() >= 15 && !exe.is_empty() {
        exe
    } else {
        root.name.clone()
    })
}

pub(super) fn push(series: &mut Series, at: f64, v: f64) {
    series.push_back((at, v));
    if series.len() > 900 {
        series.pop_front();
    }
}

/// The measured line between two samples. None before the first one.
pub(super) fn value(series: &Series, at: f64) -> Option<f64> {
    let i = series.partition_point(|&(t, _)| t <= at);
    let a = series.get(i.checked_sub(1)?)?;
    Some(series.get(i).map_or(a.1, |b| {
        let f = (at - a.0) / (b.0 - a.0);
        a.1 + (b.1 - a.1) * f * f * (3. - 2. * f) // round each step, never overshoot a peak
    }))
}

/// The last whole second, averaged: graphs show every wiggle, numbers stay readable.
pub(super) fn recent(series: &Series, now: f64) -> f64 {
    let (n, sum) = series
        .iter()
        .rev()
        .skip_while(|v| v.0 > now.floor())
        .take(4)
        .fold((0., 0.), |(n, s), v| (n + 1., s + v.1));
    if n > 0. { sum / n } else { 0. }
}

/// The desktop's own note about something that happened.
#[derive(Clone)]
pub(super) struct Note {
    pub at: f64,
    pub stamp: i64,
    pub app: String,
    pub text: String,
    pub tone: Style,
    pub times: usize, // the same thing again, without anything else in between
}
/// Already there at the first look, so nobody knows since when.
pub(super) const BEFORE: f64 = -1e9;
pub(super) const LINGER: f64 = 8.; // closed rows stay this long, counting down

#[derive(Clone, Default)]
pub(super) struct World {
    pub now: f64,
    /// A replayed moment does not move, so its graphs end at the last reading.
    pub still: bool,
    /// When this session began to watch. Samples from before it are further apart.
    pub began: f64,
    pub snap: Snapshot,
    pub samples: usize,
    pub load: [Series; 5], // cpu, ram, gpu, down, up
    pub apps: BTreeMap<String, Program>,
    pub family: HashMap<String, Vec<usize>>, // the processes of each app, busiest first
    pub tracks: HashMap<u32, (i64, Series)>, // load of each process, with when it began
    pub conns: BTreeMap<(String, String), Conn>,
    pub devices: Vec<Device>,
    pub notes: VecDeque<Note>,
    pub parts: BTreeMap<String, Part>,
    pub flows: HashMap<&'static str, Series>, // extra histories for the panels
    pub heads: HashMap<String, String>,       // the live value of each source
    pub names: HashMap<String, String>,       // what an input device calls itself
    pub usb: Vec<String>,
    known: [HashSet<String>; 2], // processes and connections of the last look
    fast: bool,                  // the meter delivers, so samples need not
    told: i64,                   // events up to here are in the notes
}

impl World {
    /// Show a saved moment with the history that led to it, oldest sample first.
    /// The last of them is put at `now` on the clock.
    pub fn replay(samples: &[&Snapshot], events: &[Event], now: f64) -> Self {
        let mut world = Self::default();
        let end = samples.last().map_or(0, |s| s.at);
        for s in samples {
            world.now = now + (s.at - end) as f64;
            // Newest first, so what had happened by then is the rest of the list.
            let past = events.partition_point(|e| e.at > s.at);
            world.ingest((*s).clone(), &events[past..]);
        }
        world.began = now;
        world
    }
    /// How far behind graphs run, so the next reading is already known when they reach it.
    pub fn lag(&self, series: &Series) -> f64 {
        let i = series.partition_point(|v| v.0 < self.began);
        let every = (series.get(i))
            .zip(series.back())
            .map_or(0., |(a, z)| (z.0 - a.0) / (series.len() - i) as f64);
        match every {
            _ if self.still => 0.,
            0.8.. => every + 0.25,
            _ => 0.3,
        }
    }
    /// What can be said about a device nobody holds. Never claims more than was checked.
    pub fn sight(&self, resource: &str) -> &'static str {
        let state = |name: &str| {
            let found = self.snap.sources.iter().find(|s| s.name == name);
            found.map(|s| s.state.as_str())
        };
        match state(resource) {
            _ if state("Privacy") == Some("disabled") => "off",
            Some("disabled") => "off",
            Some("unavailable") => "can't see",
            Some(_) => "none seen",
            None => "not checked",
        }
    }
    /// How old a connection is, and whether that is only the least it can be.
    pub fn age(&self, c: &Conn) -> (f64, bool) {
        if c.born > BEFORE {
            return (self.now - c.born, false);
        }
        let known = if c.since > 0 {
            (self.snap.at - c.since) as f64
        } else {
            0.
        };
        (known.max(self.watched()), true)
    }
    /// Seconds since the first sample.
    pub fn watched(&self) -> f64 {
        self.load[1].front().map_or(0., |v| self.now - v.0)
    }
    pub fn held(&self, resource: &str) -> Option<&Device> {
        let mut open = self.devices.iter().filter(|d| d.to.is_none());
        open.find(|d| d.resource == resource)
    }

    fn say(&mut self, app: &str, text: String, tone: Style) {
        self.jot(Note {
            at: self.now,
            stamp: self.snap.at,
            app: app.into(),
            text,
            tone,
            times: 1,
        });
    }
    fn jot(&mut self, mut note: Note) {
        // What keeps happening within the hour stays one line, with a count.
        let recent = |n: &&Note| note.stamp - n.stamp < 3600;
        let again = (self.notes.iter().take_while(recent))
            .position(|n| (&n.app, &n.text) == (&note.app, &note.text));
        if let Some(old) = again.and_then(|i| self.notes.remove(i)) {
            note.times += old.times;
        }
        self.notes.push_front(note);
        self.notes.truncate(200);
    }
    /// A dismissed finding leaves the activity list too.
    pub fn forget(&mut self, e: &Event) {
        let same = |n: &Note| n.app == e.app && e.title.contains(&n.text);
        self.notes.retain(|n| !same(n));
    }
    /// Findings, log lines and gaps come from the collectors. Apps, connections and devices are
    /// followed here, so their events only fill in what happened before the first sample.
    fn hear(&mut self, events: &[Event], first: bool) {
        let after = std::mem::replace(&mut self.told, self.snap.at);
        let fresh = events.iter().filter(|e| {
            !matches!(e.kind.as_str(), "network" | "process")
                && if first {
                    e.at <= self.snap.at
                } else {
                    e.at > after && e.kind != "privacy"
                }
        });
        let mut notes: Vec<_> = fresh
            .take(60)
            .map(|e| {
                // The app has a place of its own on the line.
                let (head, tail) = (format!("{} · ", e.app), format!(" · {}", e.app));
                let text = e.title.strip_prefix(&head).unwrap_or(&e.title);
                Note {
                    at: self.now - (self.snap.at - e.at) as f64,
                    stamp: e.at,
                    app: e.app.clone(),
                    text: text.strip_suffix(&tail).unwrap_or(text).into(),
                    tone: match e.level.as_str() {
                        "critical" => Bad,
                        "warning" => Warn,
                        _ => Normal,
                    },
                    times: 1,
                }
            })
            .collect();
        notes.sort_by_key(|n| n.stamp);
        for n in notes {
            self.jot(n);
        }
    }

    pub fn ingest(&mut self, s: Snapshot, events: &[Event]) {
        let first = self.samples == 0;
        let born = if first { BEFORE } else { self.now };
        let now = self.now;
        self.samples += 1;

        let h = &s.hardware;
        push(
            &mut self.load[1],
            now,
            h.ram_used as f64 * 100. / h.ram_total.max(1) as f64,
        );
        push(&mut self.load[2], now, h.gpu.unwrap_or(0.));
        if !self.fast {
            push(&mut self.load[0], now, h.cpu.unwrap_or(0.));
            for (i, up) in [(3, false), (4, true)] {
                push(
                    &mut self.load[i],
                    now,
                    total_net(&s, up, physical).unwrap_or(0) as f64,
                );
            }
        }

        let mut parts: BTreeMap<String, Vec<(String, f64)>> = BTreeMap::new();
        for m in &h.sensors {
            let v = m.value.strip_suffix(" °C").and_then(|v| v.parse().ok());
            if let (Some((chip, sensor)), Some(v)) = (m.name.split_once(" · "), v) {
                let part = match chip {
                    "coretemp" | "k10temp" => "CPU",
                    "nvme" => "SSD",
                    "amdgpu" | "nouveau" => "GPU",
                    "spd5118" => "Memory",
                    "acpitz" => "Board",
                    "cros_ec" => "Controller",
                    c if c.starts_with("iwlwifi") => "Wi-Fi",
                    c => c,
                };
                parts
                    .entry(part.into())
                    .or_default()
                    .push((sensor.into(), v));
            }
        }
        self.parts.retain(|name, _| parts.contains_key(name));
        for (name, mut sensors) in parts {
            sensors.sort_by(|a, b| b.1.total_cmp(&a.1));
            let v = sensors[0].1;
            let part = self.parts.entry(name).or_insert(Part {
                sensors: vec![],
                trend: Series::new(),
                low: v,
                high: v,
            });
            (part.low, part.high) = (part.low.min(v), part.high.max(v));
            push(&mut part.trend, now, v);
            part.sensors = sensors;
        }

        let mut tracks = std::mem::take(&mut self.tracks);
        for p in &s.processes {
            let old = tracks.remove(&p.pid).filter(|t| t.0 == p.start);
            let mut track = old.map_or_else(Series::new, |t| t.1);
            push(&mut track, now, p.cpu.unwrap_or(0.));
            if track.len() > 70 {
                track.pop_front();
            }
            self.tracks.insert(p.pid, (p.start, track));
        }
        self.family.clear();
        let mut owner = HashMap::new();
        let mut fresh: BTreeMap<String, Program> = BTreeMap::new();
        for (i, p) in s.processes.iter().enumerate() {
            let Some(name) = label(&s, p) else { continue };
            self.family.entry(name.clone()).or_default().push(i);
            owner.insert(p.pid, name.clone());
            let a = fresh.entry(name).or_default();
            a.exe = p.exe.clone();
            a.procs += 1;
            a.cpu += p.cpu.unwrap_or(0.);
            a.gpu += p.gpu.unwrap_or(0.);
            a.ram += p.ram;
            a.rx += p.rx_bps.unwrap_or(0);
            a.tx += p.tx_bps.unwrap_or(0);
            a.io += p.read_bps.unwrap_or(0) + p.write_bps.unwrap_or(0);
        }
        for mine in self.family.values_mut() {
            let cpu = |i: &usize| s.processes[*i].cpu.unwrap_or(0.);
            mine.sort_by(|a, b| cpu(b).total_cmp(&cpu(a)));
        }
        let mut said = vec![];
        for (name, mut a) in fresh {
            let old = self.apps.remove(&name).filter(|o| o.gone.is_none());
            if old.is_none() {
                a.born = born;
            }
            if let Some(o) = old {
                a.cpu = o.cpu * 0.55 + a.cpu * 0.45;
                (a.trend, a.flow, a.born, a.seen) = (o.trend, o.flow, o.born, o.seen);
            }
            a.seen += 1;
            if a.seen == 3 && !first && a.born > BEFORE {
                said.push((name.clone(), "started".to_string()));
            }
            push(&mut a.trend, now, a.cpu);
            push(&mut a.flow[0], now, a.rx as f64);
            push(&mut a.flow[1], now, a.tx as f64);
            a.gone = None;
            self.apps.insert(name, a);
        }
        let live: HashSet<_> = owner.values().collect();
        self.apps.retain(|name, a| {
            if live.contains(name) {
                return true;
            }
            if a.gone.is_none() {
                if a.seen >= 3 {
                    said.push((name.clone(), "exited".into()));
                }
                a.gone = Some(now);
                (a.cpu, a.gpu, a.rx, a.tx, a.io) = (0., 0., 0, 0, 0);
            }
            a.seen >= 3 && now - a.gone.unwrap() < LINGER
        });

        let mut conns: BTreeMap<(String, String), Conn> = BTreeMap::new();
        for c in &s.connections {
            if matches!(c.state.as_str(), "LISTEN" | "UNCONN") {
                continue;
            }
            let app = c
                .pid
                .and_then(|p| owner.get(&p))
                .cloned()
                .unwrap_or_else(|| "unknown".into());
            let e = conns
                .entry((app, c.remote.clone()))
                .or_insert_with(|| Conn {
                    proto: c.protocol.clone(),
                    state: c.state.clone(),
                    sockets: 0,
                    rx: 0,
                    tx: 0,
                    local: c.local.clone(),
                    pid: c.pid,
                    flow: Default::default(),
                    moved: [0.; 2],
                    trend: Series::new(),
                    born,
                    since: c.since,
                    gone: None,
                });
            e.since = e.since.min(c.since);
            e.sockets += 1;
            e.rx += c.rx_bps.unwrap_or(0);
            e.tx += c.tx_bps.unwrap_or(0);
            if c.state == "ESTABLISHED" {
                e.state = c.state.clone();
            }
        }
        for (key, mut old) in std::mem::take(&mut self.conns) {
            if let Some(c) = conns.get_mut(&key) {
                if old.gone.is_none() {
                    c.born = old.born;
                }
                c.trend = old.trend;
                c.flow = old.flow;
                c.moved = old.moved;
            } else {
                let gone = *old.gone.get_or_insert(now);
                (old.rx, old.tx) = (0, 0);
                if now - gone < LINGER && key.0 != "unknown" {
                    conns.insert(key, old);
                }
            }
        }
        for (key, c) in &mut conns {
            push(&mut c.trend, now, (c.rx + c.tx) as f64);
            for (i, v) in [c.rx as f64, c.tx as f64].into_iter().enumerate() {
                c.moved[i] += v * c.flow[i].back().map_or(0., |l| now - l.0);
                push(&mut c.flow[i], now, v);
            }
            if !first && c.born == now && key.0 != "unknown" {
                said.push((key.0.clone(), format!("→ {}", key.1)));
            }
        }
        self.conns = conns;
        for a in self.apps.values_mut() {
            a.devices.clear();
        }
        self.snap = s;
        self.hear(events, first);
        for (app, text) in said {
            self.say(&app, text, Normal);
        }
        self.watch(events, first);
        self.learn();
    }

    pub fn pulse_in(&mut self, v: [f64; 3]) {
        self.fast = true;
        for (i, v) in [0, 3, 4].into_iter().zip(v) {
            push(&mut self.load[i], self.now, v);
        }
    }

    /// Keep the histories that only the panels show.
    fn learn(&mut self) {
        let now = self.now;
        let seen: [HashSet<String>; 2] = [
            self.snap
                .processes
                .iter()
                .map(|p| format!("{} {}", p.pid, p.start))
                .collect(),
            self.snap
                .connections
                .iter()
                .filter(|c| c.state != "LISTEN")
                .map(|c| format!("{} {}", c.local, c.remote))
                .collect(),
        ];
        for ((old, new), name) in self.known.iter().zip(&seen).zip(["started", "opened"]) {
            let fresh = if old.is_empty() {
                0
            } else {
                new.difference(old).count()
            };
            push(self.flows.entry(name).or_default(), now, fresh as f64);
        }
        self.known = seen;
        for (name, way) in [("packets in", "RX"), ("packets out", "TX")] {
            let tail = format!(" {way} packets/s");
            // Not sum(): without any numbers that is minus zero.
            let sum = self
                .snap
                .system
                .iter()
                .filter_map(|m| {
                    let card = m.name.strip_prefix("Network · ")?.strip_suffix(&tail)?;
                    physical(card).then(|| m.value.parse::<f64>().ok())?
                })
                .fold(0., |a, b: f64| a + b);
            push(self.flows.entry(name).or_default(), now, sum);
        }
        let (rx, tx) = self
            .conns
            .values()
            .fold((0, 0), |(r, t), c| (r + c.rx, t + c.tx));
        push(self.flows.entry("tcp in").or_default(), now, rx as f64);
        push(self.flows.entry("tcp out").or_default(), now, tx as f64);
        let (read, written) = (self.snap.hardware.read_bps, self.snap.hardware.write_bps);
        for (name, v) in [("disk read", read), ("disk written", written)] {
            push(
                self.flows.entry(name).or_default(),
                now,
                v.unwrap_or(0) as f64,
            );
        }
        if let Some(v) = self.battery().map(|v| v.0) {
            push(self.flows.entry("battery").or_default(), now, v);
        }
        for a in self.snap.access.iter().filter(|a| a.resource == "Input") {
            if !self.names.contains_key(&a.device) {
                let id = a.device.rsplit('/').next().unwrap_or("");
                let name = std::fs::read_to_string(format!("/sys/class/input/{id}/device/name"));
                let name = name.map_or(a.device.clone(), |n| n.trim().into());
                self.names.insert(a.device.clone(), name);
            }
        }
        let names: Vec<String> = self.snap.sources.iter().map(|s| s.name.clone()).collect();
        self.heads = names
            .into_iter()
            .map(|n| {
                let head = self.about(&n).head;
                (n, head)
            })
            .collect();
    }

    /// The numbers in "12 of 34 bytes", for everything recorded under such a name.
    fn bytes(&self, group: &str) -> Vec<(&str, Vec<f64>)> {
        let all = self.snap.system.iter().filter_map(|m| {
            let words = m.value.split(' ').filter_map(|v| v.parse().ok());
            Some((m.name.strip_prefix(group)?, words.collect()))
        });
        all.collect()
    }
    pub fn free(&self) -> Option<f64> {
        self.bytes("Memory · Free").first()?.1.first().copied()
    }
    /// Name, used and total of every drive. Older samples only know the main one.
    pub fn drives(&self) -> Vec<(&str, f64, f64)> {
        let mut all: Vec<_> = self
            .bytes("Storage · ")
            .into_iter()
            .filter_map(|(path, v)| {
                let name = path.rsplit('/').next().filter(|n| !n.is_empty());
                Some((name.unwrap_or("root"), *v.first()?, *v.get(1)?))
            })
            .collect();
        let h = &self.snap.hardware;
        if let (true, Some(used), Some(total)) = (all.is_empty(), h.disk_used, h.disk_total) {
            all.push(("root", used as f64, total as f64));
        }
        all
    }

    pub fn battery(&self) -> Option<(f64, &str)> {
        let m = self
            .snap
            .hardware
            .sensors
            .iter()
            .find(|m| m.name.starts_with("Battery"))?;
        let (n, state) = m.value.split_once("% ")?;
        Some((n.parse().ok()?, state))
    }

    /// Follow who holds which device, and say so when it changes.
    /// The app on screen that a reported name belongs to: "Google Chrome input" is chrome.
    fn known_app(&self, name: &str) -> String {
        let Some(plain) = name.strip_suffix(" (reported)") else {
            return name.into();
        };
        let same = |app: &&String| {
            let mut words = plain.split_whitespace();
            app.eq_ignore_ascii_case(plain) || words.any(|w| app.eq_ignore_ascii_case(w))
        };
        self.apps.keys().find(same).map_or(plain, |a| a).into()
    }
    fn watch(&mut self, events: &[Event], first: bool) {
        let mut held: Vec<(String, String, String, String, i64)> = vec![];
        let heard = |r: &str| {
            let mut all = self.snap.access.iter();
            all.any(|a| a.resource == r && a.status == "streaming")
        };
        for a in &self.snap.access {
            // The sound server holds the device for whoever listens. Once that is known, it is
            // only the messenger.
            let server = matches!(
                a.app.as_str(),
                "pipewire" | "pipewire-pulse" | "wireplumber" | "pulseaudio"
            );
            if server && a.status == "open" && heard(&a.resource) {
                continue;
            }
            let app = a
                .pid
                .and_then(|p| self.snap.process(p))
                .and_then(|p| label(&self.snap, p))
                .unwrap_or_else(|| self.known_app(&a.app));
            match held.iter_mut().find(|h| h.0 == a.resource && h.1 == app) {
                Some(h) => h.4 = h.4.min(a.since),
                None => held.push((
                    a.resource.clone(),
                    app,
                    a.status.clone(),
                    a.source.clone(),
                    a.since,
                )),
            }
        }
        if first {
            // Uses that ended before this window opened, as far as history tells.
            for e in events.iter().rev() {
                if let ("privacy", "stopped", Some(since)) =
                    (e.kind.as_str(), e.action.as_str(), e.observed_since)
                {
                    let ago = |t: i64| self.now - (self.snap.at - t) as f64;
                    self.devices.push(Device {
                        resource: e.resource.clone(),
                        app: self.known_app(&e.app),
                        status: e.access_status.clone(),
                        source: "history".into(),
                        from: ago(since),
                        to: Some(ago(e.at)),
                    });
                }
            }
        }
        let now = self.now;
        let mut said = vec![];
        for d in self.devices.iter_mut().filter(|d| d.to.is_none()) {
            if !held.iter().any(|h| h.0 == d.resource && h.1 == d.app) {
                d.to = Some(now);
                said.push((
                    d.app.clone(),
                    format!("released {}", d.resource.to_lowercase()),
                    Normal,
                ));
            }
        }
        for (resource, app, status, source, since) in held {
            if let Some(a) = self.apps.get_mut(&app)
                && !a.devices.contains(&resource)
            {
                a.devices.push(resource.clone());
            }
            if !self
                .devices
                .iter()
                .any(|d| d.to.is_none() && d.resource == resource && d.app == app)
            {
                let tone = match resource.as_str() {
                    _ if calm(&resource, &app) => Normal,
                    "Input" => Bad,
                    _ => Good,
                };
                if !first {
                    said.push((
                        app.clone(),
                        format!("is using {}", resource.to_lowercase()),
                        tone,
                    ));
                }
                self.devices.push(Device {
                    resource,
                    app,
                    status,
                    source,
                    from: now - (self.snap.at - since).max(0) as f64,
                    to: None,
                });
            }
        }
        for (app, text, tone) in said {
            self.say(&app, text, tone);
        }
        let many = self.devices.len().saturating_sub(400);
        self.devices.drain(..many);
    }
}

pub(super) fn physical(card: &str) -> bool {
    if cfg!(target_os = "macos") {
        return card.starts_with("en");
    }
    Path::new(&format!("/sys/class/net/{card}/device")).exists()
}
/// The names of plugged in USB devices.
fn usb() -> Vec<String> {
    let list = std::fs::read_dir("/sys/bus/usb/devices")
        .into_iter()
        .flatten()
        .flatten();
    list.filter_map(|d| std::fs::read_to_string(d.path().join("product")).ok())
        .map(|n| n.trim().to_string())
        .filter(|n| !n.contains("Host Controller"))
        .collect()
}
pub(super) enum Beat {
    Load([f64; 3]),
    Usb(Vec<String>),
}
/// Samples are seconds apart, too coarse for a graph that moves. Two small kernel files fill the
/// gaps. Where they do not exist nothing is sent, and the samples are used instead.
pub(super) fn beats() -> mpsc::Receiver<Beat> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut read = meter();
        for i in 0u64.. {
            let news = [
                read().map(Beat::Load),
                (i % 40 == 0).then(usb).map(Beat::Usb),
            ];
            for beat in news.into_iter().flatten() {
                if tx.send(beat).is_err() {
                    return;
                }
            }
            thread::sleep(Duration::from_millis(250));
        }
    });
    rx
}
/// Busy CPU share, and bytes per second in and out.
fn meter() -> impl FnMut() -> Option<[f64; 3]> {
    let read = || {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let t: Vec<f64> = stat
            .lines()
            .next()?
            .split_whitespace()
            .skip(1)
            .take(8)
            .filter_map(|v| v.parse().ok())
            .collect();
        let (mut rx, mut tx) = (0., 0.);
        for line in std::fs::read_to_string("/proc/net/dev")
            .ok()?
            .lines()
            .skip(2)
        {
            let (name, rest) = line.split_once(':')?;
            if physical(name.trim()) {
                let v: Vec<f64> = rest
                    .split_whitespace()
                    .filter_map(|v| v.parse().ok())
                    .collect();
                rx += v.first()?;
                tx += v.get(8)?;
            }
        }
        Some((
            Instant::now(),
            t.iter().sum::<f64>(),
            t.get(3)? + t.get(4)?,
            rx,
            tx,
        ))
    };
    let mut old = read();
    move || {
        let new = read()?;
        let was = old.replace(new)?;
        let secs = (new.0 - was.0).as_secs_f64().max(0.01);
        let cpu = 100. * (1. - (new.2 - was.2) / (new.1 - was.1).max(1.));
        Some([
            cpu.clamp(0., 100.),
            (new.3 - was.3).max(0.) / secs,
            (new.4 - was.4).max(0.) / secs,
        ])
    }
}
