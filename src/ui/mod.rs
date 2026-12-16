//! Shared time cursor, navigation and inspector. Collectors run off the terminal thread.
mod data;
mod render;
#[cfg(test)]
mod tests;
use self::{data::*, render::chart};
use crate::{
    actions, config,
    model::*,
    runtime::{self, Update},
    store::Store,
    terminal::{Canvas, Key, Style, Style::*, Terminal},
};
use std::{collections::VecDeque, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Live,
    Frozen,
    Past,
}
struct Dialog {
    title: String,
    lines: Vec<String>,
    scroll: usize,
}
enum Prompt {
    Filter,
    Time,
    Action(Process),
    Confirm(Process, String),
    Number(String),
    Clear(String),
}
impl Prompt {
    fn label(&self) -> String {
        match self {
            Self::Filter => "Filter this table · Enter apply / Esc cancel".into(),
            Self::Time => "Jump back: 5m, 2h, 1d, or Unix seconds · Enter go / Esc cancel".into(),
            Self::Action(p) => format!(
                "PID {} · pause / resume / terminate / kill / nice+ / nice- / affinity:0,1",
                p.pid
            ),
            Self::Confirm(p, action) => format!(
                "Confirm {action} on {} · type PID {} or Esc to cancel",
                p.name, p.pid
            ),
            Self::Number(name) => format!("Set {name} · Enter save / Esc cancel"),
            Self::Clear(kind) => {
                format!("Erase saved {kind} and exit? Type DELETE {kind} · Esc cancel")
            }
        }
    }
}
struct App {
    update: Update,
    pending: Option<Update>,
    mode: Mode,
    frames: VecDeque<Snapshot>,
    archive: Vec<Snapshot>,
    page: usize,
    tab: usize,
    index: usize,
    sort: usize,
    dialog: Option<Dialog>,
    prompt: Option<Prompt>,
    input: String,
    query: String,
    message: String,
    error: String,
    dismissed: Vec<Event>,
    actions: Vec<Event>,
    exit_after_clear: bool,
}
impl App {
    fn new(update: Update) -> Self {
        let frames = VecDeque::from([update.snapshot.clone()]);
        Self {
            update,
            pending: None,
            mode: Mode::Live,
            frames,
            archive: Vec::new(),
            page: 0,
            tab: 0,
            index: 0,
            sort: 0,
            dialog: None,
            prompt: None,
            input: String::new(),
            query: String::new(),
            message: String::new(),
            error: String::new(),
            dismissed: vec![],
            actions: vec![],
            exit_after_clear: false,
        }
    }
    fn accept(&mut self, mut latest: Update) {
        self.error.clear();
        if !self.actions.is_empty() {
            latest.events.extend(self.actions.iter().cloned());
            latest.events.sort_by_key(|e| std::cmp::Reverse(e.at));
        }
        if self
            .frames
            .back()
            .is_none_or(|s| s.at != latest.snapshot.at)
        {
            self.frames.push_back(latest.snapshot.clone());
            if self.frames.len() > 90 {
                self.frames.pop_front();
            }
        }
        if self.mode == Mode::Live {
            self.update = latest;
        } else {
            self.pending = Some(latest);
        }
    }
    fn change(&mut self, page: usize, tab: usize) {
        self.page = page;
        self.tab = tab;
        self.index = 0;
        self.query.clear();
        self.dialog = None;
    }
    fn pop(&mut self, title: impl Into<String>, lines: Vec<String>) {
        self.dialog = Some(Dialog {
            title: title.into(),
            lines,
            scroll: 0,
        });
    }
    fn ask(&mut self, p: Prompt) {
        self.input.clear();
        self.prompt = Some(p);
    }
    fn current(&self) -> Option<Row> {
        let mut rows = self.table().rows;
        if rows.is_empty() {
            return None;
        }
        let i = self.index.min(rows.len() - 1);
        Some(rows.swap_remove(i))
    }
    fn jump(&mut self, at: i64) -> Result<(), String> {
        let from_memory = self.frames.iter().rev().find(|s| s.at <= at).cloned();
        let mut archive = Vec::new();
        let (snapshot, events) = if let Some(s) = from_memory {
            let recent = self.pending.as_ref().unwrap_or(&self.update);
            let e = recent
                .events
                .iter()
                .filter(|e| e.at <= s.at)
                .cloned()
                .collect();
            (s, e)
        } else {
            if !config::db_path().exists() {
                return Err(
                    "Outside session history · run overtop daemon for persistent history".into(),
                );
            }
            let db = Store::open(&config::db_path(), false)?;
            archive = db.series(0, at, 32)?;
            let s = archive
                .last()
                .cloned()
                .ok_or("No snapshot at or before that time")?;
            let mut e = db.events(0, s.at, "", "", 1200)?;
            e.retain(|e| e.kind != "privacy");
            e.extend(db.events(0, s.at, "privacy", "", 400)?);
            e.sort_by_key(|v| std::cmp::Reverse(v.at));
            (s, e)
        };
        self.archive = archive;
        self.mode = Mode::Past;
        if at > snapshot.at + 10 {
            self.message = format!(
                "Nearest earlier sample · {} before requested time",
                age(at - snapshot.at)
            );
        }
        let next = Update {
            snapshot,
            events,
            persistent: self.update.persistent,
            cfg: self.update.cfg.clone(),
        };
        let old = std::mem::replace(&mut self.update, next);
        if self.pending.is_none() {
            self.pending = Some(old);
        }
        self.index = 0;
        self.dialog = None;
        Ok(())
    }
    fn step(&mut self, forward: bool) -> Result<(), String> {
        let at = self.update.snapshot.at;
        if forward {
            if let Some(s) = self.frames.iter().find(|s| s.at > at)
                && self.frames.front().is_some_and(|f| f.at <= at)
            {
                return self.jump(s.at);
            }
            if config::db_path().exists() {
                let db = Store::open(&config::db_path(), false)?;
                if let Some(s) = db.after(at)? {
                    return self.jump(s.at);
                }
            }
            if let Some(s) = self.frames.iter().find(|s| s.at > at) {
                return self.jump(s.at);
            }
            return Err("At most recent sample · L returns to live".into());
        }
        self.jump(at - 1)
    }
    fn back_live(&mut self) {
        if let Some(latest) = self.pending.take() {
            self.update = latest;
        }
        self.mode = Mode::Live;
        self.archive.clear();
        self.index = 0;
    }
    fn check_live(&self) -> Result<(), String> {
        if self.mode != Mode::Live
            || !self.error.is_empty()
            || now().abs_diff(self.update.snapshot.at) > self.update.cfg.interval * 3 + 5
        {
            return Err("Controls require a fresh live view · press L".into());
        }
        Ok(())
    }
    fn setting(&mut self, name: &str, value: Option<u64>) -> Result<(), String> {
        self.check_live()?;
        let mut cfg = config::load()?;
        let flag = match name {
            "Privacy" => Some(&mut cfg.privacy),
            "Network" => Some(&mut cfg.network),
            "Detailed packet counters" => Some(&mut cfg.detailed),
            "System logs" => Some(&mut cfg.system_logs),
            "Detection engine" => Some(&mut cfg.detections),
            "Desktop notifications" => Some(&mut cfg.notifications),
            "Color" => Some(&mut cfg.color),
            _ => None,
        };
        if let Some(flag) = flag {
            *flag = !*flag;
        } else {
            let dest = match name {
                "Sample interval" => &mut cfg.interval,
                "Storage budget" => &mut cfg.budget_gib,
                "Retention" => &mut cfg.retention_days,
                "High CPU" => &mut cfg.cpu_threshold,
                "High upload" => &mut cfg.upload_mib,
                _ => return Err(format!("Edit {}", config::config_path().display())),
            };
            if let Some(n) = value {
                *dest = n;
            } else {
                self.ask(Prompt::Number(name.into()));
                return Ok(());
            }
        }
        config::save(&cfg)?;
        self.update.cfg = cfg;
        self.message = format!("Saved {name} · applies on next sample");
        Ok(())
    }
    fn submit(&mut self) -> Result<(), String> {
        let Some(prompt) = self.prompt.take() else {
            return Ok(());
        };
        let text = std::mem::take(&mut self.input);
        match prompt {
            Prompt::Filter => {
                self.query = text;
                self.index = 0;
            }
            Prompt::Time => {
                self.jump(parse_time(&text, now())?)?;
            }
            Prompt::Number(name) => {
                self.setting(&name, Some(text.parse().map_err(|_| "Expected a number")?))?
            }
            Prompt::Action(p) => {
                if !matches!(
                    text.as_str(),
                    "pause" | "resume" | "terminate" | "kill" | "nice+" | "nice-"
                ) && !text.starts_with("affinity:")
                {
                    return Err("Unknown process action".into());
                }
                self.ask(Prompt::Confirm(p, text));
            }
            Prompt::Confirm(p, name) => {
                self.check_live()?;
                if p.pid.to_string() != text {
                    return Err("PID did not match · cancelled".into());
                }
                self.message = actions::apply(&p, &name)?;
                let event = Event {
                    pid: Some(p.pid),
                    start: p.start,
                    app: p.name.clone(),
                    detail: self.message.clone(),
                    ..Event::new(
                        now(),
                        "action",
                        &name,
                        format!("{} · {name} · PID {}", p.name, p.pid),
                    )
                };
                if self.update.persistent {
                    if let Err(e) = Store::audit(&config::db_path(), &event) {
                        self.message.push_str(&format!(" · not logged: {e}"));
                    }
                } else {
                    self.actions.insert(0, event.clone());
                    self.actions.truncate(100);
                }
                self.update.events.insert(0, event);
            }
            Prompt::Clear(kind) => {
                self.check_live()?;
                if text != format!("DELETE {kind}") {
                    return Err("Cancelled · confirmation did not match".into());
                }
                runtime::clear_history(&kind)?;
                self.exit_after_clear = true;
            }
        }
        Ok(())
    }
    fn inspect(&mut self) -> Result<(), String> {
        let Some(row) = self.current() else {
            return Ok(());
        };
        if self.page == 8 && self.tab == 0 {
            return self.setting(&row.cells[0], None);
        }
        if self.page == 8 && self.tab == 1 && row.cells[0] == "Clear saved history" {
            self.check_live()?;
            if self.update.persistent {
                return Err("Stop the monitoring service before clearing history".into());
            }
            self.ask(Prompt::Clear(row.cells[1].clone()));
            return Ok(());
        }
        if let Some(p) = row.pid.and_then(|pid| self.update.snapshot.process(pid)) {
            let s = &self.update.snapshot;
            let mut lines = vec![
                p.exe.clone(),
                format!(
                    "UID {} · parent {} · state {} · {} threads · nice {}",
                    p.user, p.ppid, p.state, p.threads, p.nice
                ),
                format!(
                    "Started {}  ·  {}",
                    timestamp(p.start),
                    if p.start > 0 {
                        age(s.at - p.start)
                    } else {
                        dash()
                    }
                ),
                "RESOURCE HISTORY  /  RECENT SAMPLES".into(),
            ];
            let lookup = |snap: &Snapshot| {
                snap.process(p.pid)
                    .filter(|old| old.start == p.start)
                    .cloned()
            };
            let hist = |f: fn(&Process) -> Option<f64>| {
                chart(self, 26, |sample| lookup(sample).as_ref().and_then(f), None)
            };
            lines.extend([
                format!("CPU  {:>9}   {}", pct(p.cpu), hist(|p| p.cpu)),
                format!("GPU  {:>9}   {}", pct(p.gpu), hist(|p| p.gpu)),
                format!(
                    "RAM  {:>9}   {}",
                    bytes(p.ram),
                    hist(|p| Some(p.ram as f64))
                ),
                format!("VRAM {} · virtual {}", size(p.vram), bytes(p.virtual_mem)),
                format!(
                    "Disk  ↓ {}  ↑ {}    Network  ↓ {}  ↑ {}",
                    rate(p.read_bps),
                    rate(p.write_bps),
                    rate(p.rx_bps),
                    rate(p.tx_bps)
                ),
                "ACCESS  /  CONNECTIONS".into(),
            ]);
            for a in s.access.iter().filter(|a| a.pid == Some(p.pid)) {
                lines.push(format!(
                    "{} · {} · {} · {} · {}",
                    a.resource,
                    a.status,
                    a.device,
                    a.source,
                    age(s.at - a.since)
                ));
            }
            for con in s
                .connections
                .iter()
                .filter(|c| c.pid == Some(p.pid))
                .take(30)
            {
                lines.push(format!(
                    "{} {} → {}  {}",
                    con.protocol, con.local, con.remote, con.state
                ));
            }
            lines.push("RECENT EVENTS".into());
            for event in self
                .update
                .events
                .iter()
                .filter(|e| e.pid == Some(p.pid) && e.start == p.start)
                .take(15)
            {
                lines.push(format!("{} · {}", timestamp(event.at), event.title));
            }
            if self.check_live().is_ok() {
                lines.push("LIVE METADATA  /  OPEN FILES".into());
                match actions::details(p) {
                    Ok(metrics) => {
                        lines.extend(metrics.iter().map(|m| format!("{}   {}", m.name, m.value)))
                    }
                    Err(e) => lines.push(e),
                }
            }
            self.pop(format!("{}  /  PID {}", p.name, p.pid), lines);
        } else {
            let mut lines = row.details;
            if lines.is_empty() {
                lines = row.cells.clone();
            }
            self.pop(row.cells[0].clone(), lines);
        }
        Ok(())
    }
    fn handle(&mut self, key: Key) -> Result<bool, String> {
        use Key::*;
        if key == Ctrl('c') {
            return Ok(true);
        }
        self.message.clear();
        if self.prompt.is_some() {
            match key {
                Esc => self.prompt = None,
                Enter => {
                    self.submit()?;
                    if self.exit_after_clear {
                        return Ok(true);
                    }
                }
                Backspace => {
                    self.input.pop();
                }
                Char(ch) if !ch.is_control() && self.input.len() < 256 => self.input.push(ch),
                _ => {}
            }
            return Ok(false);
        }
        if let Some(d) = &mut self.dialog {
            match key {
                Esc | Enter => self.dialog = None,
                Char('q') => return Ok(true),
                Down | Char('j') | ScrollDown => d.scroll = (d.scroll + 1).min(d.lines.len()),
                Up | Char('k') | ScrollUp => d.scroll = d.scroll.saturating_sub(1),
                PageDown => d.scroll = (d.scroll + 10).min(d.lines.len()),
                PageUp => d.scroll = d.scroll.saturating_sub(10),
                _ => {}
            }
            return Ok(false);
        }
        match key {
            Char('q') => return Ok(true),
            Char(ch @ '1'..='9') => self.change((ch as u8 - b'1') as usize, 0),
            Char('c') => self.change(8, 2),
            Char('L') => self.back_live(),
            Char(' ') => {
                if self.mode == Mode::Live {
                    self.mode = Mode::Frozen;
                } else {
                    self.back_live();
                }
            }
            Char('/') => {
                self.ask(Prompt::Filter);
                self.input = self.query.clone();
            }
            Char('t') => {
                self.ask(Prompt::Time);
                if let Some(at) = self.current().and_then(|r| r.at) {
                    self.input = at.to_string();
                }
            }
            Char('s') if self.page <= 1 => {
                self.sort = (self.sort + 1) % SORTS.len();
                self.index = 0;
            }
            Char('!') => {
                self.check_live()?;
                let p = self
                    .current()
                    .and_then(|r| r.pid)
                    .and_then(|pid| self.update.snapshot.process(pid))
                    .ok_or("Select a single process for actions")?
                    .clone();
                self.ask(Prompt::Action(p));
            }
            Char('d') if self.page == 7 => {
                if let Some(row) = self.current()
                    && let Some(e) = self.update.events.iter().find(|e| {
                        e.kind == "detection" && Some(e.at) == row.at && e.title == row.cells[3]
                    })
                {
                    self.dismissed.push(e.clone());
                    self.message = "Dismissed for this view · history retained".into();
                }
            }
            Esc => {
                self.query.clear();
                self.index = 0;
            }
            Enter => self.inspect()?,
            Left | Right if self.mode != Mode::Live => self.step(key == Right)?,
            Left | Right | BackTab | Tab | Char('h' | 'l') => {
                if self.page == 0 {
                    self.change(1, 0);
                } else {
                    let n = tabs(self.page).len();
                    let fwd = matches!(key, Tab | Right | Char('l'));
                    self.change(self.page, (self.tab + if fwd { 1 } else { n - 1 }) % n);
                }
            }
            Up | Char('k') | ScrollUp => self.index = self.index.saturating_sub(1),
            Down | Char('j') | ScrollDown | PageDown | End => {
                let end = self.table().rows.len().saturating_sub(1);
                self.index = if key == End {
                    end
                } else {
                    (self.index + if key == PageDown { 10 } else { 1 }).min(end)
                };
            }
            PageUp => self.index = self.index.saturating_sub(10),
            Home => self.index = 0,
            Char('?') => self.pop(
                "OVERTOP  /  KEYBOARD",
                vec![
                    "1–9   Open page · Tab / ← →   Sections · j k   Move".into(),
                    "Enter  Inspect / change setting     Esc  Close / clear filter".into(),
                    "/      Filter current window      s  Cycle process sort".into(),
                    "!      Process action · must retype PID to confirm".into(),
                    "d      Dismiss finding for this session only".into(),
                    "t      Jump to time or selected event · e.g. 5m, 1h, Unix seconds".into(),
                    "Space  Freeze · ← →  Step samples · L  Live · q  Exit".into(),
                    "c      Coverage: what is actually visible on this machine".into(),
                    "READING THE DASHBOARD".into(),
                    "Session only = no background writer. Use overtop daemon for persistence."
                        .into(),
                    "Times UTC. — means unknown. B, K, M and G use powers of 1024.".into(),
                    "Graphs show recent samples; transfer scales follow recent peaks.".into(),
                    "Open = device handle, not proof of recording. Partial = some paths invisible."
                        .into(),
                    "Traffic overlapping capture does not establish what was transmitted.".into(),
                    "History shows a bounded recent window. Use the CLI for older records.".into(),
                ],
            ),
            _ => {}
        }
        Ok(false)
    }
}
fn parse_time(text: &str, now: i64) -> Result<i64, String> {
    let error = "Expected a past Unix timestamp or a duration like 15m";
    for (suffix, scale) in [('s', 1), ('m', 60), ('h', 3600), ('d', 86400)] {
        if let Some(n) = text.strip_suffix(suffix) {
            return n
                .parse::<i64>()
                .ok()
                .filter(|&x| x > 0)
                .and_then(|n| n.checked_mul(scale))
                .filter(|&n| n < now)
                .map(|n| now - n)
                .ok_or_else(|| error.into());
        }
    }
    text.parse::<i64>()
        .ok()
        .filter(|&t| t > 0 && t <= now)
        .ok_or_else(|| error.into())
}

