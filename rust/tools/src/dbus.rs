//! A small client for the system bus: what pairing a Bluetooth device needs,
//! no more. The wire format is the D-Bus specification's; we write little
//! endian, and a message in the other order is an error.
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::time::Duration;

const MAX: usize = 1 << 20;
const NO_REPLY_EXPECTED: u8 = 1;

pub const CALL: u8 = 1;
pub const RETURN: u8 = 2;
pub const ERROR: u8 = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Path(String),
    U32(u32),
    U16(u16),
    Bool(bool),
    Variant(bool),
}

impl Value {
    fn code(&self) -> char {
        match self { Value::Str(_) => 's', Value::Path(_) => 'o', Value::U32(_) => 'u', Value::U16(_) => 'q', Value::Bool(_) => 'b', Value::Variant(_) => 'v' }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub kind: u8,
    pub flags: u8,
    pub serial: u32,
    pub reply_serial: u32,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub error: String,
    pub destination: String,
    pub sender: String,
    pub signature: String,
    /// As far as the signature has types of `Value`: others are left out.
    pub body: Vec<Value>,
}

fn bad(why: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, why) }

fn pad(out: &mut Vec<u8>, to: usize) { out.resize(out.len().next_multiple_of(to), 0); }

fn put_u32(out: &mut Vec<u8>, n: u32) {
    pad(out, 4);
    out.extend(n.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_u32(out, s.len() as u32);
    out.extend(s.as_bytes());
    out.push(0);
}

fn put_signature(out: &mut Vec<u8>, s: &str) {
    out.push(s.len() as u8);
    out.extend(s.as_bytes());
    out.push(0);
}

fn put(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Str(s) | Value::Path(s) => put_str(out, s),
        Value::U32(n) => put_u32(out, *n),
        Value::U16(n) => {
            pad(out, 2);
            out.extend(n.to_le_bytes());
        }
        Value::Bool(b) => put_u32(out, u32::from(*b)),
        Value::Variant(b) => {
            put_signature(out, "b");
            put_u32(out, u32::from(*b));
        }
    }
}

/// A place in a message; alignment counts from its first byte (the body starts at a multiple of 8).
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.bytes.len()).ok_or_else(|| bad("a value runs past its end"))?;
        let part = &self.bytes[self.at..end];
        self.at = end;
        Ok(part)
    }

    fn align(&mut self, to: usize) -> io::Result<()> { self.take(self.at.next_multiple_of(to) - self.at).map(|_| ()) }

    fn fixed<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        self.align(N)?;
        let mut all = [0; N];
        all.copy_from_slice(self.take(N)?);
        Ok(all)
    }

    fn u8(&mut self) -> io::Result<u8> { Ok(self.fixed::<1>()?[0]) }
    fn u32(&mut self) -> io::Result<u32> { Ok(u32::from_le_bytes(self.fixed()?)) }

    fn text(&mut self, length: usize) -> io::Result<String> {
        let text = self.take(length)?;
        if self.take(1)? != [0] { return Err(bad("a string without its end")); }
        String::from_utf8(text.to_vec()).map_err(|_| bad("a string that isn't UTF-8"))
    }

    fn string(&mut self) -> io::Result<String> {
        let n = self.u32()? as usize;
        self.text(n)
    }

    fn signature(&mut self) -> io::Result<String> {
        let n = self.u8()?.into();
        self.text(n)
    }

    fn boolean(&mut self) -> io::Result<bool> {
        match self.u32()? { 0 => Ok(false), 1 => Ok(true), _ => Err(bad("a boolean that is neither")) }
    }

    /// None: a type we have no use for.
    fn value(&mut self, code: char) -> io::Result<Option<Value>> {
        Ok(Some(match code {
            's' => Value::Str(self.string()?),
            'o' => Value::Path(self.string()?),
            'u' => Value::U32(self.u32()?),
            'q' => Value::U16(u16::from_le_bytes(self.fixed()?)),
            'b' => Value::Bool(self.boolean()?),
            'v' if self.signature()? == "b" => Value::Variant(self.boolean()?),
            _ => return Ok(None),
        }))
    }

    /// Past a header field we don't know.
    fn skip(&mut self, signature: &str) -> io::Result<()> {
        match signature {
            "y" => { self.u8()?; }
            "n" | "q" => { self.fixed::<2>()?; }
            "b" | "i" | "u" | "h" => { self.fixed::<4>()?; }
            "x" | "t" | "d" => { self.fixed::<8>()?; }
            "s" | "o" => { self.string()?; }
            "g" => { self.signature()?; }
            _ => return Err(bad("a header field of an unexpected type")),
        }
        Ok(())
    }
}

