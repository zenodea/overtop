//! The frame around every page: tabs, status, keys, and the panels below the page.
use super::{view::*, world::*, *};

const SMALLEST: (usize, usize) = (80, 24);
const SHORT: [&str; 8] = ["Over", "Proc", "Net", "Sys", "Priv", "Graph", "Hist", "Set"];

pub(super) fn spark(values: &[Option<f64>], n: usize, fixed: Option<f64>) -> String {
    const SCALE: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let v = &values[values.len().saturating_sub(n)..];
    let max = fixed.unwrap_or_else(|| v.iter().flatten().copied().fold(1., f64::max));
    let mut ret = "·".repeat(n.saturating_sub(v.len()));
    for val in v {
        ret.push(val.map_or(' ', |x| {
            SCALE[(x / max * 7.).round().clamp(0., 7.) as usize]
        }));
    }
    ret
}
pub(super) fn chart(
    a: &App,
    n: usize,
    metric: impl Fn(&Snapshot) -> Option<f64>,
    max: Option<f64>,
) -> String {
    let mut values: Vec<_> = a.history().take(n).map(metric).collect();
    values.reverse();
    spark(&values, n, max)
}

/// A band of light that runs through the words.
fn shimmer(c: &mut Canvas, x: usize, y: usize, text: &str, tick: f64) {
    let p = palette();
    for (i, ch) in text.chars().enumerate() {
        let wave = ((tick * 0.9 - i as f64 * 0.04) * std::f64::consts::TAU).sin();
        let tone = mix(p.muted, p.accent, wave.max(0.));
        c.bold(x + i, y, ch.encode_utf8(&mut [0; 4]), tone);
    }
}
pub(super) fn splash(w: usize, h: usize, tick: f64) -> Canvas {
    const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let (mut c, p) = (Canvas::new(w, h), palette());
    let text = "Looking around your system";
    let (x, y) = (
        w.saturating_sub(text.len() + 2) / 2,
        (h / 2).saturating_sub(1),
    );
    let beat = 0.5 + 0.5 * (tick * std::f64::consts::PI).sin();
    let spin = SPIN[(tick * 12.) as usize % 10];
    c.bold(x, y, spin, mix(p.muted, p.accent, 0.4 + 0.6 * beat));
    shimmer(&mut c, x + 2, y, text, tick);
    let sub = "processes, devices, connections";
    c.put(w.saturating_sub(sub.len()) / 2, y + 1, sub, p.faint);
    c
}

impl View {
    /// Too small for a page, but not for life: how far to pull the window, and the load so far.
    fn cramped(&self, c: &mut Canvas) {
        let (w, h, p) = (c.w, c.h, palette());
        let n = w.saturating_sub(4).min(44);
        if n < 24 || h < 5 {
            c.put(0, 0, &clip(&format!("{w}x{h} of 80x24"), w), p.warn);
            return;
        }
        let x = (w - n) / 2;
        // Title, two bars, and as much graph as fits below them.
        let graph = (h.saturating_sub(10) / 2 * 2).min(10);
        let tall = if h >= 8 { 5 } else { 4 } + if graph > 1 { graph + 3 } else { 0 };
        let mut y = (h - tall.min(h)) / 2;
        let text = "A little more room";
        shimmer(c, x + (n - text.len()) / 2, y, text, self.tick);
        y += if h >= 8 { 2 } else { 1 };
        let (mw, mh) = SMALLEST;
        for (name, arrows, has, needs) in
            [("Width", ["‹", "›"], w, mw), ("Height", ["ˆ", "ˇ"], h, mh)]
        {
            let done = has >= needs;
            let tone = if done { p.ok } else { p.warn };
            c.put(x, y, name, p.muted);
            let bar = (x + 7, y, n - 18);
            let part = has as f64 / needs as f64;
            self.bar(c, bar, name, part, tone);
            if done {
                c.right(x + n, y, &format!("{has} ✓"), p.ok);
            } else {
                // The missing end beckons outwards.
                let step = (self.tick * 6.) as usize % 6;
                let at = bar.0 + (bar.2 as f64 * part).ceil() as usize + step;
                if at < bar.0 + bar.2 {
                    let fade = 1. - step as f64 / 6.;
                    c.bold(at, y, arrows[1], mix(p.bg, tone, fade));
                }
                let e = width(&format!("{has} / {needs}"));
                let e = c.bold(x + n - e, y, &has.to_string(), tone);
                c.put(e, y, &format!(" / {needs}"), p.muted);
            }
            y += 1;
        }
        self.moving.set(true);
        if graph < 2 {
            return;
        }
        y += 1;
        let now = |i: usize| recent(&self.load[i], self.now);
        let e = c.put(x, y, "CPU ", p.muted);
        c.bold(e, y, &format!("{:.0}%", now(0)), p.heat(now(0) / 100.));
        let net = format!("↓ {}/s  ↑ {}/s", amount(now(3)), amount(now(4)));
        c.right(x + n, y, &net, p.muted);
        let area = (x, y + 1, n, graph);
        let tone = |v: f64| p.heat(v / 100.);
        self.wave(c, area, &self.load[0], 30., 100., &tone, false, false);
    }