pub fn run() -> Result<(), String> {
    let mut terminal = Terminal::enter()
        .map_err(|e| format!("Interactive terminal required ({e}); try overtop --help"))?;
    let updates = runtime::subscribe();
    let mut app = None::<App>;
    let mut dirty = true;
    let mut previous = (0, 0);
    let colors = std::env::var_os("NO_COLOR").is_none();
    loop {
        match updates.try_recv() {
            Ok(result) => {
                match (&mut app, result) {
                    (Some(state), Ok(update)) => state.accept(update),
                    (None, Ok(update)) => app = Some(App::new(update)),
                    (Some(state), Err(e)) => state.error = e,
                    (None, Err(e)) => return Err(e),
                }
                dirty = true;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return Err("Monitoring thread stopped".into());
            }
            Err(_) => {}
        }
        let (w, h) = terminal.size();
        if dirty || previous != (w, h) {
            let (canvas, color) = if let Some(state) = &app {
                (state.render(w, h), state.update.cfg.color)
            } else {
                let mut c = Canvas::new(w, h);
                c.put(1, 0, "◈ OVERTOP   ·   Sampling local sources…", Accent);
                (c, true)
            };
            terminal
                .draw(&canvas, color && colors)
                .map_err(|e| e.to_string())?;
            previous = (w, h);
            dirty = false;
        }
        if let Some(key) = terminal
            .poll(Duration::from_millis(100))
            .map_err(|e| e.to_string())?
        {
            if let Some(state) = &mut app {
                match state.handle(key) {
                    Ok(true) => break,
                    Err(e) => state.message = e,
                    _ => {}
                }
                dirty = true;
            } else if matches!(key, Key::Ctrl('c') | Key::Char('q')) {
                break;
            }
        }
    }
    Ok(())
}
