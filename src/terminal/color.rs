//! Colours come from the terminal. The 16 solid ones are sent by number, so the terminal paints
//! them and any theme change shows at once. Shades are blended from its real colours, which are
//! asked for again and again, so those follow too. `theme.json` can replace any of them.
use super::Style;
use std::{
    cell::Cell,
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::Duration,
};

pub type Rgb = (u8, u8, u8);
pub(super) type Slots = HashMap<u8, Rgb>;
pub(super) const FG: u8 = 16;
pub(super) const BG: u8 = 17;
const EXACT: u8 = 18;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub(super) slot: u8,
    pub(super) rgb: Rgb,
    /// A dimmed solid colour, for when the real colours are unknown and cannot be blended.
    pub(super) weak: bool,
}
impl Color {
    pub(super) const TEXT: Self = Self {
        slot: FG,
        rgb: (0, 0, 0),
        weak: false,
    };
    fn exact(rgb: Rgb) -> Self {
        Self {
            slot: EXACT,
            rgb,
            weak: false,
        }
    }
}

/// How one cell is painted. Without a background it keeps what is already there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub(super) fg: Color,
    pub(super) bg: Option<Color>,
    pub(super) bold: bool,
}
impl Ink {
    pub(super) const PLAIN: Self = Self {
        fg: Color::TEXT,
        bg: None,
        bold: false,
    };
}
impl From<Color> for Ink {
    fn from(fg: Color) -> Self {
        Self { fg, ..Self::PLAIN }
    }
}
impl From<Style> for Ink {
    fn from(style: Style) -> Self {
        let p = palette();
        Self {
            fg: p.tone(style),
            bg: (style == Style::Selected).then_some(p.select),
            bold: matches!(style, Style::Bold | Style::Accent | Style::Selected),
        }
    }
}

pub struct Palette {
    pub bg: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub accent: Color,
    pub ok: Color,
    pub warn: Color,
    pub err: Color,
    pub rx: Color,
    pub tx: Color,
    pub ram: Color,
    pub select: Color,
    pub strip: Color,
    apps: [Color; 8],
}

thread_local! {
    static RICH: Cell<bool> = const { Cell::new(false) };
    static CURRENT: Cell<Option<&'static Palette>> = const { Cell::new(None) };
}
/// Whether the real colours are known, so shades can be blended.
pub fn rich() -> bool {
    RICH.get()
}
pub fn palette() -> &'static Palette {
    CURRENT.get().unwrap_or_else(|| {
        apply(&Slots::new(), &HashMap::new());
        CURRENT.get().unwrap()
    })
}
/// Themes change a few times a day at most, so an old palette is simply left behind.
pub(super) fn apply(known: &Slots, custom: &HashMap<String, Rgb>) {
    RICH.set(complete(known) && std::env::var_os("OVERTOP_ANSI").is_none());
    CURRENT.set(Some(Box::leak(Box::new(Palette::new(known, custom)))));
}
pub(super) fn complete(slots: &Slots) -> bool {
    (1..=8).chain([FG, BG]).all(|s| slots.contains_key(&s))
}

pub fn mix(a: Color, b: Color, t: f64) -> Color {
    let t = t.clamp(0., 1.);
    if t == 0. || t == 1. {
        return if t == 0. { a } else { b };
    }
    if !rich() {
        let (c, part) = if a.slot == BG {
            (b, t)
        } else if b.slot == BG {
            (a, 1. - t)
        } else {
            return if t < 0.5 { a } else { b };
        };
        return Color {
            weak: c.weak || part < 0.67,
            ..c
        };
    }
    let f = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round() as u8;
    Color::exact((
        f(a.rgb.0, b.rgb.0),
        f(a.rgb.1, b.rgb.1),
        f(a.rgb.2, b.rgb.2),
    ))
}