impl Message {
    pub fn bytes(&self) -> Vec<u8> {
        let signature: String = self.body.iter().map(Value::code).collect();
        let mut body = Vec::new();
        self.body.iter().for_each(|v| put(&mut body, v));
        let mut out = vec![b'l', self.kind, self.flags, 1];
        put_u32(&mut out, body.len() as u32);
        put_u32(&mut out, self.serial);
        put_u32(&mut out, 0); // the header fields' length, known below
        let mut field = |code: u8, kind: &str, value: &Value| {
            pad(&mut out, 8);
            out.push(code);
            put_signature(&mut out, kind);
            if kind == "g" { if let Value::Str(s) = value { put_signature(&mut out, s) } } else { put(&mut out, value) }
        };
        let texts = [(1, "o", &self.path), (2, "s", &self.interface), (3, "s", &self.member), (4, "s", &self.error), (6, "s", &self.destination), (7, "s", &self.sender)];
        for (code, kind, text) in texts {
            if !text.is_empty() { field(code, kind, &Value::Str(text.clone())); }
        }
        if self.reply_serial != 0 { field(5, "u", &Value::U32(self.reply_serial)); }
        if !signature.is_empty() { field(8, "g", &Value::Str(signature)); }
        let length = (out.len() - 16) as u32;
        out[12..16].copy_from_slice(&length.to_le_bytes());
        pad(&mut out, 8);
        out.extend(body);
        out
    }

    /// The first message in `bytes` and its length; None while it isn't all there.
    pub fn parse(bytes: &[u8]) -> io::Result<Option<(Message, usize)>> {
        if bytes.first().is_some_and(|b| *b != b'l') { return Err(bad("not a little-endian message")); }
        if bytes.len() < 16 { return Ok(None); }
        let mut c = Cursor { bytes, at: 1 };
        let (kind, flags, version) = (c.u8()?, c.u8()?, c.u8()?);
        let body_length = c.u32()? as usize;
        let serial = c.u32()?;
        let fields_length = c.u32()? as usize;
        if kind == 0 || version != 1 || serial == 0 { return Err(bad("not a D-Bus message")); }
        if body_length > MAX || fields_length > MAX { return Err(bad("a message over 1 MiB")); }
        let fields_end = 16 + fields_length;
        let start = fields_end.next_multiple_of(8);
        let total = start + body_length;
        if total > MAX { return Err(bad("a message over 1 MiB")); }
        if bytes.len() < total { return Ok(None); }
        let mut m = Message { kind, flags, serial, ..Message::default() };
        let mut c = Cursor { bytes: &bytes[..fields_end], at: 16 };
        while c.at < fields_end {
            c.align(8)?;
            let code = c.u8()?;
            let kind = c.signature()?;
            match (code, kind.as_str()) {
                (1, "o") => m.path = c.string()?,
                (2, "s") => m.interface = c.string()?,
                (3, "s") => m.member = c.string()?,
                (4, "s") => m.error = c.string()?,
                (5, "u") => m.reply_serial = c.u32()?,
                (6, "s") => m.destination = c.string()?,
                (7, "s") => m.sender = c.string()?,
                (8, "g") => m.signature = c.signature()?,
                (1..=8, _) => return Err(bad("a header field of the wrong type")),
                _ => c.skip(&kind)?,
            }
        }
        let mut c = Cursor { bytes: &bytes[..total], at: start };
        let mut all = true;
        for code in m.signature.chars() {
            match c.value(code)? {
                Some(v) => m.body.push(v),
                None => { all = false; break; }
            }
        }
        if all && c.at != total { return Err(bad("a body longer than its signature says")); }
        Ok(Some((m, total)))
    }
}

