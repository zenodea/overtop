//! Snapshots have many repeated strings and empty counters. Prefix the zlib
//! stream with its uncompressed length so reads require one bounded allocation.
use std::ffi::{c_int, c_ulong};

const MAX_SIZE: usize = 64 << 20;

#[link(name = "z")]
unsafe extern "C" {
    fn compressBound(n: c_ulong) -> c_ulong;
    fn compress2(
        out: *mut u8,
        size: *mut c_ulong,
        src: *const u8,
        n: c_ulong,
        level: c_int,
    ) -> c_int;
    fn uncompress(out: *mut u8, size: *mut c_ulong, src: *const u8, n: c_ulong) -> c_int;
}

pub fn pack(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_SIZE {
        return Err("snapshot exceeds 64 MiB".into());
    }
    let n = bytes.len() as c_ulong;
    let mut size = unsafe { compressBound(n) };
    let mut out = vec![0; 4 + size as usize];
    out[..4].copy_from_slice(&(n as u32).to_le_bytes());
    if unsafe { compress2(out[4..].as_mut_ptr(), &mut size, bytes.as_ptr(), n, 1) } != 0 {
        return Err("snapshot compression failed".into());
    }
    out.truncate(4 + size as usize);
    Ok(out)
}

/// Only the first `n` bytes. Enough compressed data for them will do, the rest may be missing.
pub fn start(bytes: &[u8], n: usize) -> Vec<u8> {
    let src = bytes.get(4..).unwrap_or_default();
    let mut out = vec![0; n];
    let mut size = n as c_ulong;
    // It reports an output that is too small, but fills it first.
    unsafe {
        uncompress(
            out.as_mut_ptr(),
            &mut size,
            src.as_ptr(),
            src.len() as c_ulong,
        )
    };
    out
}

pub fn unpack(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let err = "invalid compressed snapshot";
    let (prefix, src) = bytes.split_first_chunk::<4>().ok_or(err)?;
    let n = u32::from_le_bytes(*prefix) as usize;
    if n > MAX_SIZE {
        return Err(err.into());
    }
    let mut out = vec![0; n];
    let mut size = n as c_ulong;
    if unsafe {
        uncompress(
            out.as_mut_ptr(),
            &mut size,
            src.as_ptr(),
            src.len() as c_ulong,
        )
    } != 0
        || size as usize != n
    {
        return Err(err.into());
    }
    Ok(out)
}
