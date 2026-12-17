//! POSIX terminal operations for Linux and macOS. No subprocess or global setlocale.
use std::ffi::{c_char, c_ulong, c_void};
use std::io::{self, IsTerminal};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[cfg(target_os = "macos")]
type Nfds = u32;
#[cfg(not(target_os = "macos"))]
type Nfds = c_ulong;

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

// Opaque storage: libc alone accesses the fields. Darwin termios is 72 bytes,
// Linux typically 60; reserve 128 aligned bytes, including uninitialized padding.
type Termios = MaybeUninit<[u64; 16]>;

unsafe extern "C" {
    fn tcgetattr(fd: i32, mode: *mut Termios) -> i32;
    fn cfmakeraw(mode: *mut Termios);
    fn tcsetattr(fd: i32, when: i32, mode: *const Termios) -> i32;
    fn ioctl(fd: i32, request: c_ulong, ...) -> i32;
    fn poll(fds: *mut PollFd, n: Nfds, ms: i32) -> i32;
    fn read(fd: i32, buf: *mut u8, n: usize) -> isize;
    fn signal(sig: i32, handler: usize) -> usize;
    fn atexit(handler: extern "C" fn()) -> i32;
    fn newlocale(mask: i32, name: *const c_char, base: *mut c_void) -> *mut c_void;
    fn uselocale(locale: *mut c_void) -> *mut c_void;
    fn freelocale(locale: *mut c_void);
    fn wcwidth(chr: i32) -> i32;
}

struct Mode {
    original: Termios,
    handlers: Vec<(i32, usize)>,
}

impl Drop for Mode {
    fn drop(&mut self) {
        // SAFETY: original came from tcgetattr and each handler from signal.
        unsafe {
            tcsetattr(0, 0, &self.original);
            for &(sig, old) in &self.handlers {
                signal(sig, old);
            }
        }
    }
}

static SESSION: Mutex<Option<Mode>> = Mutex::new(None);
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupt(_: i32) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

pub(super) fn interrupted() -> bool {
    INTERRUPTED.swap(false, Ordering::Relaxed)
}

pub(super) fn enter() -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("interactive mode requires a terminal"));
    }
    let mut session = SESSION.lock().unwrap();
    if session.is_some() {
        return Err(io::Error::other("terminal already active"));
    }
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let mut original = Termios::uninit();
    // SAFETY: libc initializes the mode and modifies only a copy. The exit hook
    // covers process::exit; normal returns and unwinding use Terminal::drop.
    unsafe {
        if !REGISTERED.get_or_init(|| atexit(leave) == 0) {
            return Err(io::Error::other("cannot register terminal cleanup"));
        }
        if tcgetattr(0, &mut original) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut mode = Mode {
            original,
            handlers: Vec::new(),
        };
        INTERRUPTED.store(false, Ordering::Relaxed);
        for sig in [1, 2, 15] {
            // SIGHUP, SIGINT, SIGTERM
            let old = signal(sig, interrupt as *const () as usize);
            if old == usize::MAX {
                return Err(io::Error::last_os_error());
            }
            mode.handlers.push((sig, old));
        }
        let mut raw = original;
        cfmakeraw(&mut raw);
        if tcsetattr(0, 0, &raw) != 0 {
            return Err(io::Error::last_os_error());
        }
        *session = Some(mode);
    }
    Ok(())
}

pub(super) extern "C" fn leave() {
    if let Ok(mut session) = SESSION.lock()
        && session.is_some()
    {
        let _ =
            super::output("\x1b[0m\x1b[?2004l\x1b[?1006l\x1b[?1002l\x1b[?7h\x1b[?25h\x1b[?1049l");
        *session = None;
    }
}

pub(super) fn size() -> (usize, usize) {
    let request: c_ulong = if cfg!(target_os = "macos") {
        0x40087468
    } else {
        0x5413
    };
    let mut ws = [0u16; 4];
    // SAFETY: TIOCGWINSZ takes a pointer to four unsigned shorts.
    if unsafe { ioctl(1, request, ws.as_mut_ptr()) } == 0 && ws[0] != 0 && ws[1] != 0 {
        // A pty can report 65535 by 65535. Bound the two frame buffers.
        (usize::from(ws[1]).min(2048), usize::from(ws[0]).min(1024))
    } else {
        (80, 24)
    }
}

pub(super) fn receive(timeout: Duration, bytes: &mut [u8]) -> io::Result<usize> {
    let mut fd = PollFd {
        fd: 0,
        events: 1,
        revents: 0,
    }; // POLLIN
    // Recheck the signal flag even when another thread received the interrupt.
    let ms = timeout.as_nanos().div_ceil(1_000_000).min(100) as i32;
    // SAFETY: one valid pollfd; read can only fill the provided buffer. Avoid
    // std::io::Stdin's read-ahead, which would hide keystrokes from poll.
    unsafe {
        match poll(&mut fd, 1, ms) {
            0 => return Ok(0),
            -1 => (),
            _ if fd.revents & 1 != 0 => match read(0, bytes.as_mut_ptr(), bytes.len()) {
                n if n > 0 => return Ok(n as usize),
                -1 => (),
                _ => return Err(io::ErrorKind::UnexpectedEof.into()),
            },
            _ => return Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
    let err = io::Error::last_os_error();
    if err.kind() == io::ErrorKind::Interrupted {
        Ok(0)
    } else {
        Err(err)
    }
}

struct Locale(*mut c_void);

impl Drop for Locale {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { freelocale(self.0) };
        }
    }
}

pub(super) fn columns(c: char) -> usize {
    if c.is_ascii() {
        return 1;
    }
    thread_local! {
        static UTF8: Locale = {
            let (mask, name) = if cfg!(target_os = "macos") { (2, c"UTF-8") } else { (1, c"C.UTF-8") };
            Locale(unsafe { newlocale(mask, name.as_ptr(), std::ptr::null_mut()) })
        };
    }
    UTF8.with(|locale| {
        // SAFETY: this locale belongs to this thread and is restored before returning.
        // Rust starts in the C locale, where wcwidth rejects non-ASCII characters.
        if !locale.0.is_null() {
            let n = unsafe {
                let previous = uselocale(locale.0);
                let n = wcwidth(c as i32);
                uselocale(previous);
                n
            };
            if n >= 0 {
                return n.min(2) as usize;
            }
        }
        // Fallback for minimal systems without UTF-8 locale data or newer emoji.
        match c as u32 {
            0x300..=0x36f | 0x200c..=0x200d => 0,
            0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xff01..=0xff60
            | 0x1f300..=0x1faff
            | 0x20000..=0x3fffd => 2,
            _ => 1,
        }
    })
}