    fn header(&self, c: &mut Canvas, status: (&str, Style), findings: bool, clock: &str) {
        let (w, h, p) = (c.w, c.h, palette());
        for y in [1, h - 2] {
            c.put(0, y, &"─".repeat(w), p.faint);
        }
        if self.main(w) < w {
            c.put(w - 40, 1, "┬", p.faint);
            c.put(w - 40, h - 2, "┴", p.faint);
        }
        let used: Vec<_> = self
            .devices
            .iter()
            .filter(|d| d.to.is_none() && !calm(&d.resource, &d.app))
            .collect();
        let lead = used.iter().find(|d| d.resource == "Input").or(used.first());
        let sign = lead.map_or(p.ok, |d| p.on(&d.resource));
        // A device in use is the news, unless what is on screen is not the present.
        let (mut text, tone) = match lead {
            Some(d) if status.1 == Good => {
                let what: Vec<_> = used
                    .iter()
                    .filter(|e| e.app == d.app)
                    .map(|e| e.resource.to_lowercase())
                    .collect();
                (format!("{} · {}", d.app, what.join(", ")), sign)
            }
            _ => (status.0.to_string(), p.tone(status.1)),
        };
        let mut right = width(&text) + width(clock) + 6;

        // Names shrink before anything disappears.
        let name = |i: usize, level: usize| match level {
            0..=2 => PAGES[i].to_string(),
            _ if i == self.page => PAGES[i].to_string(),
            3 => SHORT[i].into(),
            _ => String::new(),
        };
        let dot = |i: usize| (i == PRIVACY && lead.is_some()) || (i == OVERVIEW && findings);
        // History and the settings only show up while they are open.
        let open = Some(self.page).filter(|page| *page >= HISTORY);
        let shown: Vec<usize> = (0..HISTORY).chain(open).collect();
        let gap = |level: usize| if level == 0 { 3 } else { 2 };
        let long = |level: usize| {
            let tabs = shown
                .iter()
                .map(|&i| width(&name(i, level)) + 2 + 2 * usize::from(dot(i)));
            tabs.sum::<usize>() + shown.len() * gap(level) + if level < 2 { 15 } else { 1 }
        };
        // The tabs need their names more than the note needs the app.
        if long(3) + right > w
            && let Some((_, what)) = text.split_once(" · ")
        {
            text = what.into();
            right = width(&text) + width(clock) + 6;
        }
        let level = (0..5).find(|l| long(*l) + right <= w).unwrap_or(4);
        let mut x = if level < 2 {
            c.bold(1, 0, "overtop", p.accent) + 4
        } else {
            1
        };
        let mut hits = vec![];
        let mut mark = (0, 0);
        for &i in &shown {
            let (on, start) = (i == self.page, x);
            let key = match i {
                HISTORY => "a".into(),
                SETTINGS => ",".into(),
                _ => (i + 1).to_string(),
            };
            x = c.ink(x, 0, &key, if on { p.accent } else { p.faint }, on) + 1;
            x = c.ink(
                x,
                0,
                &name(i, level),
                if on { p.accent } else { p.muted },
                on,
            );
            if on {
                mark = (start, x - start);
            }
            if dot(i) {
                let tone = if i == PRIVACY { sign } else { p.warn };
                x = c.bold(x, 0, " ●", mix(p.bg, tone, 0.5 + 0.5 * self.pulse()));
            }
            hits.push((start, x));
            x += gap(level);
        }
        *self.page_hits.borrow_mut() = hits;
        // The underline glides to the tab instead of jumping.
        let glide = |key, to: usize| self.tween(key, to as f64, 0.22, to as f64).round() as usize;
        let (l, n) = (glide("tab", mark.0), glide("tabw", mark.1));
        c.bold(l, 1, &"━".repeat(n), p.accent);
        if x + right <= w + 2 {
            let at = w + 1 - right;
            let e = c.put(at, 0, "● ", mix(p.muted, tone, 0.5 + 0.5 * self.pulse()));
            let plain = status.1 == Good && lead.is_none();
            let e = c.ink(e, 0, &text, if plain { p.text } else { tone }, !plain);
            c.put(e, 0, &format!(" · {clock}"), p.muted);
        }
    }

