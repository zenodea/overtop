//! A strip of time below the page. Moving along it moves everything above to that moment.
use super::{view::View, world::calm, *};
use crate::store::GraphBucket;
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::mpsc,
    thread,
};

/// How much time fits on the strip, and what that is called.
const SPANS: [(i64, &str); 8] = [
    (5 * 60, "5m"),
    (30 * 60, "30m"),
    (2 * 3600, "2h"),
    (12 * 3600, "12h"),
    (2 * 86400, "2d"),
    (7 * 86400, "7d"),
    (30 * 86400, "30d"),
    (90 * 86400, "90d"),
];

struct Samples {
    db: Option<Store>,
    session: Vec<i64>,
}

impl Samples {
    // Saved and session samples can overlap, or fill gaps in one another.
    fn edge(&self, lo: i64, hi: i64, latest: bool) -> Result<Option<i64>, String> {
        let saved = match &self.db {
            Some(db) => db.sample_time(lo, hi, latest)?,
            None => None,
        };
        let times = self
            .session
            .iter()
            .copied()
            .filter(|t| (lo..=hi).contains(t))
            .chain(saved);
        Ok(if latest { times.max() } else { times.min() })
    }

    fn nearest(&self, lo: i64, target: i64, hi: i64) -> Result<Option<i64>, String> {
        let before = self.edge(lo, target, true)?;
        let after = self.edge(target, hi, false)?;
        Ok(before
            .into_iter()
            .chain(after)
            .min_by_key(|t| t.abs_diff(target)))
    }
}

/// When something worth a colour happened: from, until, how loud it is, and what it was.
/// The change itself is at the end: a use is only known in full once it has stopped.
type Mark = (i64, i64, u8, String);

/// The kinds of events that can become one.
const MARKED: [&str; 2] = ["privacy", "detection"];

/// Changes this many seconds apart belong together, such as a call that takes two devices.
const TOGETHER: i64 = 5;

fn mark(e: &Event) -> Option<Mark> {
    match e.kind.as_str() {
        "privacy" if !calm(&e.resource, &e.app) => {
            let from = e.observed_since.filter(|_| e.action == "stopped");
            let loud = u8::from(e.resource == "Input");
            Some((from.unwrap_or(e.at), e.at, loud, e.title.clone()))
        }
        "detection" => match e.level.as_str() {
            "warning" => Some((e.at, e.at, 2, e.title.clone())),
            "critical" => Some((e.at, e.at, 3, e.title.clone())),
            _ => None,
        },
        _ => None,
    }
}

/// What was measured, by the time of its sample.
type Readings = BTreeMap<i64, f64>;

fn load(s: &Snapshot) -> (i64, f64) {
    (s.at, s.hardware.cpu.unwrap_or(0.))
}
fn traffic(s: &Snapshot) -> (i64, f64) {
    (s.at, traffic_rate(s).unwrap_or(0.))
}

/// From this load on the graph is more red than yellow.
const RED: f64 = 80.;

/// The hottest sample of every red stretch. Less than a minute of relief does not end one.
fn peaks(cpu: &Readings) -> Vec<Mark> {
    let mut all: Vec<(i64, f64)> = vec![];
    let mut last = i64::MIN;
    for (&at, &v) in cpu.iter().filter(|r| *r.1 >= RED) {
        match all.last_mut() {
            Some(top) if at - last <= 60 => {
                if v > top.1 {
                    *top = (at, v);
                }
            }
            _ => all.push((at, v)),
        }
        last = at;
    }
    let name = |(at, v)| (at, at, 3, format!("CPU {v:.0}%"));
    all.into_iter().map(name).collect()
}

#[derive(Default)]
struct History {
    cpu: Vec<(i64, f64)>,
    buckets: Vec<GraphBucket>,
}

impl History {
    fn read(db: &Store, since: i64, until: i64, latest: i64) -> Result<Self, String> {
        Ok(Self {
            cpu: db.loads(since, until)?,
            // Recently replayed frames can omit peaks between snapshots too.
            buckets: db.graph_buckets(since, latest)?,
        })
    }
}

enum Found {
    Traffic(i64, f64),
    Marks(Vec<Mark>),
}

pub(super) struct Timeline {
    span: usize,
    end: i64,
    head: i64,                             // the cursor, which moves at once
    goal: Option<i64>,                     // the sample the page still has to show for it
    drawn: Option<[f64; 3]>, // end, span and cursor as they are on screen, gliding after the real ones
    rest: bool,              // nothing glides
    tick: f64,               // when it was last drawn
    run: (usize, bool, f64), // steps in a row, which way, and when the last one was
    held: bool,              // by the mouse
    cpu: Readings,           // of every sample there is
    past: Option<mpsc::Receiver<History>>, // what was saved before this was opened
    buckets: BTreeMap<i64, GraphBucket>,
    known: i64, // up to here they come from saved samples, then from this session
    peaks: Vec<Mark>,
    net: Readings, // peaks plus one sample per column for older recordings
    marks: BTreeSet<Mark>,
    feed: Option<mpsc::Receiver<Found>>,
    asked: (usize, i64, usize), // what the feed was last asked for
    rail: Cell<(usize, usize, usize, usize)>, // x, width, y, height
}

impl App {
    fn samples(&self) -> Result<Samples, String> {
        let saved = self.saved.as_ref();
        let exists = |path: &&PathBuf| path.try_exists().unwrap_or(false);
        Ok(Samples {
            db: saved
                .filter(exists)
                .map(|path| Store::open(path, false))
                .transpose()?,
            session: self.frames.iter().map(|s| s.at).collect(),
        })
    }

    /// The newest moment there is, whatever is on screen.
    fn latest(&self) -> i64 {
        self.pending.as_ref().unwrap_or(&self.update).snapshot.at
    }

