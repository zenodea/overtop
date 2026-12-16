//! Local Linux SOCK_DIAG queries, not IP sockets. Only request TCP_INFO for
//! established connections. /proc/net/tcp queue lengths are not byte totals.
use super::Bytes;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::FromRawFd;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
}

pub(super) fn collect(ipv6: bool, totals: &mut HashMap<u32, Bytes>) -> io::Result<()> {
    // AF_NETLINK, SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC, NETLINK_SOCK_DIAG.
    let fd = unsafe { socket(16, 2 | 0x800 | 0x80000, 4) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful socket() returns a new descriptor owned by this call.
    let mut file = unsafe { File::from_raw_fd(fd) };
    // linux/netlink.h nlmsghdr + linux/inet_diag.h inet_diag_req_v2.
    let mut request = [0u8; 16 + 56];
    request[..4].copy_from_slice(&72u32.to_ne_bytes());
    request[4..6].copy_from_slice(&20u16.to_ne_bytes()); // SOCK_DIAG_BY_FAMILY
    request[6..8].copy_from_slice(&0x301u16.to_ne_bytes()); // REQUEST | DUMP
    request[16] = if ipv6 { 10 } else { 2 };
    request[17] = 6; // IPPROTO_TCP
    request[18] = 2; // INET_DIAG_INFO
    request[20..24].copy_from_slice(&2u32.to_ne_bytes()); // 1 << TCP_ESTABLISHED
    file.write_all(&request)?;
    let mut buf = vec![0; 65536];
    let deadline = Instant::now() + Duration::from_millis(100);
    while Instant::now() < deadline && totals.len() < super::LIMIT * 2 {
        match file.read(&mut buf) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) if parse(&buf[..n], totals)? => return Ok(()),
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("TCP diagnostic dump exceeded limit"))
}

fn parse(mut data: &[u8], totals: &mut HashMap<u32, Bytes>) -> io::Result<bool> {
    use io::ErrorKind::InvalidData;
    while !data.is_empty() {
        let header = data.get(..16).ok_or(InvalidData)?;
        let len = u32::from_ne_bytes(header[..4].try_into().unwrap()) as usize;
        let msg = data.get(16..len).ok_or(InvalidData)?;
        if u16::from_ne_bytes([header[6], header[7]]) & 0x10 != 0 {
            return Err(io::Error::other("interrupted TCP diagnostic dump"));
        }
        match u16::from_ne_bytes([header[4], header[5]]) {
            3 if msg.starts_with(&[0; 4]) => return Ok(true), // NLMSG_DONE
            2 | 3 if msg.len() >= 4 => {
                let code = i32::from_ne_bytes(msg[..4].try_into().unwrap());
                return Err(io::Error::from_raw_os_error(code.saturating_neg()));
            }
            20 if msg.len() >= 72 => {
                let inode = u32::from_ne_bytes(msg[68..72].try_into().unwrap());
                let mut attrs = &msg[72..];
                while let [a, b, c, d, ..] = *attrs {
                    let size = u16::from_ne_bytes([a, b]) as usize;
                    let value = attrs.get(4..size).ok_or(InvalidData)?;
                    // linux/tcp.h tcp_info grows by appending fields. Older kernels
                    // may not supply tcpi_bytes_sent; don't fabricate zeroes.
                    if u16::from_ne_bytes([c, d]) == 2 && inode != 0 && value.len() >= 208 {
                        totals.insert(
                            inode,
                            Bytes {
                                rx: u64::from_ne_bytes(value[128..136].try_into().unwrap()),
                                tx: u64::from_ne_bytes(value[200..208].try_into().unwrap()),
                            },
                        );
                    }
                    attrs = attrs.get(size.next_multiple_of(4)..).ok_or(InvalidData)?;
                }
            }
            _ => return Err(InvalidData.into()),
        }
        data = data.get(len.next_multiple_of(4)..).ok_or(InvalidData)?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_tcp_info_and_reject_truncation() {
        let mut frame = [0u8; 16 + 72 + 4 + 208];
        frame[..4].copy_from_slice(&300u32.to_ne_bytes());
        frame[4..6].copy_from_slice(&20u16.to_ne_bytes());
        frame[84..88].copy_from_slice(&123u32.to_ne_bytes());
        frame[88..90].copy_from_slice(&212u16.to_ne_bytes());
        frame[90..92].copy_from_slice(&2u16.to_ne_bytes());
        frame[220..228].copy_from_slice(&42u64.to_ne_bytes());
        frame[292..300].copy_from_slice(&u64::MAX.to_ne_bytes());
        let mut totals = HashMap::new();
        assert!(!parse(&frame, &mut totals).unwrap());
        assert_eq!(totals[&123].rx, 42);
        assert_eq!(totals[&123].tx, u64::MAX);
        assert!(parse(&frame[..299], &mut totals).is_err());
        frame[88..90].fill(0);
        assert!(parse(&frame, &mut totals).is_err());
    }
}