impl Palette {
    fn new(known: &Slots, custom: &HashMap<String, Rgb>) -> Self {
        let slot = |slot: u8| Color {
            slot,
            rgb: known.get(&slot).copied().unwrap_or_default(),
            weak: false,
        };
        let role =
            |name: &str, plain: Color| custom.get(name).map_or(plain, |&rgb| Color::exact(rgb));
        // The window's own background is never painted, only blended with.
        let bg = Color {
            rgb: custom.get("background").copied().unwrap_or(slot(BG).rgb),
            ..slot(BG)
        };
        let text = role("text", slot(FG));
        let shade = |t: f64, plain: Color| if rich() { mix(bg, text, t) } else { plain };
        let dim = Color { weak: true, ..text };
        Self {
            bg,
            text,
            muted: role("muted", shade(0.55, dim)),
            faint: role("faint", shade(0.22, slot(8))),
            accent: role("accent", slot(5)),
            ok: role("ok", slot(2)),
            warn: role("warning", slot(3)),
            err: role("danger", slot(1)),
            rx: role("download", slot(6)),
            tx: role("upload", slot(2)),
            ram: role("memory", slot(4)),
            select: role("selection", shade(0.17, slot(8))),
            strip: shade(0.07, bg),
            apps: [2, 3, 4, 5, 6, 12, 13, 14].map(slot),
        }
    }
    /// Every app keeps one colour everywhere.
    pub fn app(&self, name: &str) -> Color {
        let h = name
            .bytes()
            .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
        self.apps[(h >> 7) as usize % 8]
    }
    pub fn tone(&self, style: Style) -> Color {
        match style {
            Style::Normal | Style::Bold | Style::Selected => self.text,
            Style::Dim => self.muted,
            Style::Accent => self.accent,
            Style::Good => self.ok,
            Style::Warn => self.warn,
            Style::Bad => self.err,
            Style::Blue => self.rx,
            Style::Purple => self.tx,
        }
    }
    /// The colour of a device in use. Reading the keyboard is the one that means danger.
    pub fn on(&self, resource: &str) -> Color {
        if resource == "Input" {
            self.err
        } else {
            self.ok
        }
    }
    pub fn heat(&self, t: f64) -> Color {
        if t < 0.65 {
            mix(self.ok, self.warn, (t - 0.3) / 0.35)
        } else {
            mix(self.warn, self.err, (t - 0.65) / 0.3)
        }
    }
    /// Cool, normal, warm, hot.
    pub fn temp(&self, v: f64) -> Color {
        let stops = [
            (35., self.rx),
            (50., self.ok),
            (70., self.warn),
            (88., self.err),
        ];
        let i = stops.iter().rposition(|s| v >= s.0).unwrap_or(0).min(2);
        let (from, to) = (stops[i], stops[i + 1]);
        mix(from.1, to.1, (v - from.0) / (to.0 - from.0))
    }
}

// ------------------------------------------------------------ where colours come from

/// Ask for the text, background and 16 palette colours. Replies arrive between key presses.
pub(super) fn question() -> String {
    let mut ask: String = (0..16).map(|i| format!("\x1b]4;{i};?\x1b\\")).collect();
    ask.push_str("\x1b]10;?\x1b\\\x1b]11;?\x1b\\");
    ask
}
/// One reply, without its escape bytes: `4;1;rgb:eeee/5353/9696`.
pub(super) fn reply(text: &str) -> Option<(u8, Rgb)> {
    let (what, rgb) = text.split_once(";rgb:")?;
    let slot = match what {
        "10" => FG,
        "11" => BG,
        _ => what.strip_prefix("4;")?.parse().ok().filter(|n| *n < 16)?,
    };
    let v: Vec<u8> = rgb
        .split('/')
        .filter_map(|p| u8::from_str_radix(p.get(..2)?, 16).ok())
        .collect();
    let [r, g, b] = v[..] else { return None };
    Some((slot, (r, g, b)))
}

