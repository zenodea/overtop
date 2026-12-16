//! The live pages. Each lays itself out again every frame from the world it is given.
use super::{panel::*, view::*, world::*, *};
use std::collections::BTreeMap;

impl View {
    fn app_table(&self, b: &mut Canvas, (x, y, w, h): (usize, usize, usize, usize)) {
        let p = palette();
        let rows = self.app_rows();
        self.half(b, (y, w), 0, &format!("{} running", rows.len()));
        // Columns from the right. The optional ones leave first when it gets narrow.
        let end = x + w;
        let (trend, gpu, dev) = (w >= 74, w >= 84, w >= 104);
        let net = end - if dev { 16 } else { 0 };
        let gp = net - 15;
        let mem = gp - if gpu { 8 } else { 0 };
        let tr = mem - 10;
        let cpu = tr - if trend { 12 } else { 0 };
        let wide = (cpu - x).saturating_sub(34).clamp(6, 18);
        let right = |b: &mut Canvas, end: usize, t: &str, key: char| {
            let x = end - t.chars().count();
            self.head(b, (x, y + 1, OVERVIEW), t, key, x - 1);
        };
        self.head(b, (x + 2, y + 1, OVERVIEW), "App", 'A', x + 5);
        right(b, cpu, "CPU", 'C');
        if trend {
            b.bold(tr - 10, y + 1, "Last 30s", p.muted);
        }
        right(b, mem, "Memory", 'M');
        if gpu {
            right(b, gp, "GPU", 'U');
        }
        self.flow_head(b, net, y + 1, OVERVIEW);
        if dev {
            self.head(b, (net + 3, y + 1, OVERVIEW), "Devices", 'D', net + 10);
        }
        let room = h.saturating_sub(2);
        let at = rows.iter().position(|r| *r.0 == self.pick[OVERVIEW]);
        let skip = self.scroll(OVERVIEW, rows.len(), at.unwrap_or(0), room);
        for (j, (name, a)) in rows.iter().skip(skip).take(room).enumerate() {
            let yy = y + 2 + j;
            let on = self.tab == 0 && **name == self.pick[OVERVIEW];
            let dying = self.row(b, (x, yy, w), name, a.born, a.gone);
            let fade = dying.map_or(0., |t| 0.45 + 0.4 * t);
            let soft = |c: Color| mix(c, p.bg, fade);
            let idle = a.cpu < 0.5 && a.rx + a.tx == 0 && !on;
            let color = soft(mix(p.app(name), p.muted, if idle { 0.6 } else { 0. }));
            let space = cpu - wide - 8 - (x + 2);
            let e = b.fit(x + 2, yy, space.saturating_sub(5), name, color, on);
            if a.procs > 1 {
                b.put(e + 1, yy, &format!("({})", a.procs), p.muted);
            }
            if let Some(g) = a.gone {
                b.right(
                    net,
                    yy,
                    &format!("exited · {}s", (LINGER - (self.now - g)).ceil().max(0.)),
                    soft(p.err),
                );
                continue;
            }
            let heat = p.heat(a.cpu / 100.);
            self.bar(
                b,
                (cpu - wide - 7, yy, wide),
                &format!("app {name}"),
                a.cpu / 100.,
                heat,
            );
            b.right(
                cpu,
                yy,
                &if a.cpu < 0.05 {
                    "-".into()
                } else {
                    format!("{:.1}", a.cpu)
                },
                if a.cpu < 1. { p.muted } else { heat },
            );
            if trend {
                self.trend(b, (tr - 10, yy, 10), &a.trend, 12., p.app(name));
            }
            b.right(
                mem,
                yy,
                &amount(a.ram as f64),
                if a.ram > 1 << 30 { p.text } else { p.muted },
            );
            if gpu {
                b.right(
                    gp,
                    yy,
                    &if a.gpu < 0.05 {
                        "-".into()
                    } else {
                        format!("{:.1}", a.gpu)
                    },
                    if a.gpu < 1. { p.muted } else { p.text },
                );
            }
            self.rates(b, net, yy, a.rx, a.tx);
            if dev {
                let hot = a.devices.iter().any(|d| !calm(d, name));
                b.fit(
                    net + 3,
                    yy,
                    13,
                    &a.devices.join(" ").to_lowercase(),
                    if !hot {
                        p.muted
                    } else if a.devices.iter().any(|d| d == "Input" && !calm(d, name)) {
                        p.err
                    } else {
                        p.ok
                    },
                    hot,
                );
            }
        }
        if rows.is_empty() {
            b.put(
                x + 2,
                y + 2,
                if self.query.is_empty() {
                    "Nothing to show yet"
                } else {
                    "Nothing matches this filter"
                },
                p.muted,
            );
        }
    }

