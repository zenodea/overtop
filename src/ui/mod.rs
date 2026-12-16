//! Shared time cursor, navigation and inspector. Collectors run off the terminal thread.
mod columns;
mod dashboard;
mod data;
mod inspector;
mod motion;
mod render;
mod table;
#[cfg(test)]
mod tests;
mod timeline;
use self::{data::*, inspector::Dialog};
use crate::{
    actions, config,
    model::*,
    runtime::{self, Update},
    store::Store,
    terminal::{Canvas, Key, Style, Style::*, Terminal},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Live,
    Frozen,
    Past,
}
enum Prompt {
    Column,
    Filter(Option<(usize, &'static str)>),
    Time,
    Action(Process),
    Confirm(Process, String),
    Number(String),
    Clear(String),
}
impl Prompt {
    fn label(&self) -> String {
        match self {
            Self::Column => {
                "Filter by column · click a header or press its highlighted letter".into()
            }
            Self::Filter(None) => "Filter all columns · Enter apply / Esc cancel".into(),
            Self::Filter(Some((_, label))) => format!("Filter {label} · Enter apply / Esc cancel"),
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
    reverse: bool,
    table_header: Option<(usize, usize)>,
    filter_column: Option<usize>,
    dialog: Option<Dialog>,
    timeline: Option<timeline::Timeline>,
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
            sort: 2,
            reverse: false,
            table_header: None,
            filter_column: None,
            dialog: None,
            timeline: None,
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
            self.refresh_socket();
        } else {
            self.pending = Some(latest);
        }
    }
    fn change(&mut self, page: usize, tab: usize) {
        if self.tab != tab {
            self.sort = 2;
            self.reverse = false;
        }
        self.table_header = None;
        self.page = page;
        self.tab = tab;
        self.index = 0;
        self.filter_column = None;
        self.query.clear();
        self.dialog = None;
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
    // Always end at the displayed observation, even after the live ring rolls past it.
    // Saved series already contain their history; do not append overlapping live samples.
    fn history(&self) -> impl Iterator<Item = &Snapshot> {
        let current = &self.update.snapshot;
        let session = self
            .frames
            .iter()
            .rev()
            .take_while(|_| self.archive.is_empty());
        let prior = self
            .archive
            .iter()
            .rev()
            .chain(session)
            .filter(move |s| s.at < current.at);
        std::iter::once(current).chain(prior)
    }
    fn jump_exact(&mut self, at: i64, db: Option<&Store>) -> Result<(), String> {
        let expired = "Sample expired · reopen timeline";
        let from_memory = self.frames.iter().rev().find(|s| s.at == at).cloned();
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
            let db = db.ok_or(expired)?;
            archive = db.series(0, at, motion::WINDOW)?;
            let s = archive
                .last()
                .filter(|s| s.at == at)
                .cloned()
                .ok_or(expired)?;
            let mut e = db.events(0, s.at, "", "", 1200)?;
            e.retain(|e| e.kind != "privacy");
            e.extend(db.events(0, s.at, "privacy", "", 400)?);
            e.sort_by_key(|v| std::cmp::Reverse(v.at));
            (s, e)
        };
        self.archive = archive;
        self.mode = Mode::Past;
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
            Prompt::Column => (),
            Prompt::Filter(scope) => {
                self.filter_column = scope.map(|(col, _)| col).filter(|_| !text.is_empty());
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
        let table = self.table();
        let Some(row) = table
            .rows
            .get(self.index.min(table.rows.len().saturating_sub(1)))
        else {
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
        self.dialog = Some(self.describe(row, &table.headings));
        Ok(())
    }
    fn column_key(&self, key: Key) -> Option<usize> {
        if self.page > 1 || self.tab == 2 {
            return None;
        }
        match key {
            Key::Char(k) => columns::shortcut(self.tab, k),
            Key::Click(x, y) => {
                let (w, row) = self.table_header?;
                if y != row {
                    return None;
                }
                table::column_at(&self.table(), w, x)
            }
            _ => None,
        }
    }
    fn handle(&mut self, key: Key) -> Result<bool, String> {
        use Key::*;
        if key == Ctrl('c') {
            return Ok(true);
        }
        self.message.clear();
        if self.timeline.is_some() {
            if key == Char('q') {
                return Ok(true);
            }
            self.timeline_key(key)?;
            return Ok(false);
        }
        if matches!(self.prompt, Some(Prompt::Column)) {
            if key == Esc {
                self.prompt = None;
            } else if let Some(col) = self.column_key(key) {
                let label = self.table().headings[col];
                self.ask(Prompt::Filter(Some((col, label))));
                if self.filter_column == Some(col) {
                    self.input = self.query.clone();
                }
            }
            return Ok(false);
        }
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
                Down | Char('j') | ScrollDown => d.scroll = (d.scroll + 1).min(d.max_scroll),
                Up | Char('k') | ScrollUp => d.scroll = d.scroll.saturating_sub(1),
                Home => d.scroll = 0,
                End => d.scroll = d.max_scroll,
                PageDown => d.scroll = (d.scroll + 10).min(d.max_scroll),
                PageUp => d.scroll = d.scroll.saturating_sub(10),
                _ => {}
            }
            return Ok(false);
        }
        if let Some(col) = self.column_key(key) {
            self.reverse = self.sort == col && !self.reverse;
            self.sort = col;
            self.index = 0;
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
                self.ask(Prompt::Filter(None));
                self.input = self.query.clone();
            }
            Char('f') if self.page <= 1 && self.tab != 2 => self.ask(Prompt::Column),
            Char('t') => self.open_timeline()?,
            Char('T') => {
                self.ask(Prompt::Time);
                if let Some(at) = self.current().and_then(|r| r.at) {
                    self.input = at.to_string();
                }
            }
            Char('s') if self.page <= 1 && self.tab != 2 => {
                self.sort = (self.sort + 1) % columns::keys(self.tab).len();
                self.reverse = false;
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
                self.filter_column = None;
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
            Char('?') => self.dialog = Some(Dialog::help()),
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
    let mut scene = Canvas::new(0, 0);
    let mut transition: Option<Instant> = None;
    let colors = std::env::var_os("NO_COLOR").is_none();
    loop {
        match updates.try_recv() {
            Ok(result) => {
                match (&mut app, result) {
                    (Some(state), Ok(update)) => {
                        let animate = state.mode == Mode::Live
                            && state.dialog.is_none()
                            && state.prompt.is_none()
                            && state.timeline.is_none()
                            && (state.page == 0
                                || (state.page == 4 && state.tab <= 1 && state.query.is_empty()))
                            && state.update.snapshot.at != update.snapshot.at;
                        state.accept(update);
                        if animate {
                            transition = Some(Instant::now());
                        }
                    }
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
        if previous != (w, h) {
            dirty = true;
            transition = None;
            previous = (w, h);
        }
        let tick = Instant::now();
        // Reuse the last layout during motion: never rebuild or re-sort a table per frame.
        if dirty || transition.is_some() {
            let mut color = colors;
            if let Some(state) = &mut app {
                color &= state.update.cfg.color;
                if dirty {
                    scene = state.render(w, h);
                }
                let duration = if state.dialog.is_some() { 0.42 } else { 0.56 };
                let t = transition.map_or(1., |start| {
                    (tick.duration_since(start).as_secs_f64() / duration).min(1.)
                });
                if t >= 1. {
                    transition = None;
                }
                if let Some(dialog) = &state.dialog {
                    if w >= 52 && h >= 13 {
                        dialog.highlight(&mut scene, t);
                    }
                } else if !dirty || t < 1. {
                    motion::paint(state, &mut scene, w, h, t);
                }
            } else {
                scene = Canvas::new(w, h);
                scene.put(1, 0, "◈ OVERTOP   ·   Sampling local sources…", Accent);
            }
            terminal.draw(&scene, color).map_err(|e| e.to_string())?;
            dirty = false;
        }
        let wait = if transition.is_some() {
            Duration::from_millis(20).saturating_sub(tick.elapsed())
        } else {
            Duration::from_millis(100)
        };
        if let Some(key) = terminal.poll(wait).map_err(|e| e.to_string())? {
            if let Some(state) = &mut app {
                let had_dialog = state.dialog.is_some();
                match state.handle(key) {
                    Ok(true) => break,
                    Err(e) => state.message = e,
                    _ => {}
                }
                // Input takes priority; only a newly opened inspector starts another animation.
                transition = (!had_dialog && state.dialog.is_some()).then(Instant::now);
                dirty = true;
            } else if matches!(key, Key::Ctrl('c') | Key::Char('q')) {
                break;
            }
        }
    }
    Ok(())
}