pub struct Bus {
    stream: UnixStream,
    received: Vec<u8>,
    serial: u32,
}

/// The first address of the list we can connect to.
fn connect(addresses: &str) -> io::Result<UnixStream> {
    for address in addresses.split(';') {
        let Some(keys) = address.strip_prefix("unix:") else { continue };
        for key in keys.split(',') {
            if let Some(path) = key.strip_prefix("path=") { return UnixStream::connect(path); }
            if let Some(name) = key.strip_prefix("abstract=") { return UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?); }
        }
    }
    Err(bad("no usable bus address"))
}

impl Bus {
    pub fn system() -> io::Result<Bus> {
        let address = crate::cmd::env_or("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/run/dbus/system_bus_socket");
        let mut stream = connect(&address)?;
        stream.set_read_timeout(Some(Duration::from_secs(25)))?;
        // SAFETY: getuid can't fail and touches nothing
        let uid: String = unsafe { libc::getuid() }.to_string().bytes().map(|b| format!("{b:02x}")).collect();
        stream.write_all(format!("\0AUTH EXTERNAL {uid}\r\n").as_bytes())?;
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte)?;
            line.push(byte[0]);
            if line.len() > 512 { return Err(bad("no end to the bus's greeting")); }
        }
        if !line.starts_with(b"OK ") { return Err(bad("the bus refused us")); }
        stream.write_all(b"BEGIN\r\n")?;
        let mut bus = Bus { stream, received: Vec::new(), serial: 0 };
        let hello = bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "Hello", vec![])?;
        loop {
            while let Some(m) = bus.read()? {
                if m.reply_serial == hello {
                    return if m.kind == RETURN { Ok(bus) } else { Err(bad("the bus refused our Hello")) };
                }
            }
            bus.fill()?;
        }
    }

    fn send(&mut self, mut m: Message) -> io::Result<u32> {
        self.serial += 1;
        m.serial = self.serial;
        self.stream.write_all(&m.bytes())?;
        Ok(self.serial)
    }

    /// Returns the serial the reply will name.
    pub fn call(&mut self, destination: &str, path: &str, interface: &str, member: &str, body: Vec<Value>) -> io::Result<u32> {
        let [destination, path, interface, member] = [destination, path, interface, member].map(String::from);
        self.send(Message { kind: CALL, destination, path, interface, member, body, ..Message::default() })
    }

    fn answer(&mut self, to: &Message, answer: Message) -> io::Result<()> {
        if to.flags & NO_REPLY_EXPECTED != 0 { return Ok(()); }
        self.send(Message { flags: NO_REPLY_EXPECTED, reply_serial: to.serial, destination: to.sender.clone(), ..answer }).map(|_| ())
    }

    pub fn reply(&mut self, to: &Message, body: Vec<Value>) -> io::Result<()> { self.answer(to, Message { kind: RETURN, body, ..Message::default() }) }

    pub fn refuse(&mut self, to: &Message, error: &str, text: &str) -> io::Result<()> {
        self.answer(to, Message { kind: ERROR, error: error.into(), body: vec![Value::Str(text.into())], ..Message::default() })
    }

    /// The next message already received; None: `fill` first.
    pub fn read(&mut self) -> io::Result<Option<Message>> {
        let Some((m, used)) = Message::parse(&self.received)? else { return Ok(None) };
        self.received.drain(..used);
        Ok(Some(m))
    }

    /// One read from the socket: it waits only if `poll` didn't say there's something.
    pub fn fill(&mut self) -> io::Result<()> {
        let mut part = [0; 4096];
        match self.stream.read(&mut part)? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            n => {
                self.received.extend_from_slice(&part[..n]);
                Ok(())
            }
        }
    }
}

