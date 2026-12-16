//! The live pages' eye: which row or box it rests on, how tables are sorted, and what moves.
use super::{motion::*, world::*, *};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ops::Deref,
};

pub(super) struct View {
    /// Seconds since launch. Motion runs on this clock, data on the one of its world.
    pub tick: f64,
    pub live: World,
    /// A frozen or past moment, shown instead of the live one.
    pub shown: Option<World>,
    pub page: usize,
    pub tab: usize,
    pub covered: bool, // by the list of keys
    pub pick: [String; 5],
    pub side: [String; 2],         // what the two halves of System explain
    pub open: [bool; 5],           // the details panel of each page
    pub unfolded: HashSet<String>, // apps that show their processes
    pub query: String,
    pub comet: Comet,
    pub tweens: RefCell<HashMap<String, Tween>>,
    pub moving: Cell<bool>,
    pub page_hits: RefCell<Vec<(usize, usize)>>,
    pub tab_hits: RefCell<Vec<(usize, usize)>>,
    pub row_hits: RefCell<Vec<(usize, usize, usize, String)>>, // x, width, y, what
    pub head_hits: RefCell<Vec<(usize, usize, char)>>,
    pub room: Cell<usize>,        // rows on screen
    pub top: [Cell<usize>; 9],    // first visible row of each page
    orders: [(char, bool); 2],    // per table: the column letter, and whether it is reversed
    kept: HashMap<String, usize>, // the order of rows, kept still while the cursor moves
    settle: f64,                  // until when
}
impl Deref for View {
    type Target = World;
    fn deref(&self) -> &World {
        self.shown.as_ref().unwrap_or(&self.live)
    }
}

pub(super) fn amount(n: f64) -> String {
    let mut x = n;
    for unit in ["B", "K", "M", "G"] {
        if x < 1000. {
            return if x >= 10. || unit == "B" {
                format!("{x:.0}{unit}")
            } else {
                format!("{x:.1}{unit}")
            };
        }
        x /= 1024.;
    }
    format!("{x:.1}T")
}

pub(super) fn title(source: &str) -> &str {
    match source {
        "/proc/*/fd" => "Open files",
        "Packet counters" => "Packets",
        s => s,
    }
}

/// Even cells that always reach both edges: (row, x, width). Full rows if possible,
/// otherwise rows that differ by one at most.
pub(super) fn grid(
    count: usize,
    most: usize,
    x: usize,
    n: usize,
    gap: usize,
) -> Vec<(usize, usize, usize)> {
    let most = most.clamp(1, count.max(1));
    let cols = (most.div_ceil(2)..=most)
        .rev()
        .find(|c| count.is_multiple_of(*c))
        .unwrap_or(most);
    let rows = count.div_ceil(cols);
    let mut out = vec![];
    for row in 0..rows {
        let k = count / rows + usize::from(row < count % rows);
        for i in 0..k {
            let (l, r) = (i * (n + gap) / k, (i + 1) * (n + gap) / k);
            out.push((row, x + l, r - l - gap));
        }
    }
    out
}

pub(super) fn span(secs: f64) -> String {
    let n = secs.max(0.) as u64;
    match n {
        0..60 => format!("{n}s"),
        60..3600 => format!("{}m", n / 60),
        3600..86400 => format!("{}h {}m", n / 3600, n / 60 % 60),
        _ => format!("{}d {}h", n / 86400, n / 3600 % 24),
    }
}

/// One row of the app table: an app, or below it one of its processes.
pub(super) struct Line<'a> {
    pub key: String,
    pub name: &'a String,
    pub app: &'a Program,
    pub process: Option<&'a Process>,
}
/// The app a row belongs to, and the process if the row is one.
pub(super) fn member(key: &str) -> (&str, Option<u32>) {
    match key.split_once('\u{1f}') {
        Some((app, pid)) => (app, pid.parse().ok()),
        None => (key, None),
    }
}