    /// One centred group, each key next to what it does. The first keys matter most.
    fn keys_bar(&self, c: &mut Canvas, keys: &[(&str, &str)], lead: Color) {
        let (w, y, p) = (c.w, c.h - 1, palette());
        let size = |n: usize, gap: usize| {
            let words: usize = keys[..n].iter().map(|(k, t)| width(k) + 1 + width(t)).sum();
            words + n.saturating_sub(1) * (2 * gap + 1)
        };
        let fits = |n: usize| (1..=3).rev().find(|g| size(n, *g) + 2 <= w);
        let n = (1..=keys.len())
            .rev()
            .find(|n| fits(*n).is_some())
            .unwrap_or(0);
        let gap = fits(n).unwrap_or(1);
        let mut x = w.saturating_sub(size(n, gap)) / 2;
        for (i, (k, t)) in keys[..n].iter().enumerate() {
            if i > 0 {
                x = c.put(x + gap, y, "│", p.faint) + gap;
            }
            x = c.bold(x, y, k, p.accent) + 1;
            x = c.put(x, y, t, if i == 0 { lead } else { p.muted });
        }
    }

    /// The mark on the line above the keys, gliding like the one below the tabs.
    fn point(&self, c: &mut Canvas, x: usize, n: usize) {
        let glide = |key, to: usize| self.tween(key, to as f64, 0.16, to as f64).round() as usize;
        let (x, n) = (glide("choice", x), glide("choicew", n));
        c.bold(x, c.h - 2, &"━".repeat(n), palette().accent);
    }

    /// Things to do to a process, side by side.
    fn choice_bar(&self, c: &mut Canvas, p: &Process, all: &[(&str, &str, char)], at: usize) {
        let (w, y, t) = (c.w, c.h - 1, palette());
        let names: usize = all.iter().map(|a| width(a.1)).sum();
        let end = [("enter", "ok"), ("esc", "cancel")];
        let tail = 5 + end
            .iter()
            .map(|(k, t)| width(k) + width(t) + 4)
            .sum::<usize>();
        let gap = if names + all.len() * 3 + tail + 26 <= w {
            3
        } else {
            2
        };
        let body = names + (all.len() - 1) * gap;
        let more = body + tail + 12 <= w;
        let room = (w - 8 - body).saturating_sub(if more { tail } else { 0 });
        let who = clip(&format!("{} {}", p.name, p.pid), room.min(30)).to_string();
        let total = width(&who) + 5 + body + if more { tail } else { 0 };
        let mut x = c.put((w - total.min(w)) / 2, y, &who, t.text);
        x = c.put(x + 2, y, "│", t.faint) + 2;
        for (i, (_, name, key)) in all.iter().enumerate() {
            let on = i == at;
            let e = c.ink(x, y, name, if on { t.text } else { t.muted }, on);
            let lit = name.chars().position(|ch| ch == *key).unwrap_or(0);
            c.bold(x + lit, y, &key.to_string(), t.accent);
            if on {
                self.point(c, x, e - x);
            }
            x = e + gap;
        }
        if more {
            x = c.put(x + 2 - gap, y, "│", t.faint) + 2;
            for (k, what) in end {
                x = c.bold(x, y, k, t.accent) + 1;
                x = c.put(x, y, what, t.muted) + 3;
            }
        }
    }