    fn flow_head(&self, b: &mut Canvas, end: usize, y: usize, slot: usize) {
        self.head(b, (end - 7, y, slot), "Rx↓", 'R', end - 8);
        b.put(end - 4, y, "/", palette().muted);
        self.head(b, (end - 3, y, slot), "Tx↑", 'T', end);
    }

    pub fn rates(&self, b: &mut Canvas, end: usize, y: usize, rx: u64, tx: u64) {
        let p = palette();
        if rx + tx == 0 {
            b.right(end, y, "-/-", p.faint);
            return;
        }
        let (r, t) = (amount(rx as f64), amount(tx as f64));
        let x = end - r.len() - t.len() - 1;
        let x = b.put(x, y, &r, p.rx);
        let x = b.put(x, y, "/", p.muted);
        b.put(x, y, &t, p.tx);
    }

    fn senses(&self, b: &mut Canvas, x: usize, y: usize, n: usize) -> usize {
        let p = palette();
        self.section(b, x, y, n, "Privacy", "");
        for (i, r) in SENSES.iter().enumerate() {
            let yy = y + 1 + i;
            let held = self.held(r);
            let sight = self.sight(r);
            if let Some(d) = held {
                let hot = !calm(r, &d.app);
                let c = if hot {
                    mix(p.bg, p.on(r), 0.5 + 0.5 * self.pulse())
                } else {
                    p.muted
                };
                if hot {
                    let f = self.flash(d.from);
                    if f > 0. {
                        b.fill(x, yy, n, mix(p.bg, p.on(r), 0.35 * f));
                    }
                }
                b.put(x + 2, yy, "●", c);
                b.ink(x + 4, yy, r, p.text, hot);
                b.right(
                    x + n,
                    yy,
                    &format!("{} {}", d.app, span(self.now - d.from)),
                    if hot { p.on(r) } else { p.app(&d.app) },
                );
            } else {
                b.put(x + 2, yy, "○", p.faint);
                b.put(x + 4, yy, r, p.muted);
                b.right(
                    x + n,
                    yy,
                    sight,
                    if sight == "none seen" {
                        p.muted
                    } else {
                        p.faint
                    },
                );
            }
        }
        y + SENSES.len() + 2
    }

    fn gauges(&self, b: &mut Canvas, x: usize, y: usize, n: usize) -> usize {
        let p = palette();
        let h = &self.snap.hardware;
        let temp = h
            .sensors
            .iter()
            .find(|m| m.name.contains("Package"))
            .map_or("", |m| m.value.as_str());
        self.section(b, x, y, n, "System", temp);
        let part = |a: u64, b: u64| a as f64 / b.max(1) as f64;
        let cpu = h.cpu.unwrap_or(0.) / 100.;
        let gpu = h.gpu.unwrap_or(0.) / 100.;
        let disk = (h.disk_used.unwrap_or(0), h.disk_total.unwrap_or(0));
        let list = [
            ("CPU", cpu, format!("{:.0}%", cpu * 100.), p.heat(cpu)),
            (
                "Memory",
                part(h.ram_used, h.ram_total),
                amount(h.ram_used as f64),
                p.ram,
            ),
            ("GPU", gpu, format!("{:.0}%", gpu * 100.), p.heat(gpu)),
            (
                "Swap",
                part(h.swap_used, h.swap_total),
                amount(h.swap_used as f64),
                p.ram,
            ),
            ("Disk", part(disk.0, disk.1), amount(disk.0 as f64), p.ram),
        ];
        for (i, (name, v, text, color)) in list.into_iter().enumerate() {
            b.put(x + 2, y + 1 + i, name, p.muted);
            self.bar(
                b,
                (x + 11, y + 1 + i, n.saturating_sub(18)),
                &format!("sys {name}"),
                v,
                color,
            );
            b.right(x + n, y + 1 + i, &text, p.text);
        }
        y + 7
    }

    fn traffic(&self, b: &mut Canvas, (x, y, n, h): (usize, usize, usize, usize)) {
        let p = palette();
        self.section(b, x, y, n, "Traffic", "20s");
        let [.., rx, tx] = &self.load;
        let now = |s: &Series| format!("{}/s", amount(recent(s, self.now)));
        let e = b.bold(x + 2, y + 1, "↓ ", p.rx);
        let e = b.bold(e, y + 1, &now(rx), p.rx);
        let e = b.bold(e + 3, y + 1, "↑ ", p.tx);
        b.bold(e, y + 1, &now(tx), p.tx);
        let half = h.saturating_sub(2) / 2;
        let (a, c) = (self.peak("rx", rx, 20.), self.peak("tx", tx, 20.));
        let (x, n) = (x + 2, n - 2);
        self.wave(b, (x, y + 2, n, half), rx, 20., a, &|_| p.rx, false, true);
        self.wave(
            b,
            (x, y + 2 + half, n, half),
            tx,
            20.,
            c,
            &|_| p.tx,
            true,
            true,
        );
    }