    pub(super) fn step(&mut self, forward: bool) -> Result<(), String> {
        let at = self.update.snapshot.at;
        let samples = self.samples()?;
        if forward {
            match samples.edge(at.saturating_add(1), i64::MAX, false)? {
                Some(next) if next < self.latest() => self.jump_exact(next, samples.db.as_ref()),
                _ => {
                    self.back_live();
                    Ok(())
                }
            }
        } else {
            let before = samples.edge(0, at.saturating_sub(1), true)?;
            self.jump_exact(before.ok_or("The oldest sample")?, samples.db.as_ref())
        }
    }

    pub(super) fn jump(&mut self, at: i64) -> Result<(), String> {
        let samples = self.samples()?;
        let target = samples.edge(0, at, true)?.ok_or(if samples.db.is_none() {
            "Outside session history · run overtop daemon for persistent history"
        } else {
            "No snapshot at or before that time"
        })?;
        self.jump_exact(target, samples.db.as_ref())?;
        if at - target > 10 {
            self.message = format!(
                "Nearest earlier sample · {} before requested time",
                age(at - target)
            );
        }
        Ok(())
    }

    /// Open on what is on screen, or on the event under the cursor.
    pub(super) fn open_timeline(&mut self) -> Result<(), String> {
        if self.timeline.is_some() {
            self.folding = self.timeline.take();
            return Ok(());
        }
        if self.page == HISTORY
            && let Some(at) = self.current().and_then(|row| row.at)
        {
            self.jump(at)?;
        }
        let samples = self.samples()?;
        let first = samples.edge(0, i64::MAX, false)?;
        let past = self.latest() - first.unwrap_or(self.latest());
        // Start with everything there is, but no more than half a day.
        let span = SPANS[..3].iter().position(|s| s.0 >= past).unwrap_or(3);
        let mut timeline = Timeline::new(span, self.latest());
        timeline.head = self.update.snapshot.at;
        timeline.cpu = self.frames.iter().map(load).collect();
        timeline.net = self.frames.iter().map(traffic).collect();
        timeline.known = self.frames.front().map_or(0, |s| s.at);
        timeline.peaks = peaks(&timeline.cpu);
        if let (Some(_), Some(path)) = (&samples.db, self.saved.clone()) {
            let (send, past) = mpsc::channel();
            timeline.past = Some(past);
            let until = timeline.known - 1;
            let latest = self.latest();
            thread::spawn(move || {
                let loads =
                    Store::open(&path, false).and_then(|db| History::read(&db, 0, until, latest));
                send.send(loads.unwrap_or_default())
            });
        }
        timeline.hear(&self.update.events);
        self.timeline = Some(timeline);
        Ok(())
    }

