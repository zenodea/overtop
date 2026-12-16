//! The frame around every page: tabs, status, keys, and what covers a page for a moment.
use super::{view::*, world::*, *};

const SMALLEST: (usize, usize) = (80, 24);
const SHORT: [&str; 9] = [
    "Over", "Net", "Graph", "Priv", "Sys", "Proc", "Table", "Hist", "Set",
];

pub(super) fn line(c: &mut Canvas, x: usize, y: usize, n: usize, text: &str, style: Style) {
    if width(text) <= n {
        c.put(x, y, text, style);
    } else if n < 3 {
        c.put(x, y, &clip(text, n), style);
    } else {
        c.put(x, y, &format!("{}…", clip(text, n - 1)), style);
    }
}
pub(super) fn frame(c: &mut Canvas, x: usize, y: usize, w: usize, h: usize, title: &str) {
    if w < 5 || h < 2 {
        return;
    }
    let hr = "─".repeat(w - 2);
    c.put(x, y, &format!("╭{hr}╮"), Accent);
    c.put(x, y + h - 1, &format!("╰{hr}╯"), Accent);
    for row in y + 1..y + h - 1 {
        c.put(x, row, "│", Accent);
        c.put(x + w - 1, row, "│", Accent);
    }
    line(c, x + 2, y, w - 4, &format!(" {title} "), Bold);
}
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
        if self.page < 2 && w >= 110 {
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
        let (text, tone) = match lead {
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
        let right = width(&text) + width(clock) + 6;

        // Names shrink before anything disappears.
        let name = |i: usize, level: usize| match level {
            0..=2 => PAGES[i].to_string(),
            _ if i == self.page => PAGES[i].to_string(),
            3 => SHORT[i].into(),
            _ => String::new(),
        };
        let dot = |i: usize| (i == 3 && lead.is_some()) || (i == HISTORY && findings);
        let gap = |level: usize| if level == 0 { 3 } else { 2 };
        let long = |level: usize| {
            let tabs = (0..9).map(|i| width(&name(i, level)) + 2 + 2 * usize::from(dot(i)));
            tabs.sum::<usize>() + 8 * gap(level) + if level < 2 { 15 } else { 1 }
        };
        let level = (0..5).find(|l| long(*l) + right <= w).unwrap_or(4);
        let mut x = if level < 2 {
            c.bold(1, 0, "overtop", p.accent) + 4
        } else {
            1
        };
        let mut hits = vec![];
        let mut mark = (0, 0);
        for i in 0..9 {
            let (on, start) = (i == self.page, x);
            x = c.ink(
                x,
                0,
                &(i + 1).to_string(),
                if on { p.accent } else { p.faint },
                on,
            ) + 1;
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
                let tone = if i == 3 { sign } else { p.warn };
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

    fn help(&self, c: &mut Canvas) {
        const KEYS: [(&str, &str); 24] = [
            ("j k", "down, up"),
            ("h l", "left, right"),
            ("^d ^u", "half a page"),
            ("^f ^b", "a whole page"),
            ("gg G", "first, last"),
            ("zt zz zb", "row to top, mid, end"),
            ("H L 1-9", "switch tab"),
            ("gt gT", "next, previous tab"),
            ("enter l", "open details"),
            ("esc h", "close details"),
            ("i", "inspect everything"),
            ("A-Z", "sort by a lit letter"),
            ("/", "filter"),
            ("f", "filter one column"),
            ("space", "freeze, or back to live"),
            ("t", "timeline"),
            ("← →", "step through the past"),
            (":", "jump to a time"),
            ("!", "act on a process"),
            ("d", "dismiss a finding"),
            ("c", "what can be seen"),
            ("click", "tab, row or heading"),
            ("?", "these keys"),
            ("q", "quit"),
        ];
        let p = palette();
        let (n, h) = (74, KEYS.len() / 2 + 4);
        let (x, y) = ((c.w - n) / 2, (c.h - h) / 2);
        c.dim();
        for yy in y..y + h {
            c.clear(x - 1, yy, n + 2);
        }
        frame(c, x, y, n, h, "Keys");
        for (i, (k, what)) in KEYS.iter().enumerate() {
            let (cx, cy) = (x + 4 + i % 2 * (n / 2 - 1), y + 2 + i / 2);
            c.bold(cx, cy, k, p.accent);
            c.put(cx + 11, cy, what, p.text);
        }
    }
}

impl App {
    pub(super) fn render(&mut self, w: usize, h: usize) -> Canvas {
        let mut c = Canvas::new(w, h);
        self.view.moving.set(false);
        self.view.row_hits.borrow_mut().clear();
        self.view.head_hits.borrow_mut().clear();
        self.view.page_hits.borrow_mut().clear();
        for t in self.view.tweens.borrow_mut().values_mut() {
            t.seen = false;
        }
        if w < SMALLEST.0 || h < SMALLEST.1 {
            self.view.cramped(&mut c);
        } else {
            self.page(&mut c);
            self.bars(&mut c);
            if let Some(timeline) = &mut self.timeline {
                timeline.draw(&mut c, w, h);
            } else if let Some(dialog) = &mut self.dialog {
                dialog.draw(&mut c, w, h);
                let rail = self.view.tween("dialog", 1., 0.42, 0.);
                dialog.highlight(&mut c, rail);
            } else if self.help {
                self.view.help(&mut c);
            }
        }
        self.view.tweens.borrow_mut().retain(|_, t| t.seen);
        c
    }
    fn page(&mut self, c: &mut Canvas) {
        match self.page {
            0 => self.view.overview(c),
            1 => self.view.network(c),
            2 => self.view.graphs(c),
            3 => self.view.privacy(c),
            4 => self.view.system(c),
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
        if self.dialog.is_some() {
            self.view
                .keys_bar(c, &[("j k", "scroll"), ("esc", "close")], p.muted);
            return;
        }
        let open = self.page < LIVE && self.view.open[self.page];
        let mut keys = vec![];
        if self.mode != Mode::Live {
            keys.extend([("← →", "step"), ("space", "back to live")]);
        }
        let filter = format!("{} ", self.query);
        if !self.query.is_empty() {
            keys.extend([("/", filter.as_str()), ("esc", "clear")]);
        }
        keys.extend(match self.page {
            0 | 1 if open => vec![("j k", "move"), ("h", "close"), ("i", "inspect")],
            0 | 1 => vec![("j k", "move"), ("l", "details"), ("A-Z", "sort")],
            2 => vec![],
            3 | 4 if open => vec![("h j k l", "move"), ("enter", "close"), ("i", "inspect")],
            3 | 4 => vec![("h j k l", "move"), ("enter", "details")],
            SETTINGS => vec![("j k", "move"), ("h l", "section"), ("enter", "change")],
            _ => vec![("j k", "move"), ("h l", "section"), ("enter", "inspect")],
        });
        if self.page == PROCESSES {
            keys.push(("!", "act"));
        }
        if (self.page, self.tab) == (HISTORY, 1) {
            keys.push(("d", "dismiss"));
        }
        if self.page != 2 && self.query.is_empty() {
            keys.push(("/", "filter"));
        }
        if self.mode == Mode::Live {
            keys.push(("t", "timeline"));
        }
        keys.extend([("H L", "tabs"), ("?", "keys"), ("q", "quit")]);
        self.view.keys_bar(c, &keys, p.muted);
    }
}