    fn feed(&self, b: &mut Canvas, (x, y, n, h): (usize, usize, usize, usize)) {
        let p = palette();
        self.section(b, x, y, n, "Activity", "");
        if self.notes.is_empty() {
            b.put(x + 2, y + 1, "Nothing new yet", p.faint);
        }
        for (i, e) in self.notes.iter().take(h.saturating_sub(1)).enumerate() {
            let yy = y + 1 + i;
            let f = self.flash(e.at);
            let old = (i as f64 / h as f64 * 0.5).min(0.5); // older lines recede
            if f > 0. {
                b.fill(
                    x,
                    yy,
                    n,
                    mix(
                        p.bg,
                        if e.tone == Normal {
                            p.accent
                        } else {
                            p.tone(e.tone)
                        },
                        0.25 * f,
                    ),
                );
            }
            let end = b.put(
                x + 2,
                yy,
                &data::clock(e.stamp)[..5],
                mix(p.muted, p.bg, old),
            ) + 1;
            let end = match e.app.as_str() {
                "" => end,
                app => b.fit(end, yy, 14, app, mix(p.app(app), p.bg, old), false) + 1,
            };
            let again = match e.times {
                1 => String::new(),
                n => format!(" ×{n}"),
            };
            b.right(x + n, yy, &again, mix(p.muted, p.bg, old));
            let c = p.tone(e.tone);
            b.fit(
                end,
                yy,
                (x + n).saturating_sub(end + width(&again)),
                &e.text,
                mix(c, p.bg, old),
                e.tone != Normal,
            );
        }
    }

    /// Apps above, connections below. The details of one take the place of the other.
    pub fn overview(&self, b: &mut Canvas) {
        let (lw, rows, bottom) = (self.main(b.w), b.h - 4, b.h - 2);
        let open = |slot: usize| {
            let on = f64::from(u8::from(self.open[slot]));
            self.tween(&format!("open {slot}"), on, 0.24, 0.)
        };
        let (apps, links) = (open(OVERVIEW), open(NETWORK));
        if rows < 16 {
            // Room for one table only: the one with the cursor.
            let part = if self.tab == 0 { apps } else { links };
            let full = 8.min(rows);
            let panel = (part * full as f64).round() as usize;
            let left = rows.saturating_sub(panel + usize::from(panel > 0));
            if self.tab == 0 {
                self.app_table(b, (0, 2, lw, left));
            } else {
                self.conn_table(b, (2, left, lw), true);
            }
            self.over(b, self.slot(), (bottom - full, full, lw), panel);
            return;
        }
        let upper = rows / 2;
        let (above, below) = ((2, upper - 1, lw), (2 + upper, rows - upper, lw));
        self.app_table(b, (0, above.0, lw, above.1));
        self.conn_table(b, below, true);
        for (slot, part, place) in [(OVERVIEW, apps, below), (NETWORK, links, above)] {
            let panel = (part * place.1 as f64).round() as usize;
            self.over(b, slot, place, panel);
        }
    }

    /// Details growing from the lower edge of their place until they fill it.
    fn over(&self, b: &mut Canvas, slot: usize, (y, h, w): (usize, usize, usize), panel: usize) {
        if panel == 0 {
            return;
        }
        let top = y + h - panel;
        b.floor = y + h;
        for yy in top..y + h {
            b.clear(0, yy, w); // the glow of a row below it must not shine through
        }
        if slot == OVERVIEW {
            self.details(b, (0, top, w, h));
        } else {
            self.leaf(b, (0, top, w, h), self.link(&self.pick[NETWORK]));
        }
        b.floor = b.h;
    }

    pub fn network(&self, b: &mut Canvas) {
        let lw = self.main(b.w);
        let sheet = self.sheet(b, (0, lw), self.link(&self.pick[NETWORK]));
        self.conn_table(b, (2, (b.h - 4).saturating_sub(sheet), lw), false);
    }

