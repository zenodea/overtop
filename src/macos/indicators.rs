//! Who uses the screen or records system audio, from the log lines macOS writes when its own menu
//! bar indicators change. Only those lines are requested. Reading the log needs an admin account.
use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Stdio},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

const LINES: &str = r#"subsystem == "com.apple.controlcenter" AND category == "sensor-indicators" AND eventMessage BEGINSWITH "Sorted active attributions""#;
// The shell ends the reader once its own input closes, so nothing stays behind even after a crash.
const FOLLOW: &str =
    r#"/usr/bin/log stream --style compact --predicate "$0" & cat >/dev/null; kill $!"#;
pub(super) const SOURCE: &str = "Menu bar indicators";

/// Kind and app name: ("scr", "Sunshine"). scr is the screen, aud is system audio.
type Use = (String, String);

#[derive(Default)]
struct State {
    now: Vec<Use>,
    seen: Vec<Use>, // also what ended since the last sample
    ready: bool,    // the state before the start is known
    heard: bool,    // a newer line than that arrived
    ended: bool,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

struct Reader {
    child: Child,
    shared: Shared,
}

impl Drop for Reader {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub(super) struct Indicators(Option<Reader>);

fn parse(line: &str) -> Option<Vec<Use>> {
    let list = line.split_once("SystemStatus update: [")?.1;
    let list = list.trim_end().strip_suffix(']')?;
    if list.is_empty() {
        return Some(vec![]);
    }
    list.split(", [")
        .map(|item| {
            let (kind, app) = item.trim_start_matches('[').split_once("] ")?;
            let name = app.rsplit_once(" (").map_or(app, |v| v.0);
            Some((
                kind.into(),
                name.chars().filter(|c| !c.is_control()).collect(),
            ))
        })
        .collect()
}

impl State {
    fn set(&mut self, uses: Vec<Use>) {
        for one in &uses {
            if !self.seen.contains(one) {
                self.seen.push(one.clone());
            }
        }
        self.now = uses;
    }
}

impl Reader {
    fn start() -> Option<Self> {
        let mut child = Command::new("/bin/sh")
            .args(["-c", FOLLOW, LINES])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let lines = BufReader::new(child.stdout.take()?).lines();
        let shared = Shared::default();
        let live = shared.clone();
        thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                if let Some(uses) = parse(&line) {
                    let mut state = live.0.lock().unwrap();
                    state.heard = true;
                    state.set(uses);
                }
            }
            live.0.lock().unwrap().ended = true;
            live.1.notify_all();
        });
        // Something may have been in use before this started.
        let past = shared.clone();
        thread::spawn(move || {
            let mut cmd = Command::new("/usr/bin/log");
            cmd.args(["show", "--last", "1d", "--style", "compact"]);
            cmd.args(["--predicate", LINES]);
            let out = crate::command::output(&mut cmd, 15_000, 16 * 1024 * 1024);
            let mut state = past.0.lock().unwrap();
            if let (Ok(out), false) = (out, state.heard) {
                let text = String::from_utf8_lossy(&out);
                state.set(text.lines().rev().find_map(parse).unwrap_or_default());
            }
            state.ready = true;
            past.1.notify_all();
        });
        Some(Self { child, shared })
    }
}

impl Indicators {
    /// None when the log cannot be read.
    pub(super) fn sample(&mut self, enabled: bool) -> Option<Vec<Use>> {
        if !enabled {
            self.0 = None;
            return None;
        }
        if self.0.is_none() {
            self.0 = Reader::start();
        }
        let (state, changed) = &*self.0.as_ref()?.shared;
        // Only the first sample waits. If that is not enough, the answer comes with a later one.
        let mut state = changed
            .wait_timeout_while(state.lock().unwrap(), Duration::from_secs(2), |s| {
                !s.ready && !s.ended
            })
            .unwrap()
            .0;
        if state.ended || !state.ready {
            return None;
        }
        let now = state.now.clone();
        Some(std::mem::replace(&mut state.seen, now))
    }
}

/// The process behind the name an indicator shows.
pub(super) fn owner<'a>(s: &'a Snapshot, name: &str) -> Option<&'a Process> {
    let main = format!("/{name}.app/Contents/MacOS/");
    let mut all = s.processes.iter();
    all.clone()
        .find(|p| p.exe.contains(&main))
        .or_else(|| all.find(|p| p.name == name))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn one(kind: &str, name: &str) -> Use {
        (kind.into(), name.into())
    }
    #[test]
    fn indicator_lines() {
        let line = |v: &str| {
            parse(&format!(
                "2026-12-17 11:17:41.615 Df ControlCenter[940:2f7] [com.apple.controlcenter:sensor-indicators] Sorted active attributions from SystemStatus update: {v}"
            ))
        };
        assert_eq!(line("[]"), Some(vec![]));
        assert_eq!(
            line("[[aud] Sunshine (dev.lizardbyte.app.Sunshine), [scr] My App (2) (a.b)]"),
            Some(vec![one("aud", "Sunshine"), one("scr", "My App (2)")])
        );
        assert_eq!(line("[oops]"), None);
        assert_eq!(parse("Filtering the log data using \"...\""), None);
    }
    #[test]
    fn short_use_between_samples_is_kept_once() {
        let mut state = State::default();
        state.set(vec![one("scr", "a")]);
        state.set(vec![]);
        assert_eq!(state.seen, [one("scr", "a")]);
        assert!(state.now.is_empty());
    }
}