impl View {
    pub fn new() -> Self {
        Self {
            tick: 0.,
            live: World::default(),
            shown: None,
            page: 0,
            tab: 0,
            covered: false,
            pick: ["", "", "heat:CPU", "Microphone", ""].map(String::from),
            side: ["heat:CPU", "Hardware"].map(String::from),
            open: [false; 5],
            unfolded: HashSet::new(),
            query: String::new(),
            comet: Comet::default(),
            tweens: RefCell::default(),
            moving: Cell::new(false),
            page_hits: RefCell::default(),
            tab_hits: RefCell::default(),
            row_hits: RefCell::default(),
            head_hits: RefCell::default(),
            room: Cell::new(10),
            top: Default::default(),
            orders: [('C', false), ('A', false)],
            kept: HashMap::new(),
            settle: 0.,
        }
    }
    /// Start on something real: the busiest app, the first connection, a part that exists.
    pub fn settle_in(&mut self) {
        self.settle = 0.;
        for page in [0, 1] {
            let keys = self.rows_of(page);
            if !keys.contains(&self.pick[page]) {
                self.pick[page] = keys.into_iter().next().unwrap_or_default();
            }
        }
        let part = self.side[0].strip_prefix("heat:").unwrap_or("");
        if !self.parts.contains_key(part) {
            let first = self.parts.keys().next();
            let heat = first.map_or(String::new(), |n| format!("heat:{n}"));
            if self.pick[SYSTEM] == self.side[0] {
                let name = if heat.is_empty() {
                    &self.side[1]
                } else {
                    &heat
                };
                self.pick[SYSTEM] = name.clone();
            }
            self.side[0] = heat;
        }
    }

    pub fn matches(&self, parts: &[&str]) -> bool {
        self.query.is_empty()
            || parts
                .iter()
                .any(|p| p.to_lowercase().contains(&self.query.to_lowercase()))
    }

    pub fn app_rows(&self) -> Vec<(&String, &Program)> {
        let mut v: Vec<_> = self
            .apps
            .iter()
            .filter(|(n, a)| self.matches(&[n, a.exe.rsplit('/').next().unwrap_or("")]))
            .collect();
        let (by, flip) = self.orders[0];
        v.sort_by(|(m, a), (n, b)| {
            let o = match by {
                'A' => m.to_lowercase().cmp(&n.to_lowercase()),
                'M' => b.ram.cmp(&a.ram),
                'U' => b.gpu.total_cmp(&a.gpu),
                'R' => b.rx.cmp(&a.rx),
                'T' => b.tx.cmp(&a.tx),
                'D' => b.devices.len().cmp(&a.devices.len()),
                _ => b.cpu.total_cmp(&a.cpu),
            };
            (if flip { o.reverse() } else { o }).then(b.ram.cmp(&a.ram))
        });
        if self.tick < self.settle {
            v.sort_by_key(|r| self.kept.get(r.0).copied().unwrap_or(usize::MAX));
        }
        v
    }