    fn conn_table(&self, b: &mut Canvas, (y, h, lw): (usize, usize, usize), half: bool) {
        let p = palette();
        let rows = self.conn_rows();
        let open = rows.iter().filter(|r| r.1.gone.is_none()).count();
        let note = format!("{open} open");
        if half {
            self.half(b, (y, lw), 1, &note);
        } else {
            self.sections(b, lw, &note);
        }
        let top = y + 1;
        let end = lw;
        let tr = end - 15;
        let trend = lw >= 100;
        let age = if trend { tr - 12 } else { tr };
        let st = age - 22;
        let remote = 22.min(lw / 4);
        let at = |x: usize| (x, top, NETWORK);
        self.head(b, at(2), "App", 'A', 5);
        self.head(b, at(remote), "Remote", 'm', remote + 6);
        self.head(b, at(st), "State", 'S', st + 5);
        self.head(b, at(age - 3), "Age", 'e', age - 4);
        if trend {
            b.bold(tr - 10, top, "Last 30s", p.muted);
        }
        self.flow_head(b, end, top, NETWORK);
        let room = h.saturating_sub(2);
        let at = rows.iter().position(|r| r.0 == self.pick[NETWORK]);
        let skip = self.scroll(NETWORK, rows.len(), at.unwrap_or(0), room);
        for (j, (key, c, app, r)) in rows.iter().skip(skip).take(room).enumerate() {
            let y = top + 1 + j;
            let dying = self.row(b, (0, y, lw), key, c.born, c.gone);
            let soft = |x: Color| mix(x, p.bg, dying.map_or(0., |t| 0.45 + 0.4 * t));
            let known = *app != "unknown";
            b.fit(
                2,
                y,
                remote - 3,
                if known { app } else { "-" },
                soft(if known { p.app(app) } else { p.faint }),
                self.slot() == NETWORK && *key == self.pick[NETWORK],
            );
            let e = b.fit(
                remote,
                y,
                st.saturating_sub(remote + 5),
                r,
                soft(if known { p.rx } else { p.muted }),
                false,
            );
            if c.sockets > 1 {
                b.put(e + 1, y, &format!("×{}", c.sockets), soft(p.muted));
            }
            if let Some(g) = c.gone {
                b.put(st, y, "closed", soft(p.err));
                b.right(
                    end,
                    y,
                    &format!("{}s left", (LINGER - (self.now - g)).ceil().max(0.)),
                    soft(mix(p.warn, p.err, dying.unwrap())),
                );
                continue;
            }
            let e = b.put(st, y, &c.proto, p.muted);
            b.put(
                e + 1,
                y,
                &c.state.to_lowercase().replace('_', " "),
                if c.state == "ESTABLISHED" {
                    p.ok
                } else {
                    p.muted
                },
            );
            let old = if c.born == BEFORE {
                format!("{}+", span(self.watched()))
            } else {
                span(self.now - c.born)
            };
            b.right(age, y, &old, p.muted);
            if trend {
                self.trend(b, (tr - 10, y, 10), &c.trend, 2048., p.rx);
            }
            self.rates(b, end, y, c.rx, c.tx);
        }
    }

    /// Beside every table of a page, whichever section is open.
    pub fn sidebar(&self, b: &mut Canvas) {
        let x = self.main(b.w) + 3;
        if x > b.w {
            return;
        }
        for y in 2..b.h - 2 {
            b.put(x - 2, y, "│", palette().faint);
        }
        let n = b.w - x;
        match self.page {
            OVERVIEW => self.machine(b, x, n),
            PROCESSES => self.portrait(b, x, n),
            _ => self.sockets(b, x, n),
        }
    }

    fn machine(&self, b: &mut Canvas, x: usize, n: usize) {
        let bottom = b.h - 2;
        let mut y = self.senses(b, x, 2, n);
        y = self.gauges(b, x, y, n);
        let left = bottom.saturating_sub(y);
        if left >= 5 {
            let th = if left >= 12 { 8 } else { left };
            self.traffic(b, (x, y, n, th));
            if left >= 12 {
                self.feed(b, (x, y + th + 1, n, left - th - 1));
            }
        }
    }

    fn sockets(&self, b: &mut Canvas, x: usize, n: usize) {
        let (h, p) = (b.h - 1, palette());
        self.traffic(b, (x, 2, n, 10));
        let mut y = 13;
        let mut states: BTreeMap<&str, usize> = BTreeMap::new();
        for c in &self.snap.connections {
            *states.entry(&c.state).or_default() += 1;
        }
        let most = states.values().copied().max().unwrap_or(1);
        self.section(
            b,
            x,
            y,
            n,
            "Sockets",
            &self.snap.connections.len().to_string(),
        );
        for (s, k) in states {
            y += 1;
            let c = if s == "ESTABLISHED" {
                p.ok
            } else if s == "LISTEN" {
                p.rx
            } else {
                p.muted
            };
            b.put(x + 2, y, &s.to_lowercase().replace('_', " "), p.muted);
            self.bar(
                b,
                (x + 15, y, n - 20),
                &format!("state {s}"),
                k as f64 / most as f64,
                c,
            );
            b.right(x + n, y, &k.to_string(), p.text);
        }
        y += 2;
        if y + 3 < h {
            self.section(b, x, y, n, "Listening Ports", "");
            let local = |a: &str| a.starts_with("127.") || a.starts_with("[::1]");
            let open: Vec<_> = self
                .snap
                .connections
                .iter()
                .filter(|c| c.state == "LISTEN" && !local(&c.local))
                .collect();
            for c in open {
                y += 1;
                if y >= h - 1 {
                    break;
                }
                b.fit(x + 2, y, n - 16, &c.local, p.text, false);
                let app = if c.app.is_empty() { "-" } else { &c.app };
                b.right(
                    x + n,
                    y,
                    &app.chars().take(13).collect::<String>(),
                    if c.app.is_empty() {
                        p.faint
                    } else {
                        p.app(app)
                    },
                );
            }
        }
    }

