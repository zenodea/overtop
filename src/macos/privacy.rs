//! Read-only HAL/CMIO status properties. No devices, stream buffers or taps are opened.
use super::*;
use std::{
    ffi::{CStr, c_char, c_void},
    ptr,
};

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[cfg_attr(target_os = "macos", link(name = "CoreAudio", kind = "framework"))]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        id: u32,
        addr: &Address,
        qlen: u32,
        q: *const c_void,
        size: &mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        id: u32,
        addr: &Address,
        qlen: u32,
        q: *const c_void,
        size: &mut u32,
        data: *mut u32,
    ) -> i32;
}

#[cfg_attr(target_os = "macos", link(name = "CoreMediaIO", kind = "framework"))]
unsafe extern "C" {
    fn CMIOObjectGetPropertyDataSize(
        id: u32,
        addr: &Address,
        qlen: u32,
        q: *const c_void,
        size: &mut u32,
    ) -> i32;
    fn CMIOObjectGetPropertyData(
        id: u32,
        addr: &Address,
        qlen: u32,
        q: *const c_void,
        size: u32,
        used: &mut u32,
        data: *mut u32,
    ) -> i32;
}

// <CoreGraphics/CGEventTypes.h> CGEventTapInformation.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Tap {
    id: u32,
    point: u32,
    options: u32,
    events: u64,
    pid: i32,
    target: i32,
    enabled: bool,
    latency: [f32; 3],
}

#[cfg_attr(
    target_os = "macos",
    link(name = "ApplicationServices", kind = "framework")
)]
unsafe extern "C" {
    fn CGGetEventTapList(max: u32, taps: *mut Tap, count: *mut u32) -> i32;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFRelease(object: *const c_void);
    fn PasteboardCreate(name: *const c_void, out: *mut *const c_void) -> i32;
    fn PasteboardSynchronize(pasteboard: *const c_void) -> u32;
}

/// Programs that asked macOS to pass them every key press. The keys themselves are not visible here.
fn input(s: &mut Snapshot) -> Option<()> {
    let mut taps = [Tap::default(); 256];
    let mut count = 0;
    // SAFETY: writes at most the given number of records.
    let rc = unsafe { CGGetEventTapList(taps.len() as u32, taps.as_mut_ptr(), &mut count) };
    if rc != 0 {
        return None;
    }
    for tap in taps.iter().take(count as usize).filter(|t| reads_keys(t)) {
        let pid = u32::try_from(tap.pid).ok().filter(|&pid| pid > 0);
        let app = pid.and_then(|p| s.process(p)).map(|p| p.name.clone());
        // kCGEventTapOptionListenOnly is 1; the default can also change or drop events.
        let device = match tap.options {
            1 => "Key presses · listens",
            _ => "Key presses · can change them",
        };
        s.access.push(Access {
            resource: "Input".into(),
            status: "open".into(),
            pid,
            app: app.unwrap_or_default(),
            device: device.into(),
            source: "Event taps".into(),
            permission: "unknown".into(),
            since: s.at,
        });
    }
    Some(())
}

/// Switched on, and interested in kCGEventKeyDown (10) or kCGEventKeyUp (11).
fn reads_keys(tap: &Tap) -> bool {
    tap.enabled && tap.events & (1 << 10 | 1 << 11) != 0
}

/// Notices that the clipboard changed. Never asks what is in it.
#[derive(Default)]
pub(super) struct Clipboard(Option<Pasteboard>);

struct Pasteboard(*const c_void);

impl Pasteboard {
    fn open(name: &CStr) -> Option<Self> {
        let mut board = ptr::null();
        // SAFETY: the name is copied (0x08000100 is UTF-8) and released again.
        let rc = unsafe {
            let name = CFStringCreateWithCString(ptr::null(), name.as_ptr(), 0x0800_0100);
            if name.is_null() {
                return None;
            }
            let rc = PasteboardCreate(name, &mut board);
            CFRelease(name);
            rc
        };
        if rc != 0 || board.is_null() {
            return None;
        }
        let board = Self(board);
        board.changed(); // what was there before is not a change
        Some(board)
    }
    /// Whether another program wrote to it since the last call.
    fn changed(&self) -> bool {
        unsafe { PasteboardSynchronize(self.0) & 1 != 0 } // kPasteboardModified
    }
}

