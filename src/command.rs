//! Bound local helper programs in both time and output; never pass terminal input through.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub fn output(cmd: &mut Command, timeout_ms: u64, max_bytes: usize) -> Result<Vec<u8>, String> {
    pipe(cmd, Vec::new(), timeout_ms, max_bytes)
}

pub fn pipe(
    cmd: &mut Command,
    input: Vec<u8>,
    timeout_ms: u64,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    capture(cmd, Capture::Pipe(input), timeout_ms, max_bytes)
}

pub(crate) enum Capture {
    Pipe(Vec<u8>),
    FromFile(std::fs::File),
    #[cfg(target_os = "macos")]
    Stderr, // codesign writes its display output here
}

pub(crate) fn capture(
    cmd: &mut Command,
    mode: Capture,
    timeout_ms: u64,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let (stdin, input, stderr) = match mode {
        Capture::Pipe(bytes) if !bytes.is_empty() => (Stdio::piped(), bytes, false),
        Capture::Pipe(_) => (Stdio::null(), vec![], false),
        Capture::FromFile(file) => (Stdio::from(file), vec![], false),
        #[cfg(target_os = "macos")]
        Capture::Stderr => (Stdio::null(), vec![], true),
    };
    let mut child = cmd
        .stdin(stdin)
        .stdout(if stderr {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stderr(if stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|e| format!("{name}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let output: Box<dyn Read + Send> = if stderr {
        Box::new(child.stderr.take().unwrap())
    } else {
        Box::new(child.stdout.take().unwrap())
    };
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut buf = Vec::new();
        let result = output
            .take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map(|_| buf);
        let _ = tx.send(result);
    });
    let result = (|| {
        let bytes = rx
            .recv_timeout(timeout.saturating_sub(start.elapsed()))
            .map_err(|_| format!("{name}: timeout"))?
            .map_err(|e| format!("{name}: {e}"))?;
        if bytes.len() > max_bytes {
            return Err(format!("{name}: output exceeds limit"));
        }
        loop {
            if let Some(status) = child.try_wait().map_err(|e| format!("{name}: {e}"))? {
                return if status.success() {
                    Ok(bytes)
                } else {
                    Err(format!("{name}: {status}"))
                };
            }
            if start.elapsed() >= timeout {
                return Err(format!("{name}: timeout"));
            }
            thread::sleep(Duration::from_millis(2));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caps_and_times_out() {
        assert_eq!(
            pipe(&mut Command::new("/bin/cat"), b"abc".to_vec(), 1000, 3).unwrap(),
            b"abc"
        );
        assert!(output(Command::new("/bin/echo").arg("ab"), 1000, 1).is_err());
        assert!(output(Command::new("/bin/sleep").arg("1"), 10, 10).is_err());
    }
}