    pub fn graphs(&self, b: &mut Canvas) {
        let (w, h, p) = (b.w, b.h - 1, palette());
        let [cpu, ram, gpu, rx, tx] = &self.load;
        let last = |s: &Series| recent(s, self.now);
        let top = (h - 4) / 2;
        // Traffic: download up, upload down, each with its own scale.
        self.section(b, 0, 2, w, "Network Usage", "60s");
        let (a, c) = (self.peak("rx2", rx, 60.), self.peak("tx2", tx, 60.));
        let (gx, gw) = (8, w - 8);
        let half = top.saturating_sub(4) / 2;
        let mid = 4 + half;
        let line = |b: &mut Canvas, y: usize, t: &str, s: &Series, c: Color| {
            let e = b.bold(gx, y, &format!("{t} {}/s", amount(last(s))), c);
            let peak = s.iter().map(|v| v.1).fold(0., f64::max);
            b.put(e + 2, y, &format!("peak {}/s", amount(peak)), p.muted);
        };
        line(b, 3, "↓", rx, p.rx);
        self.wave(b, (gx, 4, gw, half), rx, 60., a, &|_| p.rx, false, false);
        self.wave(
            b,
            (gx, mid + 1, gw, half),
            tx,
            60.,
            c,
            &|_| p.tx,
            true,
            false,
        );
        line(b, mid + 1 + half, "↑", tx, p.tx);
        for y in 4..mid + 1 + half {
            b.put(gx - 1, y, "│", p.faint);
        }
        b.put(gx - 1, mid, &format!("┼{}", "─".repeat(gw)), p.faint);
        for (f, t) in [(0.0, " 60s "), (0.5, " 30s ")] {
            let at = gx + (f * gw as f64) as usize;
            b.put(if f == 0. { at } else { at - t.len() / 2 }, mid, t, p.muted);
        }
        b.put(gx + gw - 4, mid, " now", p.muted);
        b.right(gx - 2, 4, &amount(a), p.muted);
        b.right(gx - 2, mid, "0", p.muted);
        b.right(gx - 2, mid + half, &amount(c), p.muted);
        // Three loads side by side, always on an honest 0-100 scale.
        let y = mid + half + 3;
        let thirds = grid(3, 3, 0, w, 2);
        let gh = (h.saturating_sub(y) / 2).saturating_sub(2).max(2);
        for (i, (t, s, c)) in [
            ("CPU", cpu, p.heat(last(cpu) / 100.)),
            ("Memory", ram, p.ram),
            ("GPU", gpu, p.ok),
        ]
        .into_iter()
        .enumerate()
        {
            let (_, x, n) = thirds[i];
            self.section(b, x, y, n, t, &format!("{:.0}%", last(s)));
            self.wave(
                b,
                (x + 2, y + 1, n - 2, gh),
                s,
                60.,
                100.,
                &|_| c,
                false,
                false,
            );
        }
        let y = y + gh + 2;
        let room = (h - 1).saturating_sub(y + 1);
        let n = w / 2 - 1;
        let sum: f64 = self.apps.values().map(|a| a.cpu).sum::<f64>().max(1.);
        let mut v: Vec<_> = self
            .apps
            .iter()
            .map(|(k, a)| (k, a.cpu / sum, format!("{:.1}%", a.cpu)))
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.share(b, (0, y, n), "CPU Usage", "cpu", &v[..v.len().min(room)]);
        let all = self.snap.hardware.ram_total.max(1) as f64;
        let mut v: Vec<_> = self
            .apps
            .iter()
            .map(|(k, a)| (k, a.ram as f64 / all, amount(a.ram as f64)))
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.share(
            b,
            (n + 2, y, w - n - 2),
            "Memory Usage",
            "ram",
            &v[..v.len().min(room)],
        );
    }

    fn share(
        &self,
        b: &mut Canvas,
        (x, y, n): (usize, usize, usize),
        title: &str,
        key: &str,
        rows: &[(&String, f64, String)],
    ) {
        let p = palette();
        self.section(b, x, y, n, title, "");
        for (i, (name, v, text)) in rows.iter().enumerate() {
            b.fit(x + 2, y + 1 + i, 16, name, p.app(name), false);
            self.bar(
                b,
                (x + 20, y + 1 + i, n.saturating_sub(29)),
                &format!("{key} {name}"),
                *v,
                p.app(name),
            );
            b.right(x + n, y + 1 + i, text, p.text);
        }
    }

