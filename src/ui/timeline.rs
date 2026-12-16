//! Scrub timestamps only. The live ring keeps rolling; Enter rechecks the exact sample.
use super::*;
use crate::terminal::width;
use render::{frame, line};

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

pub(super) struct Timeline {
    samples: Samples,
    first: i64,
    last: i64,
    at: i64,
    title: String,
    rail: Option<(usize, usize, usize)>,
}

impl App {
    fn samples(&self) -> Result<Samples, String> {
        let path = config::db_path();
        let db = if path.try_exists().map_err(|e| e.to_string())? {
            Some(Store::open(&path, false)?)
        } else {
            None
        };
        Ok(Samples {
            db,
            session: self.frames.iter().map(|s| s.at).collect(),
        })
    }

    pub(super) fn step(&mut self, forward: bool) -> Result<(), String> {
        let at = self.update.snapshot.at;
        let samples = self.samples()?;
        let target = if forward {
            samples
                .edge(at.saturating_add(1), i64::MAX, false)?
                .ok_or("At most recent sample · L returns to live")?
        } else {
            samples
                .edge(0, at.saturating_sub(1), true)?
                .ok_or("At oldest available sample")?
        };
        self.jump_exact(target, samples.db.as_ref())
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

    pub(super) fn open_timeline(&mut self) -> Result<(), String> {
        let samples = self.samples()?;
        let event = self.current().and_then(|row| row.at);
        self.timeline = Some(Timeline::new(samples, self.update.snapshot.at, event)?);
        Ok(())
    }

    pub(super) fn timeline_key(&mut self, key: Key) -> Result<(), String> {
        let Some(mut timeline) = self.timeline.take() else {
            return Ok(());
        };
        match key {
            Key::Esc => (),
            Key::Char('L') => self.back_live(),
            Key::Enter => return self.jump_exact(timeline.at, timeline.samples.db.as_ref()),
            _ => {
                timeline.seek(key)?;
                self.timeline = Some(timeline);
            }
        }
        Ok(())
    }
}

impl Timeline {
    fn new(samples: Samples, current: i64, event: Option<i64>) -> Result<Self, String> {
        // Fix the scale at open so the cursor doesn't drift during live updates.
        let empty = "No samples available yet";
        let first = samples.edge(0, i64::MAX, false)?.ok_or(empty)?;
        let last = samples.edge(first, i64::MAX, true)?.ok_or(empty)?;
        let target = event.unwrap_or(current);
        let at = samples
            .edge(first, target.min(last), true)?
            .unwrap_or(first);
        let title = match event {
            Some(t) if t < first => "TIMELINE  /  Event predates history".into(),
            Some(t) if t > at => format!("TIMELINE  /  {} before event", age(t - at)),
            Some(_) => "TIMELINE  /  Selected event".into(),
            None if current != at => "TIMELINE  /  View no longer available".into(),
            None => "TIMELINE".into(),
        };
        Ok(Self {
            samples,
            first,
            last,
            at,
            title,
            rail: None,
        })
    }

    fn seek(&mut self, key: Key) -> Result<(), String> {
        use Key::*;
        let span = self.last - self.first;
        let page = (span / 10).max(1);
        let at = match key {
            Left | ScrollUp if self.at > self.first => {
                self.samples.edge(self.first, self.at - 1, true)?
            }
            Right | ScrollDown if self.at < self.last => {
                self.samples.edge(self.at + 1, self.last, false)?
            }
            // Exclude the cursor itself so a page step always crosses a sparse gap.
            PageUp if self.at > self.first => {
                self.samples
                    .nearest(self.first, (self.at - page).max(self.first), self.at - 1)?
            }
            PageDown if self.at < self.last => self.samples.nearest(
                self.at + 1,
                self.at.saturating_add(page).min(self.last),
                self.last,
            )?,
            Home => Some(self.first),
            End => Some(self.last),
            Click(x, y) => {
                let Some((left, right, row)) = self.rail else {
                    return Ok(());
                };
                if y != row || !(left..=right).contains(&x) {
                    return Ok(());
                }
                let target = self.first + scale((x - left) as i64, (right - left) as i64, span);
                self.samples.nearest(self.first, target, self.last)?
            }
            _ => None,
        };
        if let Some(at) = at
            && at != self.at
        {
            self.at = at;
            self.title = "TIMELINE".into();
        }
        Ok(())
    }