    /// One dot for each core, filled if the process may run there.
    fn cores_bar(&self, c: &mut Canvas, p: &Process, on: &[bool], at: usize) {
        let (w, y, t) = (c.w, c.h - 1, palette());
        let room = on.len().min(w - 60);
        let from = (at + 1).saturating_sub(room);
        let who = clip(&p.name, 12).to_string();
        let what = if on[at] { "on" } else { "off" };
        let note = format!("core {at} {what}");
        let keys = [("space", "switch"), ("a", "all"), ("enter", "ok")];
        let tail: usize = keys.iter().map(|(k, t)| width(k) + width(t) + 3).sum();
        let total = width(&who) + 5 + room + 2 + 11 + 3 + tail;
        let mut x = c.put(w.saturating_sub(total) / 2, y, &who, t.text);
        x = c.put(x + 2, y, "│", t.faint) + 2;
        for (i, &lit) in on.iter().enumerate().skip(from).take(room) {
            let tone = if lit { t.ok } else { t.faint };
            c.put(x + i - from, y, if lit { "●" } else { "○" }, tone);
        }
        self.point(c, x + at - from, 1);
        x += room + 2;
        c.put(x, y, &note, t.text);
        x = c.put(x + 12, y, "│", t.faint) + 2;
        for (k, what) in keys {
            x = c.bold(x, y, k, t.accent) + 1;
            x = c.put(x, y, what, t.muted) + 2;
        }
    }

    fn help(&self, c: &mut Canvas) {
        const MOVE: [(&str, &str); 9] = [
            ("j k", "down, up"),
            ("h l", "left, right"),
            ("^d ^u", "half a page"),
            ("^f ^b", "a whole page"),
            ("gg G", "first, last"),
            ("zt zz zb", "row to top, mid, end"),
            ("H L 1-6", "switch tab"),
            ("s", "next section, table"),
            (",", "settings"),
        ];
        const LOOK: [(&str, &str); 9] = [
            ("enter", "open, close"),
            ("i", "inspect everything"),
            ("J K", "scroll the panel"),
            ("esc", "close, clear"),
            ("A-Z", "sort by a lit letter"),
            ("/", "filter"),
            ("f", "filter one column"),
            ("c", "what can be seen"),
            ("click", "tab, row or heading"),
        ];
        const TIME: [(&str, &str); 8] = [
            ("a", "all that happened"),
            ("space", "freeze, back to live"),
            ("t", "timeline"),
            ("h l", "red or privacy"),
            ("← →", "by seconds"),
            ("p n", "privacy only"),
            ("b w", "by a tenth"),
            (":", "jump to a time"),
        ];
        const ACT: [(&str, &str); 4] = [
            ("!", "act on a process"),
            ("d", "dismiss a finding"),
            ("?", "these keys"),
            ("q", "quit"),
        ];
        let p = palette();
        let wide = c.w >= 110;
        let cells = grid(2, 2, 0, c.w, 3);
        let tall = MOVE.len() + 2;
        let groups: [(&str, &[(&str, &str)]); 4] = [
            ("Move", &MOVE),
            ("Look", &LOOK),
            ("Time", &TIME),
            ("Act", &ACT),
        ];
        let air = if c.h >= 40 { 2 } else { 1 };
        for (i, (name, keys)) in groups.iter().enumerate() {
            let (_, x, n) = cells[i % 2];
            let y = 2 + i / 2 * (tall + air - 1);
            self.section(c, x, y, n, name, "");
            for (j, (key, what)) in keys.iter().enumerate() {
                c.bold(x + 2, y + 1 + j, key, p.accent);
                c.put(x + if wide { 18 } else { 13 }, y + 1 + j, what, p.text);
            }
        }
    }
}