    pub fn privacy(&self, b: &mut Canvas) {
        let (w, h, p) = (b.w, b.h - 1, palette());
        let secs = 600.;
        self.section(b, 0, 2, w, "Device Usage", "10m");
        let (gx, gw) = (18, w - 18 - 23);
        let col = |t: f64| {
            ((1. - (self.now - t) / secs).clamp(0., 1.) * (gw - 1) as f64).round() as usize
        };
        let loose = if h >= 34 && !self.open[PRIVACY] {
            2.
        } else {
            1.
        };
        let gap = self.tween("gap", loose, 0.24, loose);
        for (i, r) in SENSES.iter().enumerate() {
            let y = 4 + (i as f64 * gap).round() as usize;
            let held = self.held(r);
            let hot = held.is_some_and(|d| !calm(r, &d.app));
            let c = if hot {
                mix(p.bg, p.on(r), 0.5 + 0.5 * self.pulse())
            } else {
                p.muted
            };
            b.put(
                2,
                y,
                if held.is_some() { "●" } else { "○" },
                if held.is_some() { c } else { p.faint },
            );
            b.ink(4, y, r, if held.is_some() { p.text } else { p.muted }, hot);
            b.put(gx, y, &"·".repeat(gw), p.faint);
            let seen = |d: &&Device| d.to.is_none_or(|t| t > self.now - secs);
            for d in self
                .devices
                .iter()
                .filter(|d| d.resource == *r)
                .filter(seen)
            {
                let (l, e) = (col(d.from), col(d.to.unwrap_or(self.now)));
                let tone = if calm(r, &d.app) {
                    p.app(&d.app)
                } else {
                    p.on(r)
                };
                for x in l..=e {
                    let t = (x - l + 1) as f64 / (e - l + 1) as f64;
                    b.put(
                        gx + x,
                        y,
                        if x == e && d.to.is_none() {
                            "█"
                        } else {
                            "━"
                        },
                        mix(p.bg, tone, 0.45 + 0.55 * t),
                    );
                }
            }
            let t = held.map_or_else(
                || self.sight(r).into(),
                |d| format!("{} · {}", d.app, span(self.now - d.from)),
            );
            b.right(
                w,
                y,
                &t,
                if hot {
                    p.on(r)
                } else if held.is_some() {
                    p.text
                } else {
                    p.muted
                },
            );
        }
        let y = 4 + (SENSES.len() as f64 * gap).round() as usize;
        for (f, t) in [(0., "10m"), (0.5, "5m"), (1., "now")] {
            let x = gx + (f * gw as f64) as usize;
            let x = if f == 0.5 {
                x - t.len() / 2
            } else {
                x.min(gx + gw - t.len())
            };
            b.put(x, y, t, p.muted);
        }
        let y = y + 2;
        let n = w / 2 + 1;
        self.overlook(b, (0, y, n - 2, (h - 1).saturating_sub(y)), true);
        self.section(b, n, y, w - n, "History", "");
        for (i, d) in self
            .devices
            .iter()
            .rev()
            .take((h - 2).saturating_sub(y))
            .enumerate()
        {
            let yy = y + 1 + i;
            let e = b.fit(n + 2, yy, 16, &d.app, p.app(&d.app), false);
            b.fit(
                e + 1,
                yy,
                (w - 7).saturating_sub(e + 1),
                &format!(
                    "{} · {} via {}",
                    d.resource.to_lowercase(),
                    d.status,
                    d.source
                ),
                p.muted,
                false,
            );
            b.right(
                w,
                yy,
                &span(d.to.unwrap_or(self.now) - d.from),
                if d.to.is_none() { p.ok } else { p.muted },
            );
        }
        self.sheet(b, (0, w), Some(self.about(&self.pick[PRIVACY])));
    }

