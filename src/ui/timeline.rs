//! A strip of time below the page. Moving along it moves everything above to that moment.
use super::{
    view::View,
    world::{calm, physical},
    *,
};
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

/// When something worth a colour happened: from, until, and how loud it is.
type Mark = (i64, i64, u8);

fn mark(e: &Event) -> Option<Mark> {
    match e.kind.as_str() {
        "privacy" if !calm(&e.resource, &e.app) => {
            let from = e.observed_since.filter(|_| e.action == "stopped");
            let loud = u8::from(e.resource == "Input");
            Some((from.unwrap_or(e.at), e.at, loud))
        }
        "detection" => match e.level.as_str() {
            "warning" => Some((e.at, e.at, 2)),
            "critical" => Some((e.at, e.at, 3)),
            _ => None,
        },
        _ => None,
    }
}

/// The load of one sample: processor in percent, traffic in bytes per second.
type Reading = (f64, f64);

fn reading(s: &Snapshot) -> Reading {
    let net = |up| total_net(s, up, physical).unwrap_or(0) as f64;
    (s.hardware.cpu.unwrap_or(0.), net(false) + net(true))
}

enum Found {
    Sample(i64, Reading),
    Marks(Vec<Mark>),
}

pub(super) struct Timeline {
    span: usize,
    end: i64,
    readings: BTreeMap<i64, Reading>,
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
        let mut timeline = Timeline {
            span,
            end: self.latest(),
            readings: self.frames.iter().map(|s| (s.at, reading(s))).collect(),
            marks: BTreeSet::new(),
            feed: None,
            asked: (0, 0, 0),
            rail: Cell::default(),
        };
        timeline.hear(&self.update.events);
        self.timeline = Some(timeline);
        Ok(())
    }

    /// The strip takes the keys that move through time. All others still belong to the page.
    pub(super) fn timeline_key(&mut self, key: Key) -> Result<bool, String> {
        let Some(t) = &mut self.timeline else {
            return Ok(false);
        };
        let (span, at) = (SPANS[t.span].0, self.update.snapshot.at);
        match key {
            Key::Left | Key::Char('h') => self.step(false)?,
            Key::Right | Key::Char('l') if self.mode == Mode::Live => (),
            Key::Right | Key::Char('l') => self.step(true)?,
            Key::Char('b') => self.seek(at - span / 10)?,
            Key::Char('w') if self.mode == Mode::Live => (),
            Key::Char('w') => self.seek(at + span / 10)?,
            Key::Char('0') => self.seek(0)?,
            Key::Char('$') => self.back_live(),
            Key::Char('+' | '=') => t.zoom(t.span.saturating_sub(1), at),
            Key::Char('-') => t.zoom((t.span + 1).min(SPANS.len() - 1), at),
            Key::Esc if self.dialog.is_none() => {
                self.folding = self.timeline.take();
                if self.mode != Mode::Live {
                    self.back_live();
                }
            }
            Key::Click(x, y) => {
                let (left, wide, top, tall) = t.rail.get();
                if !(top..top + tall).contains(&y) {
                    return Ok(false);
                }
                let part = x.saturating_sub(left).min(wide.saturating_sub(1)) as i64;
                let to = t.end - span + part * span / (wide.max(2) as i64 - 1);
                self.seek(to)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// To the sample closest to a time, but always past the current one in that direction.
    fn seek(&mut self, to: i64) -> Result<(), String> {
        let at = self.update.snapshot.at;
        let samples = self.samples()?;
        let found = if to < at {
            samples.nearest(0, to.max(0), at.saturating_sub(1))?
        } else if to > at {
            samples.nearest(at.saturating_add(1), to, i64::MAX)?
        } else {
            None
        };
        match found {
            Some(at) if at >= self.latest() => self.back_live(),
            Some(at) => self.jump_exact(at, samples.db.as_ref())?,
            None if to > at => self.back_live(),
            None => (),
        }
        Ok(())
    }

    /// Bring the strip up to date before it is drawn.
    pub(super) fn wind(&mut self, w: usize) {
        let (latest, at) = (self.latest(), self.update.snapshot.at);
        let live = self.mode == Mode::Live;
        let newest = self.frames.back().map(|s| (s.at, reading(s)));
        let Some(t) = &mut self.timeline else {
            return;
        };
        t.readings.extend(newest);
        t.follow(at, latest, live);
        t.load(self.saved.as_ref(), w.saturating_sub(GUTTER));
        while let Some(feed) = &t.feed {
            match feed.try_recv() {
                Ok(Found::Sample(at, r)) => {
                    t.readings.insert(at, r);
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
    pub(super) fn hear(&mut self, events: &[Event]) {
        self.marks.extend(events.iter().filter_map(mark));
    }

    /// Keep the moment on screen inside the window.
    fn follow(&mut self, at: i64, latest: i64, live: bool) {
        let span = SPANS[self.span].0;
        if live {
            self.end = latest;
        } else if at > self.end {
            self.end = (at + span / 4).min(latest);
        } else if at < self.end - span {
            self.end = at + span * 3 / 4;
        }
        self.end = self.end.min(latest); // there is nothing to see in the future
    }

    fn zoom(&mut self, span: usize, at: i64) {
        self.span = span;
        self.end = at + SPANS[span].0 / 2;
    }

    /// Seconds in one of `n` equal steps, and the number of the first step on the strip. Steps
    /// are counted from a fixed point, so a reading never wanders from one to the next.
    fn steps(&self, n: usize) -> (f64, i64) {
        let each = SPANS[self.span].0 as f64 / n.max(1) as f64;
        (each, (self.end as f64 / each).floor() as i64 + 1 - n as i64)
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
        let (each, first) = self.steps(cols);
        let start = |i: i64| (i as f64 * each).ceil() as i64;
        let missing: Vec<_> = (first - 1..first + cols as i64)
            .rev()
            .map(|i| (start(i), start(i + 1) - 1))
            .filter(|&(lo, hi)| lo <= hi && self.readings.range(lo..=hi).next().is_none())
            .collect();
        let (send, feed) = mpsc::channel();
        self.feed = Some(feed);
        let (path, from, end) = (path.clone(), self.end - span, self.end);
        // It stops by itself as soon as nobody listens any more. One bad sample is only skipped.
        thread::spawn(move || -> Option<()> {
            let db = Store::open(&path, false).ok()?;
            for kind in ["privacy", "detection"] {
                let events = db.events(from, end, kind, "", 4000).unwrap_or_default();
                let marks = events.iter().filter_map(mark).collect();
                send.send(Found::Marks(marks)).ok()?;
            }
            for (lo, hi) in missing {
                let at = db.sample_time(lo, hi, false).ok().flatten();
                let found = at.and_then(|at| db.series(at, at, 1).ok()?.pop());
                if let Some(s) = found {
                    send.send(Found::Sample(s.at, reading(&s))).ok()?;
                }
            }
            Some(())
        });
    }

    /// The peak of a stretch of time, or the line between its neighbours. None if nobody was
    /// watching: then they are further apart than samples are kept, or than two columns, as
    /// only one sample is read for each.
    fn value(
        &self,
        (lo, hi): (i64, i64),
        column: f64,
        latest: i64,
        of: fn(&Reading) -> f64,
    ) -> Option<f64> {
        let peak = self.readings.range(lo..hi.max(lo + 1)).map(|r| of(r.1));
        if let Some(v) = peak.reduce(f64::max) {
            return Some(v);
        }
        let (a, v) = self.readings.range(..lo).next_back()?;
        let (b, z) = self.readings.range(lo..).next()?;
        let kept = if latest - lo < 7 * 86400 { 150 } else { 2000 };
        let apart = kept.max((2. * column).ceil() as i64);
        let part = (lo - a) as f64 / (b - a) as f64;
        (b - a <= apart).then(|| of(v) + (of(z) - of(v)) * part)
    }

    pub(super) fn tall(h: usize) -> usize {
        if h >= 34 { 8 } else { 6 }
    }

    pub(super) fn draw(
        &self,
        v: &View,
        c: &mut Canvas,
        (y, h): (usize, usize),
        past: Option<i64>,
        latest: i64,
    ) {
        let (p, w) = (palette(), c.w);
        let (span, name) = SPANS[self.span];
        let (from, x, n) = (self.end - span, GUTTER, w - GUTTER);
        let note = match past {
            Some(at) => format!("{} · {} back", timestamp(at), age(latest - at)),
            None => "live".into(),
        };
        v.section(c, 0, y, w, "Timeline", &format!("{name}   {note}"));
        let half = (h - 3) / 2;
        let rail = y + 1 + half;
        self.rail.set((x, n, y + 1, 2 * half + 1));
        c.put(2, y + 1, "CPU", p.muted);
        c.put(2, rail + 1, "Net", p.muted);

        let (each, first) = self.steps(2 * n);
        let at = |i: usize, of| {
            let start = |i: i64| (i as f64 * each).ceil() as i64;
            let i = first + i as i64;
            let v = self.value((start(i), start(i + 1)), 2. * each, latest, of);
            v.map_or(0., |v: f64| v.max(1e-3)) // nothing sent is a thin line, not a hole
        };
        let seen = || self.readings.range(from..=self.end).map(|r| r.1);
        let cpu = seen().map(|r| r.0).fold(20., f64::max);
        let net = seen().map(|r| r.1).fold(1024., f64::max);
        let cpu = v.tween("strip cpu", cpu, 0.4, cpu);
        let net = v.tween("strip net", net, 0.4, net);
        v.paint(
            c,
            (x, y + 1, n, half),
            |i| at(i, |r| r.0),
            cpu,
            &|l| p.heat(l / 100.),
            false,
            true,
        );
        v.paint(
            c,
            (x, rail + 1, n, half),
            |i| at(i, |r| r.1),
            net,
            &|_| p.rx,
            true,
            true,
        );

        let place = |t: i64| {
            let t = (t - from).clamp(0, span);
            x + (t as i128 * (n as i128 - 1) / span as i128) as usize
        };
        c.put(x, rail, &"─".repeat(n), p.faint);
        for &(lo, hi, loud) in &self.marks {
            if hi < from || lo > self.end {
                continue;
            }
            let tone = [p.ok, p.err, p.warn, p.err][loud as usize];
            let (a, z) = (place(lo), place(hi));
            c.bold(a, rail, &"━".repeat(z - a + 1), tone);
            if loud >= 2 {
                c.bold(z, rail, "●", tone);
            }
        }
        let col = place(past.unwrap_or(latest));
        if past.is_some() {
            for yy in (y + 1..rail).chain(rail + 1..=rail + half) {
                c.put(col, yy, "│", p.accent);
            }
        }
        let tone = if past.is_some() { p.accent } else { p.ok };
        c.bold(col, rail, "┃", tone);
        // Short stretches need no date, long ones no seconds.
        let stamp = |t: i64| {
            let full = timestamp(t.max(1));
            match full.split_once(' ') {
                Some((_, time)) if span < 86400 => time.into(),
                _ => full[..16].to_string(),
            }
        };
        let below = y + h - 1;
        c.put(x, below, &stamp(from), p.muted);
        let mid = stamp(self.end - span / 2);
        c.put(x + (n - width(&mid)) / 2, below, &mid, p.faint);
        c.right(
            w,
            below,
            &if past.is_none() {
                "now".into()
            } else {
                stamp(self.end)
            },
            p.muted,
        );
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
            (Char('h'), 1_100),
            (Left, 1_000),
            (Left, 900),
            (Left, 200),
            (Char('b'), 100),
            (Char('0'), 100),
            (Right, 110),
            (Char('w'), 200),
            (Char('l'), 900),
        ] {
            a.handle(key).unwrap();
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
            if a.timeline.as_ref().unwrap().readings.len() > 25 {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(a.timeline.as_ref().unwrap().readings.len() > 25);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_gap_without_samples_is_not_drawn_as_a_line() {
        let readings = [(1_000, (10., 0.)), (1_010, (20., 0.)), (1_500, (30., 0.))];
        let t = Timeline {
            span: 0,
            end: 1_500,
            readings: readings.into(),
            marks: BTreeSet::new(),
            feed: None,
            asked: (0, 0, 0),
            rail: Cell::default(),
        };
        let cpu = |lo| t.value((lo, lo + 1), 2., 1_500, |r| r.0);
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
}