fn hex(text: &str) -> Option<Rgb> {
    let text = text.trim().trim_start_matches('#');
    if text.len() != 6 || !text.is_ascii() {
        return None;
    }
    let part = |i| u8::from_str_radix(&text[i..i + 2], 16).ok();
    Some((part(0)?, part(2)?, part(4)?))
}
/// The theme format that Ghostty and Renux share: `palette = 1=#ee5396`.
fn theme(text: &str) -> Slots {
    let mut found = Slots::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let entry = match key.trim() {
            "foreground" => Some((FG, value)),
            "background" => Some((BG, value)),
            "palette" => value
                .split_once('=')
                .and_then(|(n, c)| Some((n.trim().parse().ok().filter(|n| *n < 16)?, c))),
            _ => None,
        };
        if let Some((slot, rgb)) = entry.and_then(|(slot, c)| Some((slot, hex(c)?))) {
            found.insert(slot, rgb);
        }
    }
    found
}
/// A flat `theme.json`: every quoted name followed by a quoted `#rrggbb` is a colour.
fn custom(text: &str) -> HashMap<String, Rgb> {
    let words: Vec<_> = text.split('"').skip(1).step_by(2).collect();
    words
        .windows(2)
        .filter(|w| w[1].starts_with('#'))
        .filter_map(|w| Some((w[0].to_string(), hex(w[1])?)))
        .collect()
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct Files {
    pub slots: Slots,
    pub custom: HashMap<String, Rgb>,
}
/// Some terminals do not report their colours, Rex among them. Read the theme file of the app
/// around it instead, and again every second, because themes change while this runs.
pub(super) fn watch(json: PathBuf) -> mpsc::Receiver<Files> {
    let (tx, rx) = mpsc::channel();
    let spawn = std::thread::Builder::new().name("theme".into());
    let _ = spawn.spawn(move || {
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let home = std::env::home_dir().unwrap_or_default();
        let settings = home.join(".config/renux/settings.ini");
        let mut ghostty = None;
        let mut last = None;
        loop {
            let renux = read(&settings);
            let named = renux.lines().find_map(|l| l.strip_prefix("theme=file:"));
            let mut slots = named.map_or_else(Slots::new, |f| theme(&read(Path::new(f.trim()))));
            if !complete(&slots) {
                slots = ghostty.get_or_insert_with(ghostty_theme).clone();
            }
            let files = Files {
                slots,
                custom: custom(&read(&json)),
            };
            if last.as_ref() != Some(&files) {
                if tx.send(files.clone()).is_err() {
                    return;
                }
                last = Some(files);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    rx
}
fn ghostty_theme() -> Slots {
    let mut ask = Command::new("ghostty");
    ask.arg("+show-config");
    crate::command::output(&mut ask, 3000, 1 << 20).map_or_else(
        |_| Slots::new(),
        |text| theme(&String::from_utf8_lossy(&text)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_and_theme_files_agree_on_slots() {
        assert_eq!(reply("4;1;rgb:eeee/5353/9696"), Some((1, (238, 83, 150))));
        assert_eq!(reply("11;rgb:16/16/16"), Some((BG, (22, 22, 22))));
        for bad in [
            "4;16;rgb:1/2/3",
            "4;1;?",
            "52;c;data",
            "4;1;rgb:zz/00/00",
            "",
        ] {
            assert_eq!(reply(bad), None, "{bad}");
        }
        let found = theme("background = #161616\npalette = 1=#ee5396\npalette=99=#ffffff\nx");
        assert_eq!(
            found,
            Slots::from([(BG, (22, 22, 22)), (1, (238, 83, 150))])
        );
    }

    #[test]
    fn theme_json_replaces_only_what_it_names() {
        let mine = custom("{\n \"accent\": \"#ff8800\", \"note\": \"hi\",\n \"ok\": \"#00zz00\" }");
        assert_eq!(mine, HashMap::from([("accent".into(), (255, 136, 0))]));
        let p = Palette::new(&Slots::new(), &mine);
        assert_eq!(p.accent, Color::exact((255, 136, 0)));
        assert_eq!(p.ok.slot, 2);
    }

    #[test]
    fn shades_need_every_colour_and_follow_a_new_theme() {
        let slots = |bg| -> Slots {
            (0..=BG)
                .map(|s| (s, if s == BG { bg } else { (200, 200, 200) }))
                .collect()
        };
        apply(&Slots::from([(BG, (0, 0, 0))]), &HashMap::new());
        assert!(!rich() && palette().muted.weak);
        apply(&slots((0, 0, 0)), &HashMap::new());
        let dark = palette().muted;
        apply(&slots((100, 100, 100)), &HashMap::new());
        assert!(rich() && palette().muted != dark && !palette().muted.weak);
    }
}