impl Drop for Pasteboard {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

impl Clipboard {
    pub(super) fn sample(&mut self, s: &mut Snapshot, enabled: bool, events: &mut Vec<Event>) {
        if !enabled {
            self.0 = None;
            s.source("Clipboard", "disabled", "Privacy monitoring off");
            return;
        }
        if self.0.is_none() {
            self.0 = Pasteboard::open(c"com.apple.pasteboard.clipboard");
        }
        let Some(board) = &self.0 else {
            s.source("Clipboard", "unavailable", "No clipboard in this session");
            return;
        };
        if board.changed() {
            let mut e = Event::new(s.at, "system", "changed", "Clipboard changed");
            e.resource = "Clipboard".into();
            e.detail = "Something was copied; contents and source unknown".into();
            events.push(e);
        }
        s.source(
            "Clipboard",
            "partial",
            "Changes only; who copied and who reads it is invisible. No contents collected",
        );
    }
}

enum Api {
    Audio,
    Video,
}

impl Api {
    // All requested properties are UInt32s or arrays of UInt32 object IDs.
    fn property(&self, id: u32, key: &[u8; 4], scope: &[u8; 4]) -> Option<Vec<u32>> {
        let addr = Address {
            selector: u32::from_be_bytes(*key),
            scope: u32::from_be_bytes(*scope),
            element: 0,
        };
        let mut size = 0;
        let rc = unsafe {
            match self {
                Self::Audio => AudioObjectGetPropertyDataSize(id, &addr, 0, ptr::null(), &mut size),
                Self::Video => CMIOObjectGetPropertyDataSize(id, &addr, 0, ptr::null(), &mut size),
            }
        };
        if rc != 0 || size > 16384 || size % 4 != 0 {
            return None;
        }
        if size == 0 {
            return Some(vec![]);
        }
        let mut values = vec![0u32; size as usize / 4];
        let mut used = size;
        let rc = unsafe {
            match self {
                Self::Audio => AudioObjectGetPropertyData(
                    id,
                    &addr,
                    0,
                    ptr::null(),
                    &mut used,
                    values.as_mut_ptr(),
                ),
                Self::Video => CMIOObjectGetPropertyData(
                    id,
                    &addr,
                    0,
                    ptr::null(),
                    size,
                    &mut used,
                    values.as_mut_ptr(),
                ),
            }
        };
        if rc != 0 || used > size || used % 4 != 0 {
            return None;
        }
        values.truncate(used as usize / 4);
        Some(values)
    }