impl App {
    pub(super) fn render(&mut self, w: usize, h: usize) -> Canvas {
        if let Err(e) = self.arrive() {
            self.message = e;
        }
        let mut c = Canvas::new(w, h);
        self.view.moving.set(false);
        self.view.row_hits.borrow_mut().clear();
        self.view.head_hits.borrow_mut().clear();
        self.view.page_hits.borrow_mut().clear();
        self.view.tab_hits.borrow_mut().clear();
        for t in self.view.tweens.borrow_mut().values_mut() {
            t.seen = false;
        }
        if w < SMALLEST.0 || h < SMALLEST.1 {
            self.view.cramped(&mut c);
        } else {
            self.view.covered = self.help;
            let wide = self.view.main(w);
            // The page makes room for the timeline and the panel, so nothing is ever covered.
            // What was closed stays until it has slid away.
            let slide = |key, full: usize, open: bool| {
                let to = if open { full as f64 } else { 0. };
                self.view.tween(key, to, 0.24, 0.).round() as usize
            };
            let tall = timeline::Timeline::tall(h);
            let strip = match (&self.timeline, &self.folding) {
                _ if self.help => 0,
                (None, None) => 0,
                (open, _) => slide("strip", tall, open.is_some()),
            };
            let dialog = self.dialog.as_ref().or(self.shutting.as_ref());
            let most = ((h - strip - 4) * 9 / 20).max(9);
            let full = dialog.as_ref().map_or(0, |d| (d.tall(wide) + 1).min(most));
            let dock = if self.help || dialog.is_none() {
                0
            } else {
                slide("dock", full, self.dialog.is_some())
            };
            c.h = h - strip - dock;
            self.page(&mut c);
            c.h = h - strip;
            if !self.help {
                self.view.sidebar(&mut c);
            }
            (c.h, c.floor) = (h, h);
            self.bars(&mut c);
            if strip > 0 && wide < w {
                c.put(wide + 1, h - 2, "─", palette().faint);
            }
            if dock > 1
                && let Some(dialog) = self.dialog.as_mut().or(self.shutting.as_mut())
            {
                c.floor = h - 2 - strip;
                dialog.draw(&self.view, &mut c, h - 1 - strip - dock, full - 1);
            }
            self.wind(w);
            if strip > 1
                && let Some(timeline) = self.timeline.as_ref().or(self.folding.as_ref())
            {
                c.floor = h - 2;
                let past = self.mode != Mode::Live;
                let latest = self.pending.as_ref().unwrap_or(&self.update).snapshot.at;
                let area = (h - 1 - strip, tall - 1);
                timeline.draw(&self.view, &mut c, area, past, latest);
            }
            c.floor = h;
            if strip == 0 || self.timeline.is_some() {
                self.folding = None;
            }
            if dock == 0 || self.dialog.is_some() {
                self.shutting = None;
            }
        }
        self.view.tweens.borrow_mut().retain(|_, t| t.seen);
        c
    }
    fn page(&mut self, c: &mut Canvas) {
        if self.help {
            return self.view.help(c);
        }
        match self.page {
            OVERVIEW => self.view.overview(c),
            NETWORK if self.tab == 0 => self.view.network(c),
            SYSTEM if self.tab == 0 => self.view.system(c),
            PRIVACY => self.view.privacy(c),
            GRAPHS => self.view.graphs(c),
            _ => {
                // Sorting hundreds of rows is for new data and key presses, not for every frame.
                let table = self.ready.take().unwrap_or_else(|| self.table());
                self.draw_table(c, &table);
                self.ready = Some(table);
            }
        }
    }
    fn bars(&self, c: &mut Canvas) {
        let (w, h, p) = (c.w, c.h, palette());
        let at = self.update.snapshot.at;
        // The day only matters when it is another one.
        let stamp = data::timestamp(at);
        let stamp = match stamp.split_once(' ') {
            Some((day, time)) if data::timestamp(now()).starts_with(day) => time.into(),
            _ => stamp,
        };
        let (status, time) = match self.mode {
            Mode::Past => (("past", Warn), stamp),
            Mode::Frozen => (("frozen", Warn), stamp),
            Mode::Live if !self.error.is_empty() => (("stale", Bad), data::clock(at)),
            Mode::Live if self.update.persistent => (("recording", Good), data::clock(now())),
            Mode::Live => (("live", Good), data::clock(now())),
        };
        let findings = self.update.events.iter().any(|e| {
            e.kind == "detection"
                && matches!(e.level.as_str(), "warning" | "critical")
                && at - e.at < 900 // old news needs no dot
                && !self.dismissed.contains(e)
        });
        self.view.header(c, status, findings, &time);
        let (text, tone) = if self.message.is_empty() {
            (&self.error, p.err)
        } else {
            (&self.message, p.warn)
        };
        if !text.is_empty() {
            let text = format!(" {} ", clip(text, w - 6));
            c.put((w - width(&text)) / 2, h - 2, &text, tone);
        }

        match &self.prompt {
            Some(Prompt::Action(p, at)) => {
                return self.view.choice_bar(c, p, &choices(p), *at);
            }
            Some(Prompt::Confirm(p, act)) => {
                let who = format!("{} {}?", p.name, p.pid);
                let keys = [(*act, who.as_str()), ("y", "yes"), ("n", "no")];
                return self.view.keys_bar(c, &keys, palette().text);
            }
            Some(Prompt::Cores(p, on, at)) => return self.view.cores_bar(c, p, on, *at),
            _ => (),
        }
        if let Some(prompt) = &self.prompt {
            let typed = format!("{} {}▎", prompt.label(), self.input);
            let typed = typed.trim_start();
            let keys: &[(&str, &str)] = match prompt {
                Prompt::Column => &[("A-Z", "pick a column"), ("esc", "cancel")],
                Prompt::Filter(_) => &[("/", typed), ("enter", "keep"), ("esc", "clear")],
                _ => &[("›", typed), ("enter", "ok"), ("esc", "cancel")],
            };
            self.view.keys_bar(c, keys, p.text);
            return;
        }
        if self.help {
            self.view
                .keys_bar(c, &[("any key", "back"), ("q", "quit")], p.muted);
            return;
        }
        let mut keys = vec![];
        if self.timeline.is_some() {
            keys.extend([("h l", "red, privacy"), ("← →", "seconds"), ("+ -", "zoom")]);
            if self.mode != Mode::Live {
                keys.push(("space", "live"));
            }
            keys.extend([
                ("esc", "close"),
                ("?", "keys"),
                ("p n", "privacy only"),
                ("b w", "jump"),
                ("0", "oldest"),
                ("j k", "rows"),
                ("q", "quit"),
            ]);
            self.view.keys_bar(c, &keys, p.muted);
            return;
        }
        if self.mode != Mode::Live {
            keys.extend([("← →", "step"), ("space", "back to live")]);
        }
        let filter = format!("{} ", self.query);
        if !self.query.is_empty() {
            keys.extend([("/", filter.as_str()), ("esc", "clear")]);
        }
        if let Some(d) = &self.dialog {
            keys.push(("j k", "move"));
            if d.max_scroll > 0 {
                keys.push(("J K", "scroll"));
            }
            keys.push(("esc", "close"));
        } else if self.live() {
            let open = self.view.open[self.view.slot()];
            keys.extend(match self.page {
                OVERVIEW | NETWORK if open => {
                    vec![("j k", "move"), ("h", "close"), ("i", "inspect")]
                }
                OVERVIEW | NETWORK => vec![("j k", "move"), ("l", "open"), ("A-Z", "sort")],
                GRAPHS => vec![],
                SYSTEM if open => vec![("h j k l", "move"), ("enter", "close")],
                _ if open => vec![("h j k l", "move"), ("enter", "close"), ("i", "inspect")],
                _ => vec![("h j k l", "move"), ("enter", "details")],
            });
        } else {
            let enter = if self.page == SETTINGS {
                "change"
            } else {
                "inspect"
            };
            keys.push(("j k", "move"));
            if self.page <= NETWORK {
                keys.extend([("l", "open"), ("A-Z", "sort")]);
            } else {
                keys.push(("enter", enter));
            }
        }
        if tabs(self.page).len() > 1 {
            let what = if self.page == OVERVIEW {
                "other table"
            } else {
                "section"
            };
            keys.push(("s", what));
        }
        keys.push(("?", "keys"));
        if self.page == PROCESSES {
            keys.push(("!", "act"));
        }
        if (self.page, self.tab) == (HISTORY, 1) {
            keys.push(("f", "category"));
            keys.push(("d", "dismiss"));
        }
        if self.page != GRAPHS && self.query.is_empty() {
            keys.push(("/", "filter"));
        }
        if self.mode == Mode::Live {
            keys.push(("t", "timeline"));
        }
        keys.extend([("H L", "tabs"), ("q", "quit")]);
        self.view.keys_bar(c, &keys, p.muted);
    }
}