    pub fn lines(&self) -> Vec<Line<'_>> {
        let mut all = vec![];
        for (name, app) in self.app_rows() {
            let line = |key, process| Line {
                key,
                name,
                app,
                process,
            };
            all.push(line(name.clone(), None));
            if self.unfolded.contains(name) {
                let mine = self.members(name);
                all.extend(mine.map(|p| line(format!("{name}\u{1f}{}", p.pid), Some(p))));
            }
        }
        all
    }

    pub fn conn_rows(&self) -> Vec<(String, &Conn, &String, &String)> {
        let mut v: Vec<_> = self
            .conns
            .iter()
            .filter(|((a, r), _)| self.matches(&[a, r]))
            .map(|((a, r), c)| (format!("{a} {r}"), c, a, r))
            .collect();
        let local = |r: &str| r.starts_with("127.") || r.starts_with("[::1]");
        let (by, flip) = self.orders[1];
        let home = |a: &str, r: &str| (a == "unknown", local(r), a.to_lowercase(), r.to_string());
        v.sort_by(|(_, c, a, r), (_, d, b, q)| {
            let o = match by {
                'm' => r.cmp(q),
                'S' => c.state.cmp(&d.state),
                'e' => c.born.total_cmp(&d.born),
                'R' => d.rx.cmp(&c.rx),
                'T' => d.tx.cmp(&c.tx),
                _ => home(a, r).cmp(&home(b, q)),
            };
            (if flip { o.reverse() } else { o }).then_with(|| home(a, r).cmp(&home(b, q)))
        });
        if self.tick < self.settle {
            v.sort_by_key(|r| self.kept.get(&r.0).copied().unwrap_or(usize::MAX));
        }
        v
    }

    pub fn keys(&self) -> Vec<String> {
        if self.page < 2 {
            return self.rows_of(self.page);
        }
        let mut v: Vec<String> = self.row_hits.borrow().iter().map(|r| r.3.clone()).collect();
        v.dedup();
        v
    }
    fn rows_of(&self, page: usize) -> Vec<String> {
        match page {
            0 => self.lines().into_iter().map(|l| l.key).collect(),
            _ => self.conn_rows().into_iter().map(|r| r.0).collect(),
        }
    }

    /// What feeds Overlook: the private devices on one tab, everything else on the other.
    pub fn sources(&self, senses: bool) -> Vec<&Source> {
        let place = |n: &str| SENSES.iter().position(|s| *s == n);
        let mut v: Vec<_> = self
            .snap
            .sources
            .iter()
            .filter(|s| place(&s.name).is_some() == senses)
            .collect();
        v.sort_by_key(|s| place(&s.name));
        v
    }

    pub fn select(&mut self, name: String) {
        if self.pick[self.page] != name {
            if self.page == SYSTEM {
                self.side[usize::from(!name.starts_with("heat:"))] = name.clone();
            }
            let old = std::mem::replace(&mut self.pick[self.page], name);
            self.comet.extend(&[old]);
        }
    }

    pub fn glow(&self, key: &str) -> f64 {
        let v = self.comet.light.get(key).copied().unwrap_or(0.);
        if v > 0. {
            self.moving.set(true);
        }
        v
    }

    /// Vim's window: the cursor roams freely and the list scrolls only near an edge.
    pub fn scroll(&self, len: usize, at: usize, room: usize) -> usize {
        let edge = 3.min(room.saturating_sub(1) / 2);
        let (low, high) = (
            (at + edge + 1).saturating_sub(room),
            at.saturating_sub(edge),
        );
        let top = self.top[self.page]
            .get()
            .clamp(low.min(high), high)
            .min(len.saturating_sub(room));
        self.top[self.page].set(top);
        self.room.set(room);
        top
    }

    /// h j k l. Lists move by row. Boxes move to the nearest one on that side.
    pub fn go(&mut self, dx: isize, dy: isize) {
        if self.page < 2 {
            if dy != 0 {
                self.step(dy);
            } else {
                self.open[self.page] = dx > 0;
            }
            return;
        }
        let mut boxes: Vec<(String, [isize; 4])> = vec![]; // left, right, top, bottom
        for (x, n, y, key) in self.row_hits.borrow().iter() {
            let (l, r, y) = (*x as isize, (x + n) as isize, *y as isize);
            match boxes.iter_mut().find(|b| b.0 == *key) {
                Some(b) => b.1[3] = y,
                None => boxes.push((key.clone(), [l, r, y, y])),
            }
        }
        let Some(&(_, [l, r, t, b])) = boxes.iter().find(|b| b.0 == self.pick[self.page]) else {
            if let Some(first) = boxes.first() {
                self.select(first.0.clone());
            }
            return;
        };
        let best = boxes.iter().filter_map(|(key, [l2, r2, t2, b2])| {
            let (gap, level) = if dx != 0 {
                (if dx > 0 { l2 - r } else { l - r2 }, *t2 <= b && t <= *b2)
            } else {
                (if dy > 0 { t2 - b } else { t - b2 }, *l2 < r && l < *r2)
            };
            let off = if dx != 0 {
                (t2 + b2 - t - b).abs()
            } else {
                (l2 + r2 - l - r).abs()
            };
            (level && gap >= isize::from(dx == 0)).then_some(((gap, off), key))
        });
        if let Some((_, key)) = best.min() {
            self.select(key.clone());
        }
    }

    pub fn step(&mut self, by: isize) {
        let keys = self.keys();
        if keys.is_empty() {
            return;
        }
        if self.page < 2 {
            if self.tick >= self.settle {
                self.kept = keys
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(i, k)| (k, i))
                    .collect();
            }
            self.settle = self.tick + 1.5;
        }
        let from = keys.iter().position(|k| *k == self.pick[self.page]);
        let i = from.unwrap_or(0);
        let j = (i as isize + by).clamp(0, keys.len() as isize - 1) as usize;
        if from == Some(j) {
            return;
        }
        self.select(keys[j].clone());
        let mut passed = if i < j {
            keys[i..j].to_vec()
        } else {
            keys[j + 1..=i.max(j)].to_vec()
        };
        if i > j {
            passed.reverse();
        }
        self.comet.extend(&passed);
    }

    /// How wide the tables are. What is left belongs to the sidebar, on every section.
    pub fn main(&self, w: usize) -> usize {
        let side = self.page <= NETWORK && w >= 110 && !self.covered;
        w - if side { 41 } else { 0 }
    }

    pub fn section(&self, b: &mut Canvas, x: usize, y: usize, n: usize, title: &str, note: &str) {
        let p = palette();
        b.put(x, y, "▎", p.accent);
        let from = b.bold(x + 2, y, title, p.text) + 1;
        let end = x + n
            - if note.is_empty() {
                0
            } else {
                note.chars().count() + 1
            };
        b.put(from, y, &"─".repeat(end.saturating_sub(from)), p.faint);
        b.right(x + n, y, note, p.muted);
    }

    /// The names of a page's sections instead of one title, with the current one lit.
    pub fn sections(&self, b: &mut Canvas, w: usize, note: &str) {
        let p = palette();
        b.put(0, 2, "▎", p.accent);
        let labels = tabs(self.page);
        let words: usize = labels.iter().map(|l| width(l)).sum();
        let space = (w - 3).saturating_sub(width(note));
        let fits = |gap: usize| words + gap * labels.len() <= space;
        let gap = if fits(3) { 3 } else { 2 };
        let mut x = 2;
        for (i, label) in labels.iter().enumerate() {
            let on = i == self.tab;
            let label = clip(label, if on || fits(gap) { 20 } else { 4 });
            let end = b.ink(x, 2, &label, if on { p.accent } else { p.muted }, on);
            self.tab_hits.borrow_mut().push((x, end));
            x = end + gap;
        }
        let end = w - if note.is_empty() { 0 } else { width(note) + 1 };
        let x = x + 1 - gap;
        b.put(x, 2, &"─".repeat(end.saturating_sub(x)), p.faint);
        b.right(w, 2, note, p.muted);
    }

    /// A column heading. Its lit letter is the key that sorts by it, and it can be clicked.
    pub fn head(&self, b: &mut Canvas, x: usize, label: &str, key: char, arrow: usize) {
        let p = palette();
        let (by, flip) = self.orders[self.page];
        for (i, c) in label.chars().enumerate() {
            let lit = by == key || label.find(key) == Some(i);
            b.bold(
                x + i,
                3,
                c.encode_utf8(&mut [0; 4]),
                if lit { p.accent } else { p.text },
            );
        }
        if by == key {
            b.bold(arrow, 3, if flip { "▴" } else { "▾" }, p.accent);
        }
        self.head_hits
            .borrow_mut()
            .push((x, x + label.chars().count(), key));
    }

    /// Cursor, its fading trail, the flash of a new row and the countdown of a closed one.
    pub fn row(
        &self,
        b: &mut Canvas,
        (x, y, n): (usize, usize, usize),
        key: &str,
        born: f64,
        gone: Option<f64>,
    ) -> Option<f64> {
        let p = palette();
        let fresh = self.flash(born);
        if fresh > 0. {
            b.fill(x, y, n, mix(p.bg, p.accent, 0.28 * fresh));
            b.put(x, y, "▎", mix(p.bg, p.accent, fresh));
        }
        let v = self.glow(key);
        if v > 0. {
            let tone = if rich() {
                mix(p.bg, mix(p.select, p.accent, 0.35), v)
            } else if v > 0.4 {
                p.select
            } else {
                p.bg
            };
            b.fill(x, y, n, tone);
        }
        if self.pick[self.page] == key {
            b.fill(x, y, n, p.select);
            b.put(x, y, "▌", p.accent);
        }
        self.row_hits.borrow_mut().push((x, n, y, key.into()));
        gone.map(|g| {
            let t = ((self.now - g) / LINGER).clamp(0., 1.);
            b.put(x, y, "▎", mix(p.warn, p.err, t));
            t
        })
    }

    /// The lit letters of the table on screen. Pressing one sorts by it, again reverses.
    pub fn columns(&self) -> &'static str {
        ["ACMURTD", "AmSeRT"].get(self.page).unwrap_or(&"")
    }

    /// The processes that make up one app.
    pub fn members(&self, app: &str) -> impl Iterator<Item = &Process> {
        let mine = self.family.get(app).into_iter().flatten();
        mine.filter_map(|&i| self.snap.processes.get(i))
    }
    /// Show or hide the processes of the app under the cursor. Hiding lands on the app.
    pub fn unfold(&mut self, on: bool) -> bool {
        let app = member(&self.pick[OVERVIEW]).0.to_string();
        if on {
            return self.members(&app).nth(1).is_some() && self.unfolded.insert(app);
        }
        let had = self.unfolded.remove(&app);
        self.select(app);
        had
    }
    /// A process that ended leaves the cursor on its app.
    pub fn mend(&mut self) {
        let (app, pid) = member(&self.pick[OVERVIEW]);
        if pid.is_some_and(|pid| !self.members(app).any(|p| p.pid == pid)) {
            self.pick[OVERVIEW] = app.into();
        }
    }
    /// The first socket of a connection row.
    pub fn socket(&self, key: &str) -> Option<&Connection> {
        let found = self.conn_rows().into_iter().find(|r| r.0 == key)?;
        let (local, remote) = (found.1.local.clone(), found.3.clone());
        let mut all = self.snap.connections.iter();
        all.find(|c| c.local == local && c.remote == remote)
    }
    /// Let rows take their true order again.
    pub fn calm_down(&mut self) {
        self.settle = 0.;
    }
    /// Where the cursor is in the list on screen.
    pub fn place(&self) -> usize {
        let pick = self.pick.get(self.page);
        let keys = self.keys();
        keys.iter().position(|k| Some(k) == pick).unwrap_or(0)
    }
    /// zt, zz, zb: bring the cursor's row to the top, middle or bottom.
    pub fn align(&self, how: char, at: usize) {
        let up = match how {
            't' => 0,
            'z' => self.room.get() / 2,
            'b' => self.room.get(),
            _ => return,
        };
        self.top[self.page].set(at.saturating_sub(up));
    }
    pub fn click(&mut self, x: usize, y: usize) {
        let heads = self.head_hits.borrow();
        let head = heads
            .iter()
            .find(|h| y == 3 && (h.0..h.1).contains(&x))
            .map(|h| h.2);
        drop(heads);
        let rows = self.row_hits.borrow();
        let row = rows
            .iter()
            .find(|r| r.2 == y && (r.0..r.0 + r.1).contains(&x));
        let name = row.map(|r| r.3.clone());
        drop(rows);
        if let Some(c) = head {
            self.order(c);
        } else if let Some(name) = name {
            self.select(name);
        }
    }
    pub fn order(&mut self, c: char) {
        let o = &mut self.orders[self.page];
        *o = (c, o.0 == c && !o.1);
        self.settle = 0.;
    }
}