    /// One box per thing being watched, outlined by how well it can be seen. A device in use
    /// turns green. The chosen box explains itself below. Short windows get one line each.
    fn overlook(&self, b: &mut Canvas, (x, y, n, h): (usize, usize, usize, usize), senses: bool) {
        let p = palette();
        self.section(b, x, y, n, "Overlook", "");
        let all = self.sources(senses);
        let room = h.saturating_sub(1);
        let mut cells = grid(all.len(), ((n + 1) / 18).min(4), x, n, 1);
        let boxed = cells.last().is_some_and(|c| (c.0 + 1) * 3 <= room);
        if !boxed {
            cells = grid(all.len(), n / 19, x, n, 1);
        }
        let bh = if boxed { 3 } else { 1 };
        for (i, s) in all.iter().enumerate() {
            let (row, bx, bw) = cells[i];
            let by = y + 1 + row * bh;
            if by + bh > y + h {
                break;
            }
            let held = self.held(&s.name);
            let hot = held.filter(|d| !calm(&d.resource, &d.app));
            let (word, tone) = match s.state.as_str() {
                "ok" => ("visible", if senses { p.muted } else { p.ok }),
                "partial" => ("partial", if senses { p.muted } else { p.warn }),
                "disabled" => ("off", p.faint),
                _ => ("hidden", p.faint),
            };
            let tone = if hot.is_some() {
                mix(p.bg, p.on(&s.name), 0.5 + 0.5 * self.pulse())
            } else {
                tone
            };
            let on = self.pick[self.page] == s.name;
            for yy in by..by + bh {
                self.row_hits
                    .borrow_mut()
                    .push((bx, bw, yy, s.name.clone()));
            }
            if !boxed {
                b.put(bx + 2, by, if on { "◆" } else { "●" }, tone);
                b.fit(
                    bx + 4,
                    by,
                    bw - 5,
                    title(&s.name),
                    if on { p.accent } else { p.text },
                    on,
                );
                let head = self.heads.get(&s.name).map_or("", String::as_str);
                let left = bw.saturating_sub(7 + width(title(&s.name)));
                if width(head) <= left {
                    b.right(bx + bw - 1, by, head, p.muted);
                }
                continue;
            }
            let e = bw - 1;
            let glow = self.glow(&s.name);
            let edge = if on {
                p.accent
            } else if hot.is_some() {
                tone
            } else {
                mix(mix(p.bg, tone, 0.6), p.accent, glow)
            };
            b.put(bx, by, &format!("╭{}╮", "─".repeat(e - 1)), edge);
            b.put(bx, by + 1, "│", edge);
            b.put(bx + e, by + 1, "│", edge);
            b.put(bx, by + 2, &format!("╰{}╯", "─".repeat(e - 1)), edge);
            let name = format!(" {} ", title(&s.name));
            let mid = |t: &str| bx + (bw - width(t).min(bw - 2)) / 2;
            b.fit(
                mid(&name),
                by,
                e - 1,
                &name,
                if on { p.accent } else { p.text },
                true,
            );
            let text = self.heads.get(&s.name).map_or(word, String::as_str);
            b.fit(
                mid(text),
                by + 1,
                e - 1,
                text,
                if hot.is_some() {
                    p.on(&s.name)
                } else if s.state == "unavailable"
                    || s.state == "disabled"
                    || (senses && held.is_none())
                {
                    p.faint
                } else {
                    p.text
                },
                hot.is_some(),
            );
        }
        if self.open[self.page] {
            return;
        }
        let yy = y + 2 + cells.last().map_or(0, |c| c.0 + 1) * bh;
        let name = if senses {
            &self.pick[PRIVACY]
        } else {
            &self.side[1]
        };
        self.glance(
            b,
            (x + 2, yy, n - 2, (y + h).saturating_sub(yy)),
            &self.about(name),
        );
    }