    /// The strip takes the keys that move through time. All others still belong to the page.
    /// They only move the cursor: the page follows once a frame, however many keys there were.
    pub(super) fn timeline_key(&mut self, key: Key) -> Result<bool, String> {
        let (now, at) = (self.view.tick, self.update.snapshot.at);
        let live = self.mode == Mode::Live;
        let Some(t) = &mut self.timeline else {
            return Ok(false);
        };
        let live = live && t.goal.is_none();
        if live {
            t.head = at;
        }
        let (span, head) = (SPANS[t.span].0, t.head);
        t.held &= matches!(key, Key::Drag(..));
        match key {
            Key::Right | Key::Char('l' | 'w' | 'n') if live => (),
            Key::Left => {
                let by = t.seconds(false, now);
                self.seek(head - by)?;
            }
            Key::Right => {
                let by = t.seconds(true, now);
                self.seek(head + by)?;
            }
            Key::Char('h') => self.moment_beside(false, live, true)?,
            Key::Char('l') => self.moment_beside(true, live, true)?,
            Key::Char('b') => self.seek(head - span / 10)?,
            Key::Char('w') => self.seek(head + span / 10)?,
            Key::Char('p') => self.moment_beside(false, live, false)?,
            Key::Char('n') => self.moment_beside(true, live, false)?,
            Key::Char('0') => self.seek(0)?,
            Key::Char('$') => self.back_live(),
            Key::Char('+' | '=') => t.zoom(t.span.saturating_sub(1)),
            Key::Char('-') => t.zoom((t.span + 1).min(SPANS.len() - 1)),
            Key::Esc if self.dialog.is_none() => {
                self.folding = self.timeline.take();
                if self.mode != Mode::Live {
                    self.back_live();
                }
            }
            Key::ScrollUp(_, y) | Key::ScrollLeft(_, y) if t.covers(y) => {
                let by = 2 * t.pace(false, now);
                self.seek(head - by)?;
            }
            Key::ScrollDown(_, y) | Key::ScrollRight(_, y) if t.covers(y) => {
                let by = 2 * t.pace(true, now);
                if !live {
                    self.seek(head + by)?;
                }
            }
            Key::Click(x, y) if t.covers(y) => {
                t.held = true;
                match t.change_at(x) {
                    Some(at) => self.land(at)?, // a change is small, so being close is enough
                    None => {
                        let to = t.time(x);
                        self.point(to)?;
                    }
                }
            }
            Key::Drag(x, _) if t.held => {
                let to = t.time(x);
                self.point(to)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The mouse went down on the strip and is still held.
    pub(super) fn scrubbing(&self) -> bool {
        self.timeline.as_ref().is_some_and(|t| t.held)
    }

    /// To the sample closest to a time, but always past the current one in that direction.
    fn seek(&mut self, to: i64) -> Result<(), String> {
        let at = self.timeline.as_ref().map_or(to, |t| t.head);
        let samples = self.samples()?;
        let back = to < at || to == 0;
        let found = if back {
            samples.nearest(0, to.clamp(0, at.max(1) - 1), at - 1)?
        } else {
            samples.nearest(at.saturating_add(1), to.max(at + 1), i64::MAX)?
        };
        match found {
            Some(at) => self.aim(at, at),
            None if back => self.message = "This is the oldest sample".into(),
            None => self.back_live(),
        }
        Ok(())
    }

    /// To the sample closest to where the mouse is.
    fn point(&mut self, to: i64) -> Result<(), String> {
        if let Some(at) = self.samples()?.nearest(0, to.max(0), i64::MAX)? {
            self.aim(at, at);
        }
        Ok(())
    }

    /// To the moment something changed, with the sample closest to it.
    fn land(&mut self, at: i64) -> Result<(), String> {
        let sample = self.samples()?.nearest(0, at, i64::MAX)?;
        let sample = sample.ok_or("No sample was kept from then")?;
        if let Some(t) = &mut self.timeline {
            (t.head, t.goal) = (at, Some(sample));
        }
        Ok(())
    }

    fn aim(&mut self, head: i64, sample: i64) {
        if sample >= self.latest() {
            self.back_live();
        } else if let Some(t) = &mut self.timeline {
            (t.head, t.goal) = (head, Some(sample));
        }
    }

    /// To the closest device use that started or stopped on one side of the cursor, or to
    /// whatever is red there. Warnings are far more common and would be in the way.
    fn moment_beside(&mut self, forward: bool, live: bool, red: bool) -> Result<(), String> {
        let db = self.samples()?.db;
        let Some(t) = &mut self.timeline else {
            return Ok(());
        };
        if red {
            t.remember(true);
        }
        let head = t.head;
        let from = |apart: i64| match forward {
            _ if live => head,
            true => head + apart,
            false => head - apart,
        };
        let beside = |at: i64, from: i64| if forward { at >= from } else { at <= from };
        let stop = |m: &Mark| m.2 < 2 || (red && m.2 == 3);
        let event = from(TOGETHER + 1);
        let heard = t.marks.iter().filter(|m| stop(m) && beside(m.1, event));
        let hot = t.peaks.iter().filter(|m| red && beside(m.1, from(1)));
        let mut all: Vec<i64> = heard.chain(hot).map(|m| m.1).collect();
        if let Some(db) = db {
            for kind in MARKED {
                let keep = |e: &Event| mark(e).is_some_and(|m| stop(&m));
                let found = db.event_beside(event, kind, forward, keep)?;
                all.extend(found.map(|e| e.at));
            }
        }
        let next = if forward {
            all.into_iter().min()
        } else {
            all.into_iter().max()
        };
        match next {
            Some(at) => self.land(at)?,
            None if forward => self.back_live(),
            None if red => self.message = "Nothing red and no privacy change before this".into(),
            None => self.message = "No privacy change before this".into(),
        }
        Ok(())
    }

    /// Bring the page to where the cursor went.
    pub(super) fn arrive(&mut self) -> Result<(), String> {
        let Some(t) = &mut self.timeline else {
            return Ok(());
        };
        let (Some(at), head) = (t.goal.take(), t.head) else {
            return Ok(());
        };
        if self.mode != Mode::Past || self.update.snapshot.at != at {
            let samples = self.samples()?;
            self.jump_exact(at, samples.db.as_ref())?;
        }
        if let Some(t) = &mut self.timeline {
            t.head = head;
        }
        if at.abs_diff(head) > 10 {
            let far = age(at.abs_diff(head) as i64);
            self.message = format!("The page shows the closest sample · {far} away");
        }
        Ok(())
    }

    /// Bring the strip up to date before it is drawn.
    pub(super) fn wind(&mut self, w: usize) {
        let (latest, live) = (self.latest(), self.mode == Mode::Live);
        let Some(t) = &mut self.timeline else {
            return;
        };
        t.remember(false);
        if let (Some(old), Some(new)) = (self.frames.front(), self.frames.back())
            && !t.cpu.contains_key(&new.at)
        {
            // Samples that have left this session can only be shown if they were saved.
            let saved = self.saved.as_ref().filter(|_| t.known < old.at);
            if let Some(db) = saved.and_then(|path| Store::open(path, false).ok())
                && let Ok(loads) = History::read(&db, t.known, old.at - 1, latest)
            {
                t.cpu.split_off(&t.known);
                t.add_history(loads);
                t.known = old.at;
            }
            t.cpu.extend(self.frames.iter().map(load));
            t.net.extend([traffic(new)]);
            t.peaks = peaks(&t.cpu);
        }
        let cols = w.saturating_sub(GUTTER);
        t.follow(latest, live);
        if t.glide(self.view.tick, cols) {
            self.view.moving.set(true);
        }
        t.load(self.saved.as_ref(), cols);
        while let Some(feed) = &t.feed {
            match feed.try_recv() {
                Ok(Found::Traffic(at, v)) => {
                    t.net.entry(at).or_insert(v);
                }
                Ok(Found::Marks(marks)) => t.marks.extend(marks),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => t.feed = None,
            }
        }
    }
}

/// Columns left of the graph, for its names.
const GUTTER: usize = 6;

impl Timeline {
    fn new(span: usize, end: i64) -> Self {
        Self {
            span,
            end,
            head: end,
            goal: None,
            drawn: None,
            rest: true,
            tick: 0.,
            run: (0, false, 0.),
            held: false,
            cpu: Readings::new(),
            past: None,
            buckets: BTreeMap::new(),
            known: 0,
            peaks: vec![],
            net: Readings::new(),
            marks: BTreeSet::new(),
            feed: None,
            asked: (0, 0, 0),
            rail: Cell::default(),
        }
    }

    pub(super) fn hear(&mut self, events: &[Event]) {
        self.marks.extend(events.iter().filter_map(mark));
    }

    /// Take in what was read from history. `now` waits for it, which is a moment at most.
    fn remember(&mut self, now: bool) {
        let Some(past) = &self.past else {
            return;
        };
        let loads = if now {
            past.recv().ok()
        } else {
            match past.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                found => found.ok(),
            }
        };
        self.add_history(loads.unwrap_or_default());
        self.peaks = peaks(&self.cpu);
        self.past = None;
    }

    fn add_history(&mut self, history: History) {
        self.cpu.extend(history.cpu);
        for b in history.buckets {
            for (series, stats) in [(&mut self.cpu, &b.cpu), (&mut self.net, &b.net)] {
                if stats.count > 0 {
                    series.insert(stats.peak_at, stats.max);
                }
            }
            self.buckets.insert(b.at, b);
        }
    }

    fn summary(&self) -> Option<String> {
        let (_, b) = self.buckets.range(..=self.head).next_back()?;
        if self.head > b.last || b.cpu.count.max(b.net.count) < 2 {
            return None;
        }
        let mut text = String::from("min/mean/max");
        if b.cpu.count > 0 {
            let s = &b.cpu;
            text += &format!("  CPU {:.0}/{:.0}/{:.0}%", s.min, s.mean, s.max);
        }
        if b.net.count > 0 {
            let s = &b.net;
            let rates = [s.min, s.mean, s.max].map(|v| bytes(v as u64));
            text += &format!("  Net {}/s", rates.join("/"));
        }
        Some(text)
    }

    /// The page went somewhere by itself.
    pub(super) fn rest_at(&mut self, at: i64) {
        (self.head, self.goal) = (at, None);
    }

    /// How many steps were made in a row, one right after the other.
    fn held_for(&mut self, forward: bool, now: f64) -> usize {
        let (run, way, last) = self.run;
        let again = way == forward && now - last < 0.1;
        let run = if again { run + 1 } else { 0 };
        self.run = (run, forward, now);
        run
    }

    /// Seconds for an arrow: to the very next sample, and further the longer it is held.
    fn seconds(&mut self, forward: bool, now: f64) -> i64 {
        let more = self.held_for(forward, now) / 8 * 10;
        (more as i64).clamp(1, (SPANS[self.span].0 / 100).max(1))
    }

    /// Seconds for the wheel: a column, so that it can be seen at any zoom, and more if it
    /// keeps turning, up to a fortieth of the strip.
    fn pace(&mut self, forward: bool, now: f64) -> i64 {
        let run = self.held_for(forward, now);
        let wide = self.rail.get().1;
        let columns = (1 + run / 8).min((wide / 40).max(1));
        let secs = SPANS[self.span].0 * columns as i64;
        secs.checked_div(wide as i64).unwrap_or(1).max(1)
    }

    /// Keep the cursor inside the window, with some room around it to see where it goes.
    fn follow(&mut self, latest: i64, live: bool) {
        let (span, head) = (SPANS[self.span].0, self.head);
        if live {
            (self.head, self.end) = (latest, latest);
            return;
        }
        // Under the mouse the window must not run away.
        let room = if self.held { 0 } else { span / 8 };
        self.end = if (self.end - span - room..=self.end + room).contains(&head) {
            self.end.clamp(head + room, head + span - room)
        } else {
            head + span / 2
        };
        self.end = self.end.min(latest); // there is nothing to see in the future
    }

    /// The cursor stays where it is on screen, and time grows or shrinks around it.
    fn zoom(&mut self, span: usize) {
        let after = (self.end - self.head) as f64 / SPANS[self.span].0 as f64;
        self.span = span;
        self.end = self.head + (after * SPANS[span].0 as f64) as i64;
    }

    /// Let what is on screen glide to where it should be. True until it is there.
    fn glide(&mut self, tick: f64, cols: usize) -> bool {
        let goal = [self.end, SPANS[self.span].0, self.head].map(|v| v as f64);
        let drawn = self.drawn.get_or_insert(goal);
        // A page at rest is drawn less often, and the first move must not skip ahead for that.
        let most = if self.rest { 0.033 } else { f64::MAX };
        let near = 1. - (-(tick - self.tick).min(most) / 0.06).exp();
        self.tick = tick;
        let close = drawn[1] / (4 * cols.max(1)) as f64;
        self.rest = true;
        for (i, (v, to)) in drawn.iter_mut().zip(goal).enumerate() {
            *v += (to - *v) * near;
            // The mouse is already there.
            if (to - *v).abs() < close || (i == 2 && self.held) {
                *v = to;
            } else {
                self.rest = false;
            }
        }
        !self.rest
    }

    /// End, span and cursor as they are on screen.
    fn shown(&self) -> [f64; 3] {
        let real = [self.end, SPANS[self.span].0, self.head];
        self.drawn.unwrap_or(real.map(|v| v as f64))
    }

    /// The column of a moment, and the moment of a column.
    fn column(&self, at: f64) -> usize {
        let ([end, span, _], (x, n, ..)) = (self.shown(), self.rail.get());
        let part = ((at - end) / span + 1.).clamp(0., 1.);
        x + (part * n.saturating_sub(1) as f64).round() as usize
    }
    fn time(&self, x: usize) -> i64 {
        let ([end, span, _], (left, n, ..)) = (self.shown(), self.rail.get());
        let last = n.saturating_sub(1).max(1);
        let part = x.saturating_sub(left).min(last) as f64 / last as f64;
        (end - span + part * span).round() as i64
    }

    /// Whether a row belongs to the strip, with the times below it.
    fn covers(&self, y: usize) -> bool {
        let (_, _, top, tall) = self.rail.get();
        tall > 0 && (top..=top + tall).contains(&y)
    }

    /// The change drawn at a column or right beside it.
    fn change_at(&self, x: usize) -> Option<i64> {
        let [end, span, _] = self.shown();
        let seen = (end - span) as i64..=end as i64;
        let all = self.marks.iter().chain(&self.peaks).map(|m| m.1);
        let all = all.filter(|t| seen.contains(t));
        all.map(|t| (self.column(t as f64).abs_diff(x), t))
            .filter(|(off, _)| *off <= 1)
            .min()
            .map(|(_, t)| t)
    }

    /// Seconds in one of `n` equal steps, and the number of the first step on the strip. Steps
    /// are counted from a fixed point, so a reading never wanders from one to the next.
    fn steps(end: f64, span: f64, n: usize) -> (f64, i64) {
        let each = span / n.max(1) as f64;
        (each, (end / each).floor() as i64 + 1 - n as i64)
    }

    /// Read what is missing on another thread, newest first, so that the keys never wait.
    fn load(&mut self, saved: Option<&PathBuf>, cols: usize) {
        let span = SPANS[self.span].0;
        // A window that follows the present asks again only now and then.
        let ask = (self.span, self.end / (span / 16).max(1), cols);
        let Some(path) = saved.filter(|_| ask != self.asked) else {
            return;
        };
        self.asked = ask;
        let (each, first) = Self::steps(self.end as f64, span as f64, cols);
        let start = |i: i64| (i as f64 * each).ceil() as i64;
        // Then half a window on both sides, to have it before anyone gets there.
        let (last, more) = (first + cols as i64, cols as i64 / 2);
        let missing: Vec<_> = (first - 1 - more..last)
            .rev()
            .chain(last..last + more)
            .map(|i| (start(i), start(i + 1) - 1))
            .filter(|&(lo, hi)| lo <= hi && self.net.range(lo..=hi).next().is_none())
            .collect();
        let (send, feed) = mpsc::channel();
        self.feed = Some(feed);
        let (path, from, end) = (path.clone(), self.end - span * 3 / 2, self.end + span / 2);
        // It stops by itself as soon as nobody listens any more. One bad sample is only skipped.
        thread::spawn(move || -> Option<()> {
            let db = Store::open(&path, false).ok()?;
            for kind in MARKED {
                let events = db.events(from, end, kind, "", 4000).unwrap_or_default();
                let marks = events.iter().filter_map(mark).collect();
                send.send(Found::Marks(marks)).ok()?;
            }
            for (lo, hi) in missing {
                let at = db.sample_time(lo, hi, false).ok().flatten();
                let found = at.and_then(|at| db.series(at, at, 1).ok()?.pop());
                if let Some(s) = found {
                    let (at, v) = traffic(&s);
                    send.send(Found::Traffic(at, v)).ok()?;
                }
            }
            Some(())
        });
    }

    /// The peak of a stretch of time, or the line between its neighbours. None if nobody was
    /// watching: then they are further apart than samples are kept, or than two columns, as
    /// only one sample is read for each.
    fn value(all: &Readings, (lo, hi): (i64, i64), column: f64, latest: i64) -> Option<f64> {
        let peak = all.range(lo..hi.max(lo + 1)).map(|r| *r.1);
        if let Some(v) = peak.reduce(f64::max) {
            return Some(v);
        }
        let (a, v) = all.range(..lo).next_back()?;
        let (b, z) = all.range(lo..).next()?;
        let kept = if latest - lo < 7 * 86400 { 150 } else { 2000 };
        let apart = kept.max((2. * column).ceil() as i64);
        let part = (lo - a) as f64 / (b - a) as f64;
        (b - a <= apart).then(|| v + (z - v) * part)
    }

    pub(super) fn tall(h: usize) -> usize {
        if h >= 34 { 8 } else { 6 }
    }

    pub(super) fn draw(
        &self,
        v: &View,
        c: &mut Canvas,
        (y, h): (usize, usize),
        past: bool,
        latest: i64,
    ) {
        let (p, w) = (palette(), c.w);
        let name = SPANS[self.span].1;
        let [end, span, head] = self.shown();
        let (from, until) = ((end - span) as i64, end as i64);
        let (x, n) = (GUTTER, w - GUTTER);
        let note = if past {
            let back = age(latest - self.head);
            format!("{} · {back} back", timestamp(self.head))
        } else {
            "live".into()
        };
        let mut title = String::from("Timeline");
        if past
            && let Some(summary) = self.summary()
            && width(&summary) + width(&note) + 21 <= w
        {
            title += &format!("  {summary}");
        }
        v.section(c, 0, y, w, &title, &format!("{name}   {note}"));
        let half = (h - 3) / 2;
        let rail = y + 1 + half;
        self.rail.set((x, n, y + 1, 2 * half + 1));
        c.put(2, y + 1, "CPU", p.muted);
        c.put(2, rail + 1, "Net", p.muted);

        let (each, first) = Self::steps(end, span, 2 * n);
        let at = |i: usize, all| {
            let start = |i: i64| (i as f64 * each).ceil() as i64;
            let i = first + i as i64;
            let v = Self::value(all, (start(i), start(i + 1)), 2. * each, latest);
            v.map_or(0., |v: f64| v.max(1e-3)) // nothing sent is a thin line, not a hole
        };
        let seen = |all: &Readings, least| {
            let all = all.range(from..=until).map(|r| *r.1);
            all.fold(least, f64::max)
        };
        let (cpu, net) = (seen(&self.cpu, 20.), seen(&self.net, 1024.));
        let cpu = v.tween("strip cpu", cpu, 0.4, cpu);
        let net = v.tween("strip net", net, 0.4, net);
        v.paint(
            c,
            (x, y + 1, n, half),
            |i| at(i, &self.cpu),
            cpu,
            &|l| p.heat(l / 100.),
            false,
            true,
        );
        v.paint(
            c,
            (x, rail + 1, n, half),
            |i| at(i, &self.net),
            net,
            &|_| p.rx,
            true,
            true,
        );

        c.put(x, rail, &"─".repeat(n), p.faint);
        let tone = |loud: u8| [p.ok, p.err, p.warn, p.err][loud as usize];
        for &(lo, hi, loud, _) in self.marks.iter().chain(&self.peaks) {
            if hi < from || lo > until {
                continue;
            }
            let (a, z) = (self.column(lo as f64), self.column(hi as f64));
            c.bold(a, rail, &"━".repeat(z - a + 1), tone(loud));
            if loud >= 2 || a == z {
                c.bold(z, rail, "●", tone(loud));
            }
        }
        let col = self.column(head);
        if past {
            for yy in (y + 1..rail).chain(rail + 1..=rail + half) {
                c.put(col, yy, "│", p.accent);
            }
        }
        // On a moment that matters the cursor lets it shine through.
        let here = || {
            let near = |m: &&Mark| m.1.abs_diff(self.head) <= TOGETHER as u64;
            let peak = self.peaks.iter().filter(|m| m.1 == self.head);
            self.marks.iter().filter(near).chain(peak)
        };
        // Only at the very moment: seconds before it, it had not happened yet.
        let exact = here().filter(|m| past && m.1 == self.head);
        let first = exact.max_by_key(|m| m.2);
        match first {
            Some(m) => c.bold(col, rail, "●", tone(m.2)),
            None => c.bold(col, rail, "┃", if past { p.accent } else { p.ok }),
        };

        // Below the cursor: what that is.
        let below = y + h - 1;
        let mut taken = 0..0;
        if let Some(m) = first {
            let more = match here().count() - 1 {
                0 => String::new(),
                more => format!(" +{more}"),
            };
            let what = clip(&m.3, n - 2 - width(&more));
            let wide = 2 + width(&what) + width(&more);
            let at = col.saturating_sub(wide / 2).clamp(x, w - wide);
            c.bold(at, below, "●", tone(m.2));
            let to = c.put(at + 2, below, &what, p.text);
            c.put(to, below, &more, p.muted);
            taken = at.saturating_sub(2)..at + wide + 2;
        }
        // Short stretches need no date, long ones no seconds.
        let stamp = |t: i64| {
            let full = timestamp(t.max(1));
            match full.split_once(' ') {
                Some((_, time)) if span < 86400. => time.into(),
                _ => full[..16].to_string(),
            }
        };
        let (first, mid) = (stamp(from), stamp((end - span / 2.) as i64));
        let last = if past { stamp(until) } else { "now".into() };
        for (at, text, tone) in [
            (x, &first, p.muted),
            (x + (n - width(&mid)) / 2, &mid, p.faint),
            (w - width(&last), &last, p.muted),
        ] {
            if at >= taken.end || at + width(text) <= taken.start {
                c.put(at, below, text, tone);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Key::*;

    fn update(at: i64) -> Update {
        Update {
            snapshot: Snapshot {
                at,
                ..Snapshot::default()
            },
            events: vec![],
            persistent: false,
            cfg: Settings::default(),
        }
    }

    /// An app that has seen some samples itself and finds others on disk.
    fn app(name: &str, saved: &[i64], session: &[i64]) -> (App, PathBuf) {
        let dir = format!("overtop-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        std::fs::create_dir(&dir).unwrap();
        let mut db = Store::open(&dir.join("db"), true).unwrap();
        for &at in saved {
            let s = update(at).snapshot;
            db.save(&s, &[], &Settings::default()).unwrap();
        }
        let mut a = App::new(update(session[0]), 0.);
        a.saved = Some(dir.join("db"));
        for &at in &session[1..] {
            a.accept(update(at));
        }
        (a, dir)
    }

    #[test]
    fn every_key_moves_the_page_through_saved_and_session_samples() {
        let (mut a, dir) = app("strip", &[100, 110, 900, 1_100], &[200, 1_000, 1_200]);
        a.handle(Char('t')).unwrap();
        for (key, at) in [
            (Left, 1_100),
            (Left, 1_000),
            (Left, 900),
            (Left, 200),
            (Char('b'), 100),
            (Char('0'), 100),
            (Right, 110),
            (Char('w'), 200),
            (Right, 900),
        ] {
            a.handle(key).unwrap();
            a.arrive().unwrap();
            assert_eq!(a.update.snapshot.at, at, "{key:?}");
            assert!(a.mode == Mode::Past && a.timeline.is_some());
        }
        a.accept(update(1_300)); // the present goes on behind it
        assert_eq!(a.update.snapshot.at, 900);
        a.handle(Char('$')).unwrap();
        assert!(a.mode == Mode::Live && a.update.snapshot.at == 1_300);
        a.handle(Left).unwrap();
        a.handle(Right).unwrap(); // past the last sample lies the present
        assert!(a.mode == Mode::Live && a.timeline.is_some());
        a.handle(Left).unwrap();
        a.handle(Esc).unwrap();
        assert!(a.mode == Mode::Live && a.timeline.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_strip_is_docked_shows_marks_and_can_be_clicked() {
        let (mut a, dir) = app("click", &[1_000, 1_100, 1_200], &[1_290]);
        let e = Event {
            resource: "Microphone".into(),
            app: "Call".into(),
            action: "stopped".into(),
            observed_since: Some(1_050),
            ..Event::new(1_150, "privacy", "stopped", "Microphone")
        };
        a.update.events = vec![e, Event::new(1_060, "detection", "found", "quiet")];
        a.handle(Char('t')).unwrap();
        for (w, h) in [(80, 24), (150, 42)] {
            for _ in 0..3 {
                a.view.tick += 1.;
                a.render(w, h);
            }
            let text = a.render(w, h).plain();
            for part in ["Apps", "Timeline", "CPU", "┃", "━━━", "now"] {
                assert!(text.contains(part), "{part}\n{text}");
            }
            let t = a.timeline.as_ref().unwrap();
            assert_eq!(t.marks.len(), 1);
            let (x, n, y, _) = t.rail.get();
            let (from, span) = (t.end - SPANS[t.span].0, SPANS[t.span].0);
            let col = x + ((1_110 - from) * (n as i64 - 1) / span) as usize;
            a.handle(Click(col, y)).unwrap();
            a.arrive().unwrap();
            assert_eq!(a.update.snapshot.at, 1_100);
            assert!(a.render(w, h).plain().contains("3m 10s back"));
            a.handle(Char('$')).unwrap();
        }
        for key in [Char('-'), Char('-'), Char('+')] {
            let was = a.timeline.as_ref().unwrap().span;
            a.handle(key).unwrap();
            assert_ne!(a.timeline.as_ref().unwrap().span, was);
            a.render(80, 24);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_readings_arrive_while_the_strip_is_open() {
        let times: Vec<i64> = (0..30).map(|i| 1_000 + 10 * i).collect();
        let (mut a, dir) = app("feed", &times, &[1_300]);
        a.handle(Char('t')).unwrap();
        for _ in 0..200 {
            a.render(150, 42);
            if a.timeline.as_ref().unwrap().net.len() > 25 {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(a.timeline.as_ref().unwrap().net.len() > 25);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn red_navigation_and_traffic_use_actual_peak_times_after_thinning() {
        let (mut a, dir) = app("kept-peaks", &[], &[800_000]);
        let mut db = Store::open(&dir.join("db"), true).unwrap();
        for (at, cpu, net) in [
            (900, 5., 100),
            (962, 95., 200),
            (964, 20., 9000),
            (799_000, 3., 1),
        ] {
            let mut s = update(at).snapshot;
            s.hardware.cpu = Some(cpu);
            s.interfaces.push(Interface {
                name: "test0".into(),
                rx_bps: Some(net),
                ..Default::default()
            });
            db.save(&s, &[], &Settings::default()).unwrap();
        }
        a.handle(Char('t')).unwrap();
        a.handle(Char('h')).unwrap();
        a.arrive().unwrap();
        let t = a.timeline.as_ref().unwrap();
        assert_eq!(t.head, 962);
        assert_eq!(t.net.get(&964), Some(&9000.));
        assert_eq!(a.update.snapshot.at, 900);
        assert_eq!(a.update.snapshot.hardware.cpu, Some(5.));
        let screen = rest(&mut a);
        assert!(screen.contains("min/mean/max  CPU 5/40/95%"), "{screen}");
        assert!(screen.contains("CPU 95%"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_gap_without_samples_is_not_drawn_as_a_line() {
        let readings = [(1_000, 10.), (1_010, 20.), (1_500, 30.)];
        let readings = readings.into();
        let cpu = |lo| Timeline::value(&readings, (lo, lo + 1), 2., 1_500);
        assert_eq!(cpu(1_005), Some(15.));
        assert_eq!((cpu(1_200), cpu(900)), (None, None));
    }

    #[test]
    fn recorded_time_has_no_holes_at_any_zoom_or_moment() {
        let (mut a, dir) = app("holes", &[], &[100_000]);
        let mut db = Store::open(&dir.join("db"), true).unwrap();
        for at in (86_000..100_000).step_by(10) {
            let mut s = update(at).snapshot;
            s.hardware.cpu = Some(if at % 70 == 0 { 60. } else { 4. });
            db.save(&s, &[], &Settings::default()).unwrap();
        }
        a.update.snapshot.hardware.cpu = Some(4.);
        a.frames[0].hardware.cpu = Some(4.);
        a.handle(Char('t')).unwrap();
        for (w, h) in [(80, 24), (151, 42), (230, 60)] {
            for (span, (secs, name)) in SPANS.iter().enumerate().take(5) {
                a.timeline.as_mut().unwrap().span = span;
                for later in 1..4 {
                    let mut next = update(a.latest() + 1);
                    next.snapshot.hardware.cpu = Some(4.);
                    a.accept(next);
                    for _ in 0..2 {
                        a.view.tick += 1.;
                        a.render(w, h);
                    }
                    while a.timeline.as_ref().unwrap().feed.is_some() {
                        thread::sleep(std::time::Duration::from_millis(2));
                        a.render(w, h);
                    }
                    let text = a.render(w, h).plain();
                    let t = a.timeline.as_ref().unwrap();
                    let (x, n, top, tall) = t.rail.get();
                    let first = (86_100 - (t.end - secs)).max(0) * n as i64 / secs + 2;
                    for y in [top + tall / 2 - 1, top + tall / 2 + 1] {
                        let line: Vec<_> = text.lines().nth(y).unwrap().chars().collect();
                        let seen = &line[x + first as usize..x + n - 1];
                        let full = seen.iter().all(|c| *c != ' ');
                        assert!(full, "{w}x{h} {} +{later}\n{text}", name);
                    }
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Draw until nothing glides any more.
    fn rest(a: &mut App) -> String {
        for _ in 0..3 {
            a.view.tick += 1.;
            a.render(150, 42);
        }
        a.render(150, 42).plain()
    }

    #[test]
    fn arrows_take_one_sample_and_a_held_one_gets_faster() {
        let times: Vec<i64> = (0..4_000).map(|i| 100_000 + 10 * i).collect();
        let last = 100_000 + 10 * 4_000;
        let (mut a, dir) = app("pace", &times, &[last]);
        a.handle(Char('t')).unwrap();
        rest(&mut a);
        let head = |a: &App| a.timeline.as_ref().unwrap().head;
        assert_eq!(SPANS[a.timeline.as_ref().unwrap().span].1, "12h");
        for i in 1..5 {
            a.handle(Left).unwrap();
            rest(&mut a); // a second passes, so it is not held
            assert_eq!((head(&a), a.update.snapshot.at), (last - 10 * i, head(&a)));
        }
        // Held: many keys, and the page is read only once, when it is drawn.
        let (was, shown) = (head(&a), a.update.snapshot.at);
        for _ in 0..60 {
            a.view.tick += 0.03;
            a.handle(Left).unwrap();
        }
        assert_eq!(a.update.snapshot.at, shown);
        assert!(was - head(&a) > 1_500, "{}", was - head(&a));
        rest(&mut a);
        assert_eq!(a.update.snapshot.at, head(&a));
        // Zooming leaves the cursor where it is.
        for _ in 0..3 {
            a.handle(Char('b')).unwrap();
        }
        rest(&mut a);
        let col = |a: &App| a.timeline.as_ref().unwrap().column(head(a) as f64);
        let was = col(&a);
        for key in [Char('+'), Char('+'), Char('-')] {
            a.handle(key).unwrap();
            rest(&mut a);
            assert!(was.abs_diff(col(&a)) <= 1, "{key:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn h_and_l_stop_exactly_on_red_and_on_privacy_changes() {
        let (mut a, dir) = app("red", &[], &[140_000, 140_002]);
        let mut db = Store::open(&dir.join("db"), true).unwrap();
        for at in (100_000..140_000).step_by(10) {
            let mut s = update(at).snapshot;
            s.hardware.cpu = Some(match at {
                // One build with a short pause in it, hottest in the middle of nowhere.
                110_010 => 97.,
                110_000..110_050 | 110_080..110_120 => 90.,
                130_000 => 85.,
                _ => 5.,
            });
            let mut events = vec![];
            if at == 120_000 {
                let title = "Call · Camera started";
                events.push(Event::new(at, "privacy", "started", title));
            }
            if at == 125_000 {
                let warning = Event::new(at, "detection", "anomaly", "only yellow");
                events.push(Event {
                    level: "warning".into(),
                    ..warning
                });
            }
            db.save(&s, &events, &Settings::default()).unwrap();
        }
        a.handle(Char('t')).unwrap(); // at once, before anything was drawn or read
        for (key, at, text) in [
            ('h', 130_000, "● CPU 85%"),
            ('h', 120_000, "● Call · Camera started"),
            ('h', 110_010, "● CPU 97%"),
            ('h', 110_010, "Nothing red"),
            ('l', 120_000, "● Call · Camera started"),
            ('l', 130_000, "● CPU 85%"),
        ] {
            a.handle(Char(key)).unwrap();
            a.arrive().unwrap();
            assert_eq!(a.update.snapshot.at, at, "{key}");
            let message = a.message.clone();
            for _ in 0..200 {
                a.render(150, 42);
                if a.timeline.as_ref().unwrap().feed.is_none() {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
            let seen = rest(&mut a);
            assert!(
                seen.contains(text) || message.contains(text),
                "{text}\n{seen}"
            );
        }
        a.handle(Left).unwrap(); // just before, nothing is red yet
        let seen = rest(&mut a);
        assert_eq!(a.update.snapshot.at, 129_990);
        assert!(!seen.contains("CPU 85%"), "{seen}");
        a.handle(Char('l')).unwrap();
        a.handle(Char('l')).unwrap();
        assert!(a.mode == Mode::Live);

        // A spike of this session stays reachable once it was saved and has left the session.
        let mut hot = update(140_004);
        hot.snapshot.hardware.cpu = Some(99.);
        db.save(
            &hot.snapshot,
            &[Event::new(140_004, "privacy", "x", "x")],
            &hot.cfg,
        )
        .unwrap();
        a.accept(hot);
        a.render(150, 42);
        for at in (140_006..140_400).step_by(2) {
            a.accept(update(at));
            a.render(150, 42);
        }
        assert!(a.frames[0].at > 140_004);
        a.handle(Char('h')).unwrap();
        a.arrive().unwrap();
        assert_eq!(a.update.snapshot.at, 140_004);
        assert_eq!(a.update.snapshot.hardware.cpu, Some(99.));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changes_are_found_by_key_and_mouse_however_long_ago() {
        let (mut a, dir) = app("change", &[], &[900_000]);
        let mut db = Store::open(&dir.join("db"), true).unwrap();
        let event = |at, action: &str, app: &str, resource: &str| Event {
            resource: resource.into(),
            app: app.into(),
            action: action.into(),
            ..Event::new(
                at,
                "privacy",
                action,
                format!("{app} · {resource} {action}"),
            )
        };
        let mut warning = Event::new(899_600, "detection", "found", "CPU");
        warning.level = "warning".into();
        for (at, e) in [
            (100_000, event(100_000, "started", "Call", "Microphone")),
            (500_000, event(500_000, "started", "Call", "Camera")),
            (500_003, event(500_003, "started", "Chat", "Microphone")),
            (899_000, event(899_000, "stopped", "Call", "Camera")),
            (899_500, Event::new(899_500, "network", "opened", "noise")),
            (899_600, warning),
        ] {
            let s = update(at).snapshot;
            db.save(&s, &[e], &Settings::default()).unwrap();
        }
        a.handle(Char('t')).unwrap();
        rest(&mut a);
        for (key, at, text) in [
            ('p', 899_000, "Call · Camera stopped"),
            // Its own sample was thinned out since, so the page shows the one beside it.
            ('p', 500_000, "Chat · Microphone started +1"),
            ('p', 100_000, "Call · Microphone started"),
            ('p', 100_000, "No privacy change before this"),
            ('n', 500_000, "Call · Camera started +1"),
            ('n', 899_000, "Call · Camera stopped"),
        ] {
            a.handle(Char(key)).unwrap();
            for _ in 0..200 {
                a.render(150, 42);
                if a.timeline.as_ref().unwrap().feed.is_none() {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
            a.arrive().unwrap();
            assert_eq!(a.update.snapshot.at, at, "{key}");
            let message = a.message.clone();
            let seen = rest(&mut a);
            assert!(seen.contains(text) || message == text, "{text}\n{seen}");
        }
        // Close is enough for a click, and from there the mouse drags freely.
        for _ in 0..2 {
            a.handle(Char('-')).unwrap(); // a week
        }
        rest(&mut a);
        let t = a.timeline.as_ref().unwrap();
        let (x, y) = (t.column(899_000.), t.rail.get().2);
        a.handle(Click(x - 1, y)).unwrap();
        assert_eq!(a.timeline.as_ref().unwrap().head, 899_000);
        a.handle(Drag(0, 0)).unwrap();
        a.render(150, 42);
        assert_eq!(a.update.snapshot.at, 100_000);
        a.handle(ScrollDown(40, y)).unwrap();
        a.render(150, 42);
        assert_eq!(a.update.snapshot.at, 500_000);
        a.handle(Drag(0, y)).unwrap(); // not held any more
        assert_eq!(a.timeline.as_ref().unwrap().head, 500_000);
        a.handle(Char('n')).unwrap();
        a.handle(Char('n')).unwrap();
        assert!(a.mode == Mode::Live);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