impl AsRawFd for Bus {
    fn as_raw_fd(&self) -> RawFd { self.stream.as_raw_fd() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> String { s.into() }

    fn hello() -> Message {
        Message { kind: CALL, serial: 1, path: text("/org/freedesktop/DBus"), interface: text("org.freedesktop.DBus"), member: text("Hello"),
                  destination: text("org.freedesktop.DBus"), ..Message::default() }
    }

    /// Worked out by hand from the specification: fixed header, then (code, signature, value) structs, each at a multiple of 8.
    #[test]
    fn hello_is_laid_out_as_the_specification_says() {
        let want: &[u8] = b"l\x01\x00\x01\x00\x00\x00\x00\x01\x00\x00\x00\x6d\x00\x00\x00\
            \x01\x01o\0\x15\x00\x00\x00/org/freedesktop/DBus\0\0\0\
            \x02\x01s\0\x14\x00\x00\x00org.freedesktop.DBus\0\0\0\0\
            \x03\x01s\0\x05\x00\x00\x00Hello\0\0\0\
            \x06\x01s\0\x14\x00\x00\x00org.freedesktop.DBus\0\0\0\0";
        assert_eq!(want.len(), 128);
        assert_eq!(hello().bytes(), want);
        assert_eq!(Message::parse(want).unwrap(), Some((hello(), 128)));
    }

    #[test]
    fn calls_and_replies_survive_the_wire_in_any_pieces() {
        let body = vec![Value::Path(text("/a/b")), Value::U16(7), Value::U32(123456), Value::Bool(true), Value::Str(text("ü")), Value::Variant(true)];
        let call = Message { body: body.clone(), signature: text("oqubsv"), ..hello() };
        let reply = Message { kind: RETURN, serial: 2, reply_serial: 1, sender: text(":1.2"), body: vec![Value::U32(5)], signature: text("u"), ..Message::default() };
        for m in [call, reply] {
            let bytes = m.bytes();
            for split in 0..bytes.len() {
                assert_eq!(Message::parse(&bytes[..split]).unwrap(), None, "{split}");
            }
            let twice = [bytes.clone(), bytes.clone()].concat();
            assert_eq!(Message::parse(&twice).unwrap(), Some((m, bytes.len())));
        }
    }

    #[test]
    fn a_message_split_anywhere_is_read_whole() {
        let bytes = hello().bytes();
        for split in 1..bytes.len() {
            let (ours, mut theirs) = UnixStream::pair().unwrap();
            let mut bus = Bus { stream: ours, received: Vec::new(), serial: 0 };
            theirs.write_all(&bytes[..split]).unwrap();
            bus.fill().unwrap();
            assert_eq!(bus.read().unwrap(), None);
            theirs.write_all(&bytes[split..]).unwrap();
            bus.fill().unwrap();
            assert_eq!(bus.read().unwrap(), Some(hello()), "{split}");
        }
    }

    #[test]
    fn broken_input_is_an_error() {
        let good = hello().bytes();
        let broken = |at: usize, value: u8| {
            let mut b = good.clone();
            b[at] = value;
            Message::parse(&b)
        };
        assert!(Message::parse(b"garbage from somewhere").is_err());
        assert!(broken(0, b'B').is_err(), "the other byte order");
        assert!(broken(3, 2).is_err(), "version");
        assert!(broken(7, 0xff).is_err(), "a huge body");
        assert!(broken(15, 0xff).is_err(), "huge fields");
        assert!(broken(20, 0xff).is_err(), "a string past the end");
        assert!(broken(12, 20).is_err(), "truncated fields");
        assert!(broken(4, 8).is_ok_and(|m| m.is_none()), "waiting for its body");
        let mut longer = broken(4, 8).map(|_| good.clone()).unwrap();
        longer[4] = 8;
        longer.extend([0; 8]);
        assert!(Message::parse(&longer).is_err(), "a body without a signature");
        // any single byte changed: an answer or an error, never a panic
        for at in 0..good.len() {
            for value in [0, 1, 7, 0x7f, 0xff] { let _ = broken(at, value); }
        }
    }
}
