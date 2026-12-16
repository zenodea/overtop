//! Read-only HAL/CMIO status properties. No devices, stream buffers or taps are opened.
use super::*;
use std::{ffi::c_void, ptr};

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

fn audio(s: &mut Snapshot) -> Option<()> {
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

pub(super) fn sample(s: &mut Snapshot, enabled: bool) {
    let audio = enabled && audio(s).is_some();
    let video = enabled && video(s).is_some();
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
    for name in ["Screen", "System audio", "Input", "Screenshot", "Clipboard"] {
        if enabled {
            s.source(
                name,
                "unavailable",
                "No reliable system-wide access signal collected on macOS",
            );
        } else {
            s.source(name, "disabled", "Privacy monitoring off");
        }
    }
}