    /// One card per part of the machine. Its colour is its temperature: the outline, the last
    /// minute as a graph, and a line with one segment per sensor. The chosen card lists them.
    fn heat_cards(&self, b: &mut Canvas, (x, y, n, h): (usize, usize, usize, usize)) {
        const COLD: f64 = 20.;
        let p = palette();
        self.section(b, x, y, n, "Temperatures", "60s");
        let cells = grid(self.parts.len(), ((n + 1) / 18).min(4), x, n, 1);
        let rows = cells.last().map_or(1, |c| c.0 + 1);
        let ch = (h.saturating_sub(1).min(12) / rows).clamp(3, 6);
        for ((name, part), (row, bx, w)) in self.parts.iter().zip(cells) {
            let by = y + 1 + row * ch;
            if by + ch > y + h {
                break;
            }
            let key = format!("heat:{name}");
            let on = self.pick[SYSTEM] == key;
            let v = part.sensors[0].1;
            let now = self.tween(&key, v, 0.8, v);
            let tone = p.temp(now);
            let glow = self.glow(&key);
            let edge = if on {
                p.accent
            } else {
                mix(mix(p.bg, tone, 0.6), p.accent, glow)
            };
            for yy in by..by + ch {
                self.row_hits.borrow_mut().push((bx, w, yy, key.clone()));
                b.put(bx, yy, "│", edge);
                b.put(bx + w - 1, yy, "│", edge);
            }
            b.put(bx, by, &format!("╭{}╮", "─".repeat(w - 2)), edge);
            b.put(bx, by + ch - 1, &format!("╰{}╯", "─".repeat(w - 2)), edge);
            b.bold(
                bx + 1,
                by,
                &format!(" {name} "),
                if on { p.accent } else { p.text },
            );
            let past = value(&part.trend, self.now - 20.).unwrap_or(v);
            let way = if v > past + 1.5 {
                "▲ "
            } else if v < past - 1.5 {
                "▼ "
            } else {
                ""
            };
            let text = format!(" {way}{now:.0}° ");
            b.bold(bx + w - 1 - width(&text), by, &text, tone);
            let (low, high) = (
                format!(" {:.0}° ", part.low),
                format!(" {:.0}° ", part.high),
            );
            b.put(bx + 1, by + ch - 1, &low, p.temp(part.low));
            b.put(
                bx + w - 1 - width(&high),
                by + ch - 1,
                &high,
                p.temp(part.high),
            );
            let line = usize::from(ch > 4);
            let heat: Series = part
                .trend
                .iter()
                .rev()
                .take(70)
                .rev()
                .map(|(t, v)| (*t, v - COLD))
                .collect();
            self.wave(
                b,
                (bx + 2, by + 1, w - 4, ch - 2 - line),
                &heat,
                60.,
                80.,
                &|v| p.temp(v + COLD),
                false,
                false,
            );
            if line == 1 {
                for k in 0..w - 4 {
                    b.put(
                        bx + 2 + k,
                        by + ch - 2,
                        "━",
                        p.temp(part.sensors[k * part.sensors.len() / (w - 4)].1),
                    );
                }
            }
        }
        if self.open[SYSTEM] {
            return;
        }
        let Some(part) = self.side[0]
            .strip_prefix("heat:")
            .and_then(|n| self.parts.get(n))
        else {
            return;
        };
        let from = y + 3 + rows * ch;
        let e = b.bold(x + 2, from - 1, &self.side[0][5..], p.text) + 1;
        let many = part.sensors.len();
        b.put(
            e,
            from - 1,
            &format!("{many} sensor{}", if many == 1 { "" } else { "s" }),
            p.muted,
        );
        for (i, (_, cx, cw)) in grid(part.sensors.len().next_multiple_of(3), 3, x + 2, n - 2, 3)
            .into_iter()
            .enumerate()
        {
            let (Some((name, v)), yy) = (part.sensors.get(i), from + i / 3) else {
                break;
            };
            if yy >= y + h {
                break;
            }
            let e = b.fit(cx, yy, cw - 5, name, p.muted, false) + 1;
            b.put(e, yy, &"·".repeat((cx + cw).saturating_sub(e + 4)), p.faint);
            b.right(cx + cw, yy, &format!("{v:.0}°"), p.temp(*v));
        }
    }

    pub fn system(&self, b: &mut Canvas) {
        let (w, h, p) = (b.w, b.h - 1, palette());
        let hw = &self.snap.hardware;
        let load: Vec<_> = hw.load.iter().map(|v| format!("{v:.2}")).collect();
        let n = w / 2 - 1;
        self.section(b, 0, 2, n, "Cores", &hw.cores.len().to_string());
        let per = hw.cores.len().div_ceil(2).max(1);
        let halves = grid(2, 2, 2, n - 2, 3);
        for (i, v) in hw.cores.iter().enumerate() {
            let ((_, x, n), y) = (halves[i / per], 3 + i % per);
            b.put(x, y, &format!("{i:>2}"), p.muted);
            self.bar(
                b,
                (x + 3, y, n.saturating_sub(8)),
                &format!("core {i}"),
                v / 100.,
                p.heat(v / 100.),
            );
            b.right(x + n, y, &format!("{v:.0}%"), p.text);
        }
        let x = n + 2;
        self.gauges(b, x, 2, w - x);
        let io = format!(
            "{}/s read · {}/s written",
            amount(hw.read_bps.unwrap_or(0) as f64),
            amount(hw.write_bps.unwrap_or(0) as f64)
        );
        for (i, (k, v)) in [
            ("Disk I/O", io),
            ("Load", load.join("  ")),
            ("Uptime", span(hw.uptime as f64)),
        ]
        .into_iter()
        .enumerate()
        {
            b.put(x + 2, 8 + i, k, p.muted);
            b.right(w, 8 + i, &v, p.text);
        }
        let y = 4 + per.max(8);
        let left = (h - 1).saturating_sub(y);
        self.heat_cards(b, (0, y, n, left));
        self.overlook(b, (x, y, w - x, left), false);
        let heat = self.pick[SYSTEM]
            .strip_prefix("heat:")
            .and_then(|n| self.parts.get(n).map(|part| (n, part)));
        self.sheet(
            b,
            (0, w),
            Some(heat.map_or_else(
                || self.about(&self.pick[SYSTEM]),
                |(n, part)| {
                    Panel {
                        title: n.into(),
                        label: "temperature",
                        head: format!("{:.0}°", part.sensors[0].1),
                        graph: vec![(&part.trend, p.temp(part.sensors[0].1))],
                        max: Some(100.),
                        who: vec![],
                        facts: part
                            .sensors
                            .iter()
                            .map(|(s, v)| bar_of(s, format!("{v:.0}°"), p.temp(*v), *v, 100.))
                            .collect(),
                    }
                },
            )),
        );
    }
}
