//! One question to an X11 server — how much of the screen do the panels leave?
//! — asked over its socket: a static program can't load libX11, and xprop isn't
//! on every machine. Four messages of the core protocol, little-endian.
use std::io::{Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use crate::util::home;

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

fn padded(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(b);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// The MIT-MAGIC-COOKIE-1 for this display, from the Xauthority file.
fn cookie(display: &str) -> Option<Vec<u8>> {
    let file = std::env::var_os("XAUTHORITY").filter(|x| !x.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".Xauthority"));
    let b = std::fs::read(file).ok()?;
    let mut i = 0;
    let field = |i: &mut usize| -> Option<Vec<u8>> {
        let n = u16::from_be_bytes(b.get(*i..*i + 2)?.try_into().ok()?) as usize;
        let f = b.get(*i + 2..*i + 2 + n)?.to_vec();
        *i += 2 + n;
        Some(f)
    };
    loop {
        i += 2; // the address family
        let (_address, number, name, data) = (field(&mut i)?, field(&mut i)?, field(&mut i)?, field(&mut i)?);
        if (number.is_empty() || number == display.as_bytes()) && name == b"MIT-MAGIC-COOKIE-1" {
            return Some(data);
        }
    }
}

fn connect() -> Option<(UnixStream, String)> {
    let display = std::env::var("DISPLAY").ok()?;
    let (host, rest) = display.rsplit_once(':')?;
    if !matches!(host, "" | "unix") {
        return None; // another machine's screen: its panels aren't ours to ask about
    }
    let number = rest.split('.').next()?.to_string();
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let path = format!("/tmp/.X11-unix/X{number}");
    let s = UnixStream::connect(&path)
        .or_else(|_| UnixStream::connect_addr(&SocketAddr::from_abstract_name(path.as_bytes())?))
        .ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    Some((s, number))
}

/// The next reply (32 bytes and whatever follows it); an error is None.
fn reply(s: &mut UnixStream) -> Option<Vec<u8>> {
    let mut b = vec![0u8; 32];
    s.read_exact(&mut b).ok()?;
    if b[0] != 1 {
        return None;
    }
    let more = u32_at(&b, 4)? as usize * 4;
    if more > 1 << 20 {
        return None;
    }
    b.resize(32 + more, 0);
    s.read_exact(&mut b[32..]).ok()?;
    Some(b)
}

/// (the screen, what the docked panels leave of it), each x, y, width, height.
pub fn work_area() -> Option<([i64; 4], [i64; 4])> {
    let (mut s, number) = connect()?;
    let auth = cookie(&number).unwrap_or_default();
    let name: &[u8] = if auth.is_empty() { b"" } else { b"MIT-MAGIC-COOKIE-1" };
    let mut hello = vec![b'l', 0, 11, 0, 0, 0];
    hello.extend((name.len() as u16).to_le_bytes());
    hello.extend((auth.len() as u16).to_le_bytes());
    hello.extend([0, 0]);
    padded(&mut hello, name);
    padded(&mut hello, &auth);
    s.write_all(&hello).ok()?;

    let mut head = [0u8; 8];
    s.read_exact(&mut head).ok()?;
    let mut setup = vec![0u8; u16_at(&head, 6)? * 4];
    s.read_exact(&mut setup).ok()?;
    if head[0] != 1 {
        return None; // refused
    }
    let screen = 32 + u16_at(&setup, 16)?.next_multiple_of(4) + 8 * *setup.get(21)? as usize;
    let root = u32_at(&setup, screen)?;
    let (width, height) = (u16_at(&setup, screen + 20)? as i64, u16_at(&setup, screen + 22)? as i64);

    let atom = b"_NET_WORKAREA";
    let mut ask = vec![16, 1]; // InternAtom, only if it exists
    ask.extend((2 + atom.len().div_ceil(4) as u16).to_le_bytes());
    ask.extend((atom.len() as u16).to_le_bytes());
    ask.extend([0, 0]);
    padded(&mut ask, atom);
    s.write_all(&ask).ok()?;
    let atom = u32_at(&reply(&mut s)?, 8).filter(|a| *a != 0)?;

    let mut ask = vec![20, 0, 6, 0]; // GetProperty: any type, the first four values
    for v in [root, atom, 0, 0, 4] {
        ask.extend(v.to_le_bytes());
    }
    s.write_all(&ask).ok()?;
    let r = reply(&mut s)?;
    if r[1] != 32 || u32_at(&r, 16)? < 4 {
        return None;
    }
    let v = |i: usize| u32_at(&r, 32 + 4 * i).map(|v| v as i32 as i64);
    Some(([0, 0, width, height], [v(0)?, v(1)?, v(2)?, v(3)?]))
}