    fn value(&self, id: u32, key: &[u8; 4]) -> Option<u32> {
        self.property(id, key, b"glob")?.first().copied()
    }
}

/// Screen and system audio use. A missing log is not the same as nothing in use.
fn shown(s: &mut Snapshot, uses: &[(String, String)]) {
    let mut seen = vec![];
    for (kind, name) in uses {
        let (resource, device) = match kind.as_str() {
            "scr" => ("Screen", "Screen contents"),
            "aud" => ("System audio", "Sound of other apps"),
            _ => continue, // the microphone and camera have sources of their own
        };
        if seen.contains(&(resource, name)) {
            continue;
        }
        seen.push((resource, name));
        let owner = indicators::owner(s, name).map(|p| (p.pid, p.name.clone()));
        let (pid, app) = match owner {
            Some((pid, app)) => (Some(pid), app),
            None => (None, format!("{name} (reported)")),
        };
        s.access.push(Access {
            resource: resource.into(),
            status: "streaming".into(),
            pid,
            app,
            device: device.into(),
            source: indicators::SOURCE.into(),
            permission: "unknown".into(),
            since: s.at,
        });
    }
}

/// Recording the sound of other apps looks like microphone use to Core Audio. Any other indicator
/// of the app may be the microphone, so it then stays listed.
fn only_system_audio(s: &Snapshot, uses: &[(String, String)], pid: Option<u32>) -> bool {
    let mut kinds = uses
        .iter()
        .filter(|(_, name)| indicators::owner(s, name).map(|p| p.pid) == pid)
        .map(|(kind, _)| kind.as_str());
    pid.is_some() && kinds.clone().any(|k| k == "aud") && kinds.all(|k| matches!(k, "aud" | "scr"))
}

fn audio(s: &mut Snapshot, uses: &[(String, String)]) -> Option<()> {
    // kAudioHardwarePropertyProcessObjectList, kAudioProcessPropertyIsRunningInput, PID.
    let processes = Api::Audio.property(1, b"prs#", b"glob")?;
    let mut readable = processes.is_empty();
    for id in processes {
        let Some(active) = Api::Audio.value(id, b"piri") else {
            continue;
        };
        readable = true;
        if active != 1 {
            continue;
        }
        let pid = Api::Audio
            .value(id, b"ppid")
            .filter(|&pid| pid > 0 && pid <= i32::MAX as u32);
        if only_system_audio(s, uses, pid) {
            continue;
        }
        let app = pid
            .and_then(|p| s.process(p))
            .map(|p| p.name.clone())
            .unwrap_or_default();
        s.access.push(Access {
            resource: "Microphone".into(),
            status: "streaming".into(),
            pid,
            app,
            device: "Audio input (may be virtual)".into(),
            source: "CoreAudio".into(),
            permission: "unknown".into(),
            since: s.at,
        });
    }
    readable.then_some(())
}

fn video(s: &mut Snapshot) -> Option<()> {
    let mut readable = false;
    for id in Api::Video.property(1, b"dev#", b"glob")? {
        // Exclude output-only devices. "gone" is DeviceIsRunningSomewhere, not a PID.
        if Api::Video
            .property(id, b"stm#", b"inpt")
            .is_none_or(|inputs| inputs.is_empty())
        {
            continue;
        }
        let Some(active) = Api::Video.value(id, b"gone") else {
            continue;
        };
        readable = true;
        if active == 1 {
            s.access.push(Access {
                resource: "Camera".into(),
                status: "open".into(),
                device: format!("Video input #{id}"),
                source: "CoreMediaIO".into(),
                permission: "unknown".into(),
                since: s.at,
                ..Access::default()
            });
        }
    }
    readable.then_some(())
}

pub(super) fn sample(s: &mut Snapshot, enabled: bool, uses: Option<Vec<(String, String)>>) {
    let readable = uses.is_some();
    let uses = uses.unwrap_or_default();
    shown(s, &uses);
    let audio = enabled && audio(s, &uses).is_some();
    let video = enabled && video(s).is_some();
    let input = enabled && input(s).is_some();
    for (resource, api, available, detail, missing) in [
        (
            "Microphone",
            "CoreAudio",
            audio,
            "Active audio input by PID; may be virtual, muted or a helper. No permission inference",
            "CoreAudio process input status unavailable on this OS or session",
        ),
        (
            "Camera",
            "CoreMediaIO",
            video,
            "Video input device running somewhere; may be virtual. No app attribution or permission inference",
            "No readable CoreMediaIO video input device",
        ),
        (
            "Input",
            "Event taps",
            input,
            "Programs that receive every key press through an event tap; other ways to listen are invisible",
            "Event taps unavailable in this session",
        ),
    ] {
        let (state, detail) = if !enabled {
            ("disabled", "Privacy monitoring off")
        } else if available {
            ("partial", detail)
        } else {
            ("unavailable", missing)
        };
        s.source(resource, state, detail);
        s.source(api, state, detail);
    }
    for name in ["Screen", "System audio", indicators::SOURCE] {
        let (state, detail) = if !enabled {
            ("disabled", "Privacy monitoring off")
        } else if readable {
            (
                "partial",
                "Apps that macOS shows its own recording indicator for; single screenshots are not among them",
            )
        } else {
            (
                "unavailable",
                "Cannot read the indicator lines in the system log; this needs an admin account",
            )
        };
        s.source(name, state, detail);
    }
    if enabled {
        let detail = "No reliable system-wide access signal collected on macOS";
        s.source("Screenshot", "unavailable", detail);
    } else {
        s.source("Screenshot", "disabled", "Privacy monitoring off");
    }
}

#[cfg(test)]
#[test]
fn only_active_keyboard_taps_count() {
    assert_eq!(size_of::<Tap>(), 48);
    let tap = |events, enabled| Tap {
        events,
        enabled,
        ..Tap::default()
    };
    assert!(reads_keys(&tap(0x1c00, true)));
    assert!(!reads_keys(&tap(0x1c00, false)) && !reads_keys(&tap(0x0020_4000, true)));
}

#[cfg(test)]
#[test]
fn system_audio_is_not_the_microphone() {
    let mut s = Snapshot::default();
    s.processes.push(Process {
        pid: 7,
        name: "Sunshine".into(),
        exe: "/Applications/Sunshine.app/Contents/MacOS/Sunshine".into(),
        ..Process::default()
    });
    let one = |kind: &str, name: &str| (kind.to_string(), name.to_string());
    let mut uses = vec![
        one("scr", "Sunshine"),
        one("scr", "Sunshine"),
        one("aud", "Sunshine"),
        one("scr", "Gone"),
    ];
    shown(&mut s, &uses);
    let got: Vec<_> = s
        .access
        .iter()
        .map(|a| (&*a.resource, a.pid, &*a.app))
        .collect();
    assert_eq!(
        got,
        [
            ("Screen", Some(7), "Sunshine"),
            ("System audio", Some(7), "Sunshine"),
            ("Screen", None, "Gone (reported)")
        ]
    );
    assert!(only_system_audio(&s, &uses, Some(7)));
    assert!(!only_system_audio(&s, &uses, None));
    uses.push(one("mic", "Sunshine"));
    assert!(!only_system_audio(&s, &uses, Some(7)));
}
