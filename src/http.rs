// SPDX-License-Identifier: GPL-3.0-only
//! A minimal no_std HTTP/1.1 client over sys::net, plain or through host/tls.c (https). One connection carries all requests
//! of a round, so that only the first pays for the handshake. Must run on a worker thread (sys::net blocks).

use alloc::{boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use core::{cell::Cell, ffi::c_void, ptr};

use crate::sys::net::{self, NetError, Tcp};

const MAX_RESPONSE: usize = 64 * 1024;

#[derive(Debug)]
pub enum Error {
    Net(NetError),
    BadResponse,
    /// An answer, but not a good one: 401 is a wrong token.
    Status(u16),
    /// No secure connection: BearSSL's number. 54 a certificate out of date (or the clock is), 56 for another name, 62 from an unknown authority.
    Tls(i32),
}

extern "C" {
    fn host_tls_open(name: *const u8, read: extern "C" fn(*mut c_void, *mut u8, usize) -> i32, write: extern "C" fn(*mut c_void, *const u8, usize) -> i32, arg: *mut c_void, why: *mut i32) -> *mut c_void;
    fn host_tls_write(t: *mut c_void, bytes: *const u8, n: u32) -> i32;
    fn host_tls_read(t: *mut c_void, bytes: *mut u8, n: u32) -> i32;
    fn host_tls_error(t: *mut c_void) -> i32;
    fn host_tls_close(t: *mut c_void);
}

/// What goes below the encryption: the connection, and what went wrong with it.
struct Wire { tcp: Tcp, timeout_ms: u32, failed: Cell<Option<NetError>> }

extern "C" fn wire_read(w: *mut c_void, b: *mut u8, n: usize) -> i32 {
    let (w, b) = unsafe { (&*(w as *const Wire), core::slice::from_raw_parts_mut(b, n)) };
    match w.tcp.recv(b, w.timeout_ms) {
        Ok(0) => { w.failed.set(Some(NetError::Closed)); -1 }
        Ok(n) => n as i32,
        Err(e) => { w.failed.set(Some(e)); -1 }
    }
}
extern "C" fn wire_write(w: *mut c_void, b: *const u8, n: usize) -> i32 {
    let (w, b) = unsafe { (&*(w as *const Wire), core::slice::from_raw_parts(b, n)) };
    match w.tcp.send_all(b, w.timeout_ms) {
        Ok(()) => n as i32,
        Err(e) => { w.failed.set(Some(e)); -1 }
    }
}

struct Conn { tls: *mut c_void, wire: Box<Wire> } // tls: null for plain http
impl Drop for Conn {
    fn drop(&mut self) { if !self.tls.is_null() { unsafe { host_tls_close(self.tls) } } }
}
impl Conn {
    fn open(host: &str, port: u16, tls: bool, timeout_ms: u32) -> Result<Conn, Error> {
        let tcp = net::connect(host, port, tls, timeout_ms).map_err(Error::Net)?;
        let mut c = Conn { tls: ptr::null_mut(), wire: Box::new(Wire { tcp, timeout_ms, failed: Cell::new(None) }) };
        if tls {
            let name: Vec<u8> = host.bytes().chain([0]).collect();
            let mut why = 0;
            let arg = &*c.wire as *const Wire as *mut c_void;
            c.tls = unsafe { host_tls_open(name.as_ptr(), wire_read, wire_write, arg, &mut why) };
            if c.tls.is_null() { return Err(c.why(why)) }
        }
        Ok(c)
    }
    fn why(&self, tls: i32) -> Error { self.wire.failed.take().map_or(Error::Tls(tls), Error::Net) }
    fn write(&self, b: &[u8]) -> Result<(), Error> {
        if self.tls.is_null() { return self.wire.tcp.send_all(b, self.wire.timeout_ms).map_err(Error::Net) }
        if unsafe { host_tls_write(self.tls, b.as_ptr(), b.len() as u32) } == 1 { return Ok(()) }
        Err(self.why(unsafe { host_tls_error(self.tls) }))
    }
    /// 0 when the server has closed.
    fn read(&self, b: &mut [u8]) -> Result<usize, Error> {
        if self.tls.is_null() { return self.wire.tcp.recv(b, self.wire.timeout_ms).map_err(Error::Net) }
        let n = unsafe { host_tls_read(self.tls, b.as_mut_ptr(), b.len() as u32) };
        if n < 0 { Err(self.why(unsafe { host_tls_error(self.tls) })) } else { Ok(n as usize) }
    }
}

pub struct Client { host: String, port: u16, tls: bool, timeout_ms: u32, conn: Option<Conn> }

impl Client {
    pub fn new(host: &str, port: u16, tls: bool, timeout_ms: u32) -> Client {
        Client { host: host.to_string(), port, tls, timeout_ms, conn: None }
    }

    /// POST JSON with a bearer token - the shape Home Assistant's REST API wants. Returns the status.
    pub fn post_json(&mut self, path: &str, token: &str, json: &[u8]) -> Result<u16, Error> { self.request(path, token, Some(json)).map(|r| r.0) }

    /// Returns the status, and the answer as it came, with its head.
    pub fn get(&mut self, path: &str, token: &str) -> Result<(u16, Vec<u8>), Error> { self.request(path, token, None) }

    /// The same, but returns the text of the answer.
    pub fn ask_json(&mut self, path: &str, token: &str, json: &[u8]) -> Result<(u16, Vec<u8>), Error> { self.request(path, token, Some(json)).map(|(status, b)| (status, body(&b))) }

    fn request(&mut self, path: &str, token: &str, json: Option<&[u8]>) -> Result<(u16, Vec<u8>), Error> {
        let used = self.conn.is_some();
        match self.once(path, token, json) {
            // the server may have closed a connection that was used before: that says nothing about this request
            Err(Error::Net(NetError::Closed | NetError::Send(_) | NetError::Recv(_)) | Error::BadResponse) if used => { self.conn = None; self.once(path, token, json) }
            r => r,
        }
    }

    fn once(&mut self, path: &str, token: &str, json: Option<&[u8]>) -> Result<(u16, Vec<u8>), Error> {
        let conn = match self.conn.take() { Some(c) => c, None => Conn::open(&self.host, self.port, self.tls, self.timeout_ms)? };
        let host = if self.port == if self.tls { 443 } else { 80 } { self.host.clone() } else { format!("{}:{}", self.host, self.port) };
        let mut req = format!(
            "{} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: CarToHA/{}\r\nAccept: */*\r\nAuthorization: Bearer {token}\r\n",
            if json.is_some() { "POST" } else { "GET" }, env!("CARGO_PKG_VERSION")
        );
        if let Some(json) = json { req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", json.len())) }
        req.push_str("\r\n");
        let mut req = req.into_bytes();
        req.extend_from_slice(json.unwrap_or(&[]));
        conn.write(&req)?;
        let mut b = Vec::new();
        let (status, keep) = answer(&conn, &mut b)?;
        if keep { self.conn = Some(conn) } // on every error above it is closed
        Ok((status, b))
    }
}

pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The text of a whole answer, without its head, and out of its chunks if it came in those.
fn body(b: &[u8]) -> Vec<u8> {
    let Some(head) = find(b, b"\r\n\r\n") else { return Vec::new() };
    let mut rest = &b[head + 4..];
    let text = String::from_utf8_lossy(&b[..head]).to_ascii_lowercase();
    if !text.split("\r\n").any(|l| l.starts_with("transfer-encoding:") && l.contains("chunked")) { return rest.to_vec() }
    let mut all = Vec::new();
    while let Some(end) = find(rest, b"\r\n") {
        let size = core::str::from_utf8(&rest[..end]).ok().and_then(|s| usize::from_str_radix(s.split(';').next()?.trim(), 16).ok());
        let Some(n) = size.filter(|n| *n > 0) else { break };
        let Some(chunk) = (end + 2).checked_add(n).and_then(|to| rest.get(end + 2..to)) else { return Vec::new() };
        all.extend_from_slice(chunk);
        rest = rest.get(end + 2 + n + 2..).unwrap_or(&[]);
    }
    all
}

/// Reads one whole answer: its status, and whether the connection can be used again.
fn answer(conn: &Conn, b: &mut Vec<u8>) -> Result<(u16, bool), Error> {
    let mut more = |b: &mut Vec<u8>| -> Result<bool, Error> {
        let mut tmp = vec![0u8; 2048];
        if b.len() > MAX_RESPONSE { return Err(Error::BadResponse) }
        let n = conn.read(&mut tmp)?;
        b.extend_from_slice(&tmp[..n]);
        Ok(n > 0)
    };
    let head = loop {
        if let Some(i) = find(b, b"\r\n\r\n") { break i }
        if !more(b)? { return Err(Error::BadResponse) }
    };
    let text = String::from_utf8_lossy(&b[..head]).to_ascii_lowercase();
    let mut lines = text.split("\r\n");
    let status: u16 = lines.next().filter(|l| l.starts_with("http/1.")).and_then(|l| l.split(' ').nth(1)).and_then(|s| s.parse().ok()).ok_or(Error::BadResponse)?;
    let (mut length, mut chunked, mut close) = (None, false, text.starts_with("http/1.0"));
    for (k, v) in lines.filter_map(|l| l.split_once(':')) {
        match k.trim() {
            "content-length" => length = Some(v.trim().parse::<usize>().map_err(|_| Error::BadResponse)?),
            "transfer-encoding" => chunked = v.contains("chunked"),
            "connection" => close = v.contains("close"),
            _ => {}
        }
    }
    // what is in the body does not matter; only where it ends, for the next request. Without that: a new connection
    if close || (length.is_none() && !chunked) { return Ok((status, false)) }
    let start = head + 4;
    if !chunked {
        let end = start.saturating_add(length.unwrap_or(0));
        if end > MAX_RESPONSE { return Ok((status, false)) }
        while b.len() < end { if !more(b)? { return Ok((status, false)) } }
        return Ok((status, b.len() == end));
    }
    let mut at = start;
    loop {
        let line = loop {
            if let Some(i) = find(&b[at..], b"\r\n") { break i }
            if !more(b)? { return Ok((status, false)) }
        };
        let size = core::str::from_utf8(&b[at..at + line]).ok().and_then(|s| usize::from_str_radix(s.split(';').next().unwrap_or("").trim(), 16).ok());
        let Some(size) = size.filter(|s| *s <= MAX_RESPONSE) else { return Ok((status, false)) };
        at += line + 2 + size + 2;
        while b.len() < at { if !more(b)? { return Ok((status, false)) } }
        if size == 0 { return Ok((status, b.len() == at)) }
    }
}