    pub(super) fn draw(&mut self, c: &mut Canvas, w: usize, h: usize) {
        self.rail = None;
        if w < 52 || h < 13 {
            return;
        }
        let outer = (w - 2).min(78);
        let left = (w - outer) / 2;
        let top = (h - 8) / 2;
        let x = left + 3;
        let n = outer - 6;
        c.dim();
        let blank = " ".repeat(outer + 2);
        for y in top..top + 8 {
            c.put(left - 1, y, &blank, Normal);
        }
        frame(c, left, top, outer, 8, &self.title);
        let stamp = |at| {
            if at == 0 {
                "1970-01-01 00:00:00 UTC".into()
            } else {
                timestamp(at)
            }
        };
        let position = if self.first == self.last {
            "Only sample".into()
        } else if self.at == self.last {
            "Latest".into()
        } else if self.at == self.first {
            "Oldest".into()
        } else {
            format!("{} back", age(self.last - self.at))
        };
        line(
            c,
            x,
            top + 1,
            n - width(&position) - 1,
            &stamp(self.at),
            Accent,
        );
        c.put(x + n - width(&position), top + 1, &position, Bold);

        let y = top + 2;
        if self.first == self.last {
            c.put(x + n / 2, y, "◆", Accent);
            let hint = "Reopen the timeline as samples arrive.";
            c.put(x + (n - width(hint)) / 2, y + 1, hint, Dim);
        } else {
            let cursor =
                scale(self.at - self.first, self.last - self.first, (n - 1) as i64) as usize;
            self.rail = Some((x, x + n - 1, y));
            c.put(x, y, &"━".repeat(cursor), Accent);
            c.put(x + cursor, y, "◆", Warn);
            c.put(x + cursor + 1, y, &"─".repeat(n - cursor - 1), Dim);
            let first = stamp(self.first);
            let last = stamp(self.last);
            let right = last.trim_end_matches(" UTC");
            line(c, x, y + 1, n / 2 - 1, first.trim_end_matches(" UTC"), Dim);
            c.put(x + n - width(right), y + 1, right, Dim);
        }
        let mut keys = |row, keys: &[(&str, &str)]| {
            let used: usize = keys.iter().map(|(k, v)| width(k) + 1 + width(v)).sum();
            let mut col = x;
            for (i, &(k, v)) in keys.iter().enumerate() {
                let start = col + (n - used) * i / (keys.len() - 1);
                c.put(start, row, k, Accent);
                c.put(start + width(k) + 1, row, v, Normal);
                col += width(k) + 1 + width(v);
            }
        };
        if self.first == self.last {
            keys(
                top + 5,
                &[("Enter", "View"), ("Esc", "Cancel"), ("L", "Live")],
            );
            return;
        }
        keys(
            top + 5,
            &[
                ("←→/wheel", "Step"),
                ("PgUp/Dn", "~10%"),
                ("Home/End", "Limits"),
            ],
        );
        keys(
            top + 6,
            &[
                ("Click", "Seek"),
                ("Enter", "View"),
                ("Esc", "Cancel"),
                ("L", "Live"),
            ],
        );
    }
}

// Round to the nearest column or second without overflowing on wide timestamp ranges.
fn scale(value: i64, span: i64, to: i64) -> i64 {
    ((value as i128 * to as i128 + span as i128 / 2) / span as i128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use Key::*;

    fn samples(times: &[i64]) -> Samples {
        Samples {
            db: None,
            session: times.to_vec(),
        }
    }

    #[test]
    fn saved_and_session_samples_interleave_without_duplicate_stops() {
        let dir = std::env::temp_dir().join(format!("overtop-timeline-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut db = Store::open(&dir.join("db"), true).unwrap();
        for at in [100, 110, 900, 1_100] {
            db.save(
                &Snapshot {
                    at,
                    ..Snapshot::default()
                },
                &[],
                &Settings::default(),
            )
            .unwrap();
        }
        let mut times = samples(&[110, 1_000, 200]);
        times.db = Some(db);
        let mut t = Timeline::new(times, 1_100, Some(899)).unwrap();
        assert_eq!(t.at, 200);
        assert!(t.title.contains("before event"));
        for (key, at) in [
            (ScrollUp, 110),
            (Left, 100),
            (Left, 100),
            (PageDown, 200),
            (PageDown, 900),
            (PageUp, 200),
            (Right, 900),
            (ScrollDown, 1_000),
            (End, 1_100),
            (Right, 1_100),
            (Home, 100),
        ] {
            t.seek(key).unwrap();
            assert_eq!(t.at, at, "{key:?}");
        }
        drop(t);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rail_snaps_to_real_times_at_each_size() {
        let mut t = Timeline::new(samples(&[100, 101, 102, 602, 1_100]), 1_100, None).unwrap();
        for (w, h) in [(52, 13), (112, 30)] {
            let mut c = Canvas::new(w, h);
            c.put(0, 0, "Dashboard", Normal);
            t.draw(&mut c, w, h);
            let text = c.plain();
            for item in [
                "Dashboard",
                "TIMELINE",
                "◆",
                "UTC",
                "Enter View",
                "Esc Cancel",
                "L Live",
            ] {
                assert!(text.contains(item), "{text}");
            }
            let (left, right, row) = t.rail.unwrap();
            for (x, y, at) in [
                (left, row, 100),
                (right, row + 1, 100),
                ((left + right) / 2, row, 602),
                (left - 1, row, 602),
                (right, row, 1_100),
            ] {
                t.seek(Click(x, y)).unwrap();
                assert_eq!(t.at, at);
            }
        }
        t.draw(&mut Canvas::new(0, 0), 0, 0);
        assert!(t.rail.is_none());
    }

    #[test]
    fn empty_and_single_sample_have_no_scrubbable_range() {
        assert!(Timeline::new(samples(&[]), 0, None).is_err());
        let mut t = Timeline::new(samples(&[0]), 0, Some(-1)).unwrap();
        let mut c = Canvas::new(52, 13);
        t.draw(&mut c, 52, 13);
        assert!(c.plain().contains("Only sample"));
        assert!(c.plain().contains("1970-01-01 00:00:00 UTC"));
        assert!(c.plain().contains("Event predates history"));
        for key in [Left, PageUp, Right, PageDown, Click(10, 4)] {
            t.seek(key).unwrap();
            assert_eq!(t.at, 0);
        }
    }

    #[test]
    fn scrub_is_preliminary_until_enter_and_live_rejoins_pending_updates() {
        let update = |at| Update {
            snapshot: Snapshot {
                at,
                ..Snapshot::default()
            },
            events: vec![],
            persistent: false,
            cfg: Settings::default(),
        };
        let mut a = App::new(update(100));
        a.accept(update(200));
        let timeline = || Some(Timeline::new(samples(&[100, 200]), 200, None).unwrap());
        a.timeline = timeline();
        for key in [Left, Char('!'), Char('9'), Esc] {
            a.timeline_key(key).unwrap();
            assert_eq!(a.update.snapshot.at, 200);
            assert!(a.mode == Mode::Live && a.prompt.is_none());
        }
        assert!(a.timeline.is_none());
        a.timeline = timeline();
        a.timeline_key(Left).unwrap();
        a.accept(update(300));
        a.timeline_key(Enter).unwrap();
        assert_eq!(a.update.snapshot.at, 100);
        assert!(a.mode == Mode::Past && a.timeline.is_none());
        a.timeline = timeline();
        a.timeline_key(Char('L')).unwrap();
        assert_eq!(a.update.snapshot.at, 300);
        assert!(a.mode == Mode::Live && a.timeline.is_none());
    }
}
