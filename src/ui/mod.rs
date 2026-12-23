//! Time, keys and what covers the pages. Collectors run off the terminal thread.
mod columns;
mod data;
mod inspector;
mod motion;
mod pages;
mod panel;
mod render;
mod table;
#[cfg(test)]
mod tests;
mod timeline;
mod view;
mod world;
use self::{data::*, inspector::Dialog, view::View, world::World};
use crate::{
    actions, config,
    model::*,
    runtime::{self, Update},
    store::Store,
    terminal::{
        Canvas, Color, Key, Style, Style::*, Terminal, clip, mix, palette, rich, width, wrap,
    },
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
    Action(Process, usize),
    Confirm(Process, &'static str),
    Cores(Process, Vec<bool>, usize),
    Number(String),
    Clear(String),
}
impl Prompt {
    fn label(&self) -> String {
        match self {
            Self::Column | Self::Filter(None) => String::new(),
            Self::Filter(Some((_, label))) => format!("{label}:"),
            Self::Time => "Go to 5m, 2h, 1d ago or a Unix time:".into(),
            Self::Action(..) | Self::Confirm(..) | Self::Cores(..) => String::new(),
            Self::Number(name) => format!("{name}:"),
            Self::Clear(kind) => format!("Erase saved {kind} and quit? Type DELETE {kind}:"),
        }
    }
}
/// What can be done to a process: the action, its name, and the lit letter in it.
fn choices(p: &Process) -> Vec<(&'static str, &'static str, char)> {
    let mut all = vec![
        match p.state.as_str() {
            "T" => ("resume", "Resume", 'R'),
            _ => ("pause", "Pause", 'P'),
        },
        ("terminate", "Terminate", 'T'),
        ("kill", "Kill", 'K'),
        ("nice+", "Slower", 'S'),
        ("nice-", "Faster", 'F'),
    ];
    if cfg!(target_os = "linux") {
        all.push(("cores", "Cores", 'C'));
    }
    all
}
/// The cores a process may use, from a list such as 0-3,6. All of them when that is unknown.
fn allowed(list: Option<&str>, count: usize) -> Vec<bool> {
    let part = |v: &str| {
        let (a, z) = v.split_once('-').unwrap_or((v, v));
        Some(a.trim().parse().ok()?..=z.trim().parse::<usize>().ok()?)
    };
    let parts: Option<Vec<_>> = list.and_then(|l| l.split(',').map(part).collect());
    (0..count)
        .map(|i| {
            parts
                .as_ref()
                .is_none_or(|all| all.iter().any(|r| r.contains(&i)))
        })
        .collect()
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
    view: View,
    width: usize,
    ready: Option<Table>,
    pending_key: Option<char>, // the first key of gg, gt, zz
    help: bool,
    back: usize, // the page that history or the settings were opened from
    filter_column: Option<usize>,
    dialog: Option<Dialog>,
    timeline: Option<timeline::Timeline>,
    folding: Option<timeline::Timeline>, // closed, but still sliding out of sight
    shutting: Option<Dialog>,
    saved: Option<std::path::PathBuf>, // where the history of earlier sessions lies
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
    fn new(update: Update, tick: f64) -> Self {
        let frames = VecDeque::from([update.snapshot.clone()]);
        let mut view = View::new();
        (view.tick, view.live.now) = (tick, tick);
        view.live.ingest(update.snapshot.clone(), &update.events);
        view.settle_in();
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
            view,
            width: 0,
            ready: None,
            pending_key: None,
            help: false,
            back: 0,
            filter_column: None,
            dialog: None,
            timeline: None,
            folding: None,
            shutting: None,
            saved: None,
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
    /// Begin with the minutes that were recorded just before, as if it had been open then.
    fn remember(&mut self) -> Result<(), String> {
        let Some(path) = self.saved.as_ref().filter(|p| p.is_file()) else {
            return Ok(());
        };
        let current = self.update.snapshot.clone();
        let old = Store::open(path, false)?.series(current.at - 400, current.at - 1, WINDOW)?;
        self.frames.clear();
        for s in old {
            // A longer pause means that nobody was watching.
            if self.frames.back().is_some_and(|b| s.at - b.at > GAP) {
                self.frames.clear();
            }
            self.frames.push_back(s);
        }
        if self.frames.back().is_some_and(|b| current.at - b.at > GAP) {
            self.frames.clear();
        }
        self.frames.push_back(current);
        let story: Vec<_> = self.frames.iter().collect();
        self.view.live = World::replay(&story, &self.update.events, self.view.tick);
        self.view.settle_in();
        Ok(())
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
            self.view
                .live
                .ingest(latest.snapshot.clone(), &latest.events);
            if self.frames.len() > 90 {
                self.frames.pop_front();
            }
        }
        if let Some(timeline) = &mut self.timeline {
            timeline.hear(&latest.events);
        }
        if self.mode == Mode::Live {
            self.replace(latest);
            self.refresh_dialog();
        } else {
            self.pending = Some(latest);
        }
    }
    /// New data re-sorts a table. The cursor stays with its row, at the same height on screen.
    /// At the very top it stays there instead, to keep showing what comes first.
    fn replace(&mut self, latest: Update) {
        let old = self.ready.take();
        let mark = (!self.live() && self.index > 0).then(|| {
            let table = old.unwrap_or_else(|| self.table());
            table.rows.get(self.index).map(|r| self.identity(r))
        });
        self.update = latest;
        if let Some(mark) = mark.flatten() {
            let table = self.table();
            if let Some(i) = table.rows.iter().position(|r| self.identity(r) == mark) {
                let top = &self.view.top[self.page];
                top.set((top.get() + i).saturating_sub(self.index));
                self.index = i;
            }
            self.ready = Some(table);
        }
    }
    /// What a row is about, whatever its place or its readings.
    fn identity(&self, r: &Row) -> String {
        let s = &self.update.snapshot;
        match &r.subject {
            Subject::Event(i) => {
                let e = &self.update.events[*i];
                format!("{} {} {} {}", e.at, e.kind, e.title, e.detail)
            }
            Subject::Connection(i) => {
                let c = &s.connections[*i];
                format!("{} {} {} {:?}", c.protocol, c.local, c.remote, c.pid)
            }
            Subject::Cells => match r.pid {
                Some(pid) => format!("{pid} {:?}", s.process(pid).map(|p| p.start)),
                None => r.cells[0].clone(),
            },
        }
    }
    fn change(&mut self, page: usize, tab: usize) {
        if (self.page, self.tab) != (page, tab) {
            self.sort = columns::first(tabs(page)[tab]);
            self.reverse = false;
            self.index = 0;
            self.filter_column = None;
            self.set_query(String::new());
        }
        if page >= HISTORY && self.page < HISTORY {
            self.back = self.page;
        }
        (self.page, self.tab) = (page, tab);
        (self.view.page, self.view.tab) = (page, tab);
        self.view.top[page].set(0);
        self.view.calm_down();
        self.dialog = None;
    }
    /// A page that moves on its own, with boxes or lists of apps and connections.
    fn live(&self) -> bool {
        match self.page {
            PROCESSES => false,
            NETWORK => self.tab == 0,
            page => page < HISTORY,
        }
    }
    /// To the next tab, or the one before.
    fn turn(&mut self, forward: bool) {
        let page = match (self.page, forward) {
            (GRAPHS.., true) => 0,
            (0 | HISTORY.., false) => GRAPHS,
            (page, true) => page + 1,
            (page, false) => page - 1,
        };
        self.change(page, 0);
    }
    /// The cursor jumps between the two tables of Overview. Both keep their place.
    fn focus(&mut self, tab: usize) {
        self.leave();
        (self.tab, self.view.tab) = (tab, tab);
        self.dialog = None;
    }
    fn set_query(&mut self, text: String) {
        self.index = 0;
        self.ready = None;
        self.view.query = text.clone();
        self.query = text;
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
        let expired = "This sample is gone";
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
            // Neighbouring moments share most of their history, so only read what is new.
            let mut known = std::mem::take(&mut self.archive);
            let mut before = at;
            while archive.len() < WINDOW
                && let Some(t) = db.sample_time(0, before, true)?
            {
                let old = known.iter().position(|s| s.at == t);
                match old {
                    Some(i) => archive.push(known.swap_remove(i)),
                    None => archive.extend(db.series(t, t, 1)?),
                }
                before = t - 1;
            }
            archive.reverse();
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
        if self.pending.is_none() {
            self.pending = Some(self.update.clone());
        }
        self.replace(next);
        let mut story: Vec<_> = self.history().collect();
        story.reverse();
        self.view.shown = Some(World::replay(&story, &self.update.events, 0.));
        if let Some(shown) = &mut self.view.shown {
            shown.still = true;
        }
        self.view.settle_in();
        self.reopen();
        if let Some(timeline) = &mut self.timeline {
            timeline.rest_at(at);
        }
        Ok(())
    }
    fn back_live(&mut self) {
        if let Some(latest) = self.pending.take() {
            self.replace(latest);
        }
        self.mode = Mode::Live;
        if let Some(timeline) = &mut self.timeline {
            timeline.rest_at(self.update.snapshot.at);
        }
        self.archive.clear();
        self.view.shown = None;
        self.view.settle_in();
        self.reopen();
    }
    /// An open panel tells about its subject at the new moment.
    fn reopen(&mut self) {
        if self.dialog.take().is_some() && self.page != SETTINGS {
            let _ = self.inspect(); // it may not have existed then
        }
    }
    fn check_live(&self) -> Result<(), String> {
        if self.mode != Mode::Live
            || !self.error.is_empty()
            || now().abs_diff(self.update.snapshot.at) > self.update.cfg.interval * 3 + 5
        {
            return Err("Only possible on a live view · space".into());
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
                self.set_query(text);
            }
            Prompt::Time => {
                self.jump(parse_time(&text, now())?)?;
            }
            Prompt::Number(name) => {
                self.setting(&name, Some(text.parse().map_err(|_| "Expected a number")?))?
            }
            Prompt::Action(..) | Prompt::Confirm(..) | Prompt::Cores(..) => (), // these take keys, not text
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
    /// Keys while something is being done to a process.
    fn choose(&mut self, key: Key) -> Result<(), String> {
        use Key::*;
        let around = |at: usize, n: usize| match key {
            Left | Char('h') => (at + n - 1) % n,
            Right | Char('l') | Tab => (at + 1) % n,
            _ => at,
        };
        match self.prompt.take() {
            _ if key == Esc => (),
            Some(Prompt::Action(p, at)) => {
                let all = choices(&p);
                let hit = match key {
                    Enter => Some(at),
                    Char(c) => all.iter().position(|a| a.2 == c),
                    _ => None,
                };
                match hit.map(|i| all[i].0) {
                    None => self.prompt = Some(Prompt::Action(p, around(at, all.len()))),
                    Some(act @ ("terminate" | "kill")) => {
                        self.prompt = Some(Prompt::Confirm(p, act));
                    }
                    Some("cores") => {
                        let facts = actions::details(&p)?;
                        let list = facts.iter().find(|m| m.name == "CPU affinity");
                        let count = self.update.snapshot.hardware.cores.len().max(1);
                        let on = allowed(list.map(|m| m.value.as_str()), count);
                        self.prompt = Some(Prompt::Cores(p, on, 0));
                    }
                    Some(act) => self.perform(&p, act)?,
                }
            }
            Some(Prompt::Confirm(p, act)) => match key {
                Char('y') => self.perform(&p, act)?,
                Char('n') => (),
                _ => self.prompt = Some(Prompt::Confirm(p, act)),
            },
            Some(Prompt::Cores(p, mut on, at)) => {
                let list: Vec<_> = (0..on.len()).filter(|i| on[*i]).collect();
                match key {
                    Enter if !list.is_empty() => {
                        let list: Vec<_> = list.iter().map(usize::to_string).collect();
                        return self.perform(&p, &format!("affinity:{}", list.join(",")));
                    }
                    Enter => self.message = "It needs at least one core".into(),
                    Char(' ') => on[at] = !on[at],
                    Char('a') => on.fill(true),
                    _ => (),
                }
                let at = around(at, on.len());
                self.prompt = Some(Prompt::Cores(p, on, at));
            }
            other => self.prompt = other,
        }
        Ok(())
    }
    fn perform(&mut self, p: &Process, name: &str) -> Result<(), String> {
        self.check_live()?;
        self.message = actions::apply(p, name)?;
        let event = Event {
            pid: Some(p.pid),
            start: p.start,
            app: p.name.clone(),
            detail: self.message.clone(),
            ..Event::new(
                now(),
                "action",
                name,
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
        Ok(())
    }
    /// Everything known about the thing under the cursor of a live page.
    fn inspect_live(&mut self) -> Result<(), String> {
        let pick = self.view.pick[self.view.slot()].as_str();
        let dialog = match self.view.slot() {
            OVERVIEW => {
                let p = self.view.members(pick).next();
                p.map(|p| self.process_dialog(p))
            }
            NETWORK => self.view.socket(pick).map(|c| self.connection_dialog(c)),
            PRIVACY => Some(self.access_dialog(pick)),
            _ => None,
        };
        self.dialog = Some(dialog.ok_or("Nothing more to show here")?);
        Ok(())
    }
    /// The one process an action would hit. Never a group.
    fn target(&self) -> Option<Process> {
        if self.live() {
            if self.view.slot() != OVERVIEW {
                return None;
            }
            let mut mine = self.view.members(&self.view.pick[OVERVIEW]);
            return mine.next().filter(|_| mine.next().is_none()).cloned();
        }
        let pid = self.current()?.pid?;
        self.update.snapshot.process(pid).cloned()
    }
    fn inspect(&mut self) -> Result<(), String> {
        if self.live() {
            self.leave();
            return self.inspect_live();
        }
        let table = self.table();
        let Some(row) = table
            .rows
            .get(self.index.min(table.rows.len().saturating_sub(1)))
        else {
            return Ok(());
        };
        if (self.page, self.tab) == (SETTINGS, 0) {
            return self.setting(&row.cells[0], None);
        }
        if (self.page, self.tab) == (SETTINGS, 1) && row.cells[0] == "Clear saved history" {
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
        let kind = tabs(self.page)[self.tab];
        if columns::keys(kind).is_empty() {
            return None;
        }
        match key {
            Key::Char(k) => columns::shortcut(kind, k),
            Key::Click(x, y) => {
                if y != 3 {
                    return None;
                }
                table::column_at(&self.table(), self.view.main(self.width), x)
            }
            _ => None,
        }
    }
    /// What the cursor is on, so that an open panel can follow it.
    fn under(&self) -> Option<String> {
        if self.live() {
            return self.view.pick.get(self.view.slot()).cloned();
        }
        self.current().map(|r| self.identity(&r))
    }
    fn handle(&mut self, key: Key) -> Result<bool, String> {
        let was = self.dialog.as_ref().and_then(|_| self.under());
        let quit = self.act(key)?;
        if self.dialog.is_some() && self.prompt.is_none() && self.under() != was && was.is_some() {
            self.dialog = None;
            let _ = self.inspect(); // some rows have nothing more to tell
        }
        Ok(quit)
    }
    fn act(&mut self, key: Key) -> Result<bool, String> {
        use Key::*;
        if key == Ctrl('c') {
            return Ok(true);
        }
        if matches!(key, Drag(..)) && !self.scrubbing() {
            return Ok(false);
        }
        self.message.clear();
        self.ready = None;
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
        if matches!(
            self.prompt,
            Some(Prompt::Action(..) | Prompt::Confirm(..) | Prompt::Cores(..))
        ) {
            self.choose(key)?;
            return Ok(false);
        }
        if self.prompt.is_some() {
            match key {
                Esc => {
                    if let Some(Prompt::Filter(_)) = self.prompt.take() {
                        self.filter_column = None;
                        self.set_query(String::new());
                    }
                }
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
            // A filter works while it is typed.
            if let Some(Prompt::Filter(scope)) = &self.prompt {
                self.filter_column = scope.map(|(col, _)| col).filter(|_| !self.input.is_empty());
                self.set_query(self.input.clone());
            }
            return Ok(false);
        }
        if self.prompt.is_none() && !self.help && self.timeline_key(key)? {
            return Ok(false);
        }
        self.arrive()?; // all other keys are about the page, so it must have caught up
        if let Some(d) = &mut self.dialog {
            match key {
                Esc | Enter | Char('i') => {
                    self.shutting = self.dialog.take();
                    return Ok(false);
                }
                Char('J') => {
                    d.scroll = (d.scroll + 1).min(d.max_scroll);
                    return Ok(false);
                }
                Char('K') => {
                    d.scroll = d.scroll.saturating_sub(1);
                    return Ok(false);
                }
                _ => {}
            }
        }
        if self.help {
            self.help = false;
            return Ok(key == Char('q'));
        }
        if let (Some(first), Char(c)) = (self.pending_key.take(), key) {
            match (first, c) {
                ('g', 'g') => self.step_rows(isize::MIN / 2),
                ('g', 't') => self.turn(true),
                ('g', 'T') => self.turn(false),
                ('z', _) => {
                    let at = if self.live() {
                        self.view.place()
                    } else {
                        self.index
                    };
                    self.view.align(c, at);
                }
                _ => {}
            }
            return Ok(false);
        }
        if let Some(col) = self.column_key(key) {
            self.reverse = self.sort == col && !self.reverse;
            self.sort = col;
            self.index = 0;
            self.ready = None;
            return Ok(false);
        }
        let half = (self.view.room.get() / 2).max(1) as isize;
        match key {
            Char('q') => return Ok(true),
            Char('?') => self.help = true,
            Char(ch @ '1'..='6') => self.change((ch as u8 - b'1') as usize, 0),
            Char('L') | Tab => self.turn(true),
            Char('H') | BackTab => self.turn(false),
            Char('s') => self.across(1, true),
            Char(',') if self.page == SETTINGS => self.change(self.back, 0),
            Char('a') if self.page == HISTORY => self.change(self.back, 0),
            Char('a') => self.change(HISTORY, 0),
            Char(',') => self.change(SETTINGS, 0),
            Char('c') => self.change(SETTINGS, 2),
            Char(' ') => {
                if self.mode == Mode::Live {
                    self.mode = Mode::Frozen;
                    self.view.shown = Some(self.view.live.clone());
                } else {
                    self.back_live();
                }
            }
            Char('/') if self.page != GRAPHS => {
                self.ask(Prompt::Filter(None));
                self.input = self.query.clone();
            }
            Char('f') if (self.page, self.tab) == (HISTORY, 1) => {
                self.ask(Prompt::Filter(Some((1, "Category"))));
            }
            Char('f') if !columns::keys(tabs(self.page)[self.tab]).is_empty() => {
                self.ask(Prompt::Column);
            }
            Char('t') => self.open_timeline()?,
            Char(':') => {
                self.ask(Prompt::Time);
                if let Some(at) = self.current().and_then(|r| r.at) {
                    self.input = at.to_string();
                }
            }
            Char('!') => {
                self.check_live()?;
                let p = self.target().ok_or("Pick one process in Processes")?;
                self.ask(Prompt::Action(p, 0));
            }
            Char('d') if (self.page, self.tab) == (HISTORY, 1) => {
                if let Some(row) = self.current()
                    && let Subject::Event(index) = row.subject
                    && let Some(e) = self.update.events.get(index).cloned()
                {
                    self.view.live.forget(&e);
                    let all = self.update.events.iter();
                    let same = all.filter(|o| o.category() == e.category() && o.title == e.title);
                    self.dismissed.extend(same.cloned());
                    self.ready = None;
                    self.message = "Dismissed here · still in the saved history".into();
                }
            }
            Char(c @ ('g' | 'z')) => self.pending_key = Some(c),
            Char('i') => self.inspect()?,
            Enter if !self.live() => self.inspect()?,
            Enter if self.view.open[self.view.slot()] => self.leave(),
            Enter => self.open(),
            Esc if self.live() && self.view.open[self.view.slot()] => self.leave(),
            Esc if self.page >= HISTORY && self.query.is_empty() => self.change(self.back, 0),
            Esc => {
                self.filter_column = None;
                self.set_query(String::new());
            }
            Left | Right if self.mode != Mode::Live => self.step(key == Right)?,
            Left | Char('h') if self.page <= NETWORK && (self.dialog.is_some() || !self.live()) => {
                self.shutting = self.dialog.take();
            }
            Left | Char('h') => self.across(-1, false),
            Right | Char('l') if self.view.listed() => self.open(),
            Right | Char('l') if self.page <= NETWORK => self.inspect()?,
            Right | Char('l') => self.across(1, false),
            Up | Char('k') | ScrollUp(..) => self.down(-1),
            Down | Char('j') | ScrollDown(..) => self.down(1),
            Ctrl('d') => self.step_rows(half),
            Ctrl('u') => self.step_rows(-half),
            PageDown | Ctrl('f') => self.step_rows(2 * half),
            PageUp | Ctrl('b') => self.step_rows(-2 * half),
            Home => self.step_rows(isize::MIN / 2),
            Char('G') | End => self.step_rows(isize::MAX / 2),
            Click(x, y) => self.click(x, y),
            Char(c) if self.live() && self.view.columns().contains(c) => self.view.order(c),
            _ => {}
        }
        Ok(false)
    }
    /// Enter and l: what there is to know about the thing under the cursor.
    fn open(&mut self) {
        self.view.open[self.view.slot()] = self.page != GRAPHS;
    }
    fn leave(&mut self) {
        self.view.open[self.view.slot()] = false;
    }
    fn across(&mut self, by: isize, section: bool) {
        if section && self.page == OVERVIEW {
            self.focus(1 - self.tab);
        } else if section || self.page >= HISTORY {
            let n = tabs(self.page).len() as isize;
            self.change(self.page, (self.tab as isize + by).rem_euclid(n) as usize);
        } else if self.view.listed() {
            self.leave();
        } else {
            self.view.go(by, 0);
        }
    }
    fn down(&mut self, by: isize) {
        if self.live() {
            self.view.go(0, by);
        } else {
            self.step_rows(by);
        }
    }
    /// Move the cursor by rows. The light follows through every row in between.
    fn step_rows(&mut self, by: isize) {
        if self.live() {
            return self.view.step(by);
        }
        let count = self
            .ready
            .as_ref()
            .map_or_else(|| self.table().rows.len(), |t| t.rows.len());
        let last = count.saturating_sub(1);
        let from = self.index.min(last);
        let to = from.saturating_add_signed(by).min(last);
        let mut passed: Vec<_> = if from < to {
            (from..to).collect()
        } else {
            (to + 1..=from).rev().take(from - to).collect()
        };
        // Only rows near the cursor can be on screen.
        passed.drain(..passed.len().saturating_sub(200));
        let keys: Vec<_> = passed.into_iter().map(|i| self.trail_key(i)).collect();
        self.view.comet.extend(&keys);
        self.index = to;
    }
    fn click(&mut self, x: usize, y: usize) {
        let within = |&&(a, b): &&(usize, usize)| (a..b).contains(&x);
        if y < 2 {
            let hits = self.view.page_hits.borrow();
            let hit = hits.iter().position(|h| within(&h));
            drop(hits);
            if let Some(page) = hit.filter(|&page| page < HISTORY) {
                self.change(page, 0);
            }
        } else if y == 2 && self.page != OVERVIEW {
            let hits = self.view.tab_hits.borrow();
            let hit = hits.iter().position(|h| within(&h));
            drop(hits);
            if let Some(tab) = hit {
                self.change(self.page, tab);
            }
        } else if self.live() {
            let was = self.tab;
            self.view.click(x, y);
            if self.view.tab != was {
                self.view.open = [false; 6];
                self.tab = self.view.tab;
            }
        } else if (4..4 + self.view.room.get()).contains(&y) {
            let to = self.view.top[self.page].get() + y - 4;
            self.step_rows(to as isize - self.index as isize);
        }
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

/// Samples of saved history that lead up to a past moment.
const WINDOW: usize = 32;
/// Saved samples this many seconds apart still belong together.
const GAP: i64 = 45;

pub fn run() -> Result<(), String> {
    let mut terminal = Terminal::enter()
        .map_err(|e| format!("Interactive terminal required ({e}); try overtop --help"))?;
    terminal.follow_theme(config::theme_path());
    let updates = runtime::subscribe();
    let beats = world::beats();
    let start = Instant::now();
    let mut app = None::<App>;
    loop {
        let tick = start.elapsed().as_secs_f64();
        if let Some(state) = &mut app {
            state.view.tick = tick;
            state.view.live.now = tick;
            state.view.comet.fly(tick);
            for beat in beats.try_iter() {
                match beat {
                    world::Beat::Load(v) => state.view.live.pulse_in(v),
                    world::Beat::Usb(v) => state.view.live.usb = v,
                }
            }
        }
        match updates.try_recv() {
            Ok(Ok(update)) => match &mut app {
                Some(state) => state.accept(update),
                None => {
                    let mut state = App::new(update, tick);
                    state.saved = Some(config::db_path());
                    let _ = state.remember(); // without history it starts from here
                    app = Some(state);
                }
            },
            Ok(Err(e)) => match &mut app {
                Some(state) => state.error = e,
                None => return Err(e),
            },
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return Err("Monitoring thread stopped".into());
            }
            Err(_) => {}
        }
        terminal.refresh_theme().map_err(|e| e.to_string())?;
        let (w, h) = terminal.size();
        let mut wait = 33;
        let (scene, color) = match &mut app {
            Some(state) if tick >= 0.9 => {
                state.width = w;
                let scene = state.render(w, h);
                // 60 frames a second while something eases, 30 while only the graphs flow. A
                // table at rest has nothing that flows.
                wait = match state.page {
                    _ if state.view.moving.get() => 16,
                    _ if !state.live() && state.view.main(w) == w => 100,
                    _ => 33,
                };
                (scene, state.update.cfg.color)
            }
            _ => (render::splash(w, h, tick), true),
        };
        terminal.draw(&scene, color).map_err(|e| e.to_string())?;
        // Act on every waiting key before drawing, so holding one never lags behind. Still draw
        // now and then when the keys are slow ones.
        let spent = start.elapsed().as_secs_f64() - tick;
        let mut wait = Duration::from_millis(wait).saturating_sub(Duration::from_secs_f64(spent));
        let mut busy = Duration::ZERO;
        while busy < Duration::from_millis(40)
            && let Some(key) = terminal.poll(wait).map_err(|e| e.to_string())?
        {
            wait = Duration::ZERO;
            let began = Instant::now();
            let Some(state) = &mut app else {
                if matches!(key, Key::Ctrl('c') | Key::Char('q')) {
                    return Ok(());
                }
                continue;
            };
            state.view.tick = start.elapsed().as_secs_f64();
            match state.handle(key) {
                Ok(true) => return Ok(()),
                Err(e) => state.message = e,
                _ => {}
            }
            busy += began.elapsed();
        }
    }
}
