// SPDX-License-Identifier: GPL-3.0-only
//! A minimal no_std HTTP/1.1 client over sys::net. Plain HTTP only for v1 (no TLS yet - BearSSL,
//! as in SensusRemoteLogger, is a later step). Every request is `Connection: close`, so the reply
//! is read until the peer closes. Must run on a worker thread (sys::net blocks).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::sys::net::{self, NetError};

const MAX_RESPONSE: usize = 64 * 1024;

#[derive(Debug)]
pub enum Error {
    Net(NetError),
    BadResponse,
}

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Send one request and read the whole response. `headers` are extra header lines; Host and
/// Content-Length are added here.
pub fn request(
    method: &str,
    host: &str,
    port: u16,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout_ms: u32,
) -> Result<Response, Error> {
    let tcp = net::connect(host, port, timeout_ms).map_err(Error::Net)?;

    let mut req = String::new();
    req.push_str(method);
    req.push(' ');
    req.push_str(path);
    req.push_str(" HTTP/1.1\r\n");
    if port == 80 {
        req.push_str(&format!("Host: {host}\r\n"));
    } else {
        req.push_str(&format!("Host: {host}:{port}\r\n"));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    req.push_str("Connection: close\r\n\r\n");

    tcp.send_all(req.as_bytes(), timeout_ms).map_err(Error::Net)?;
    if !body.is_empty() {
        tcp.send_all(body, timeout_ms).map_err(Error::Net)?;
    }

    let resp = tcp.recv_to_end(MAX_RESPONSE, timeout_ms).map_err(Error::Net)?;
    parse(&resp)
}

/// POST JSON with a bearer token - the shape Home Assistant's REST API wants.
pub fn post_json(
    host: &str,
    port: u16,
    path: &str,
    token: &str,
    json: &[u8],
    timeout_ms: u32,
) -> Result<Response, Error> {
    let auth = format!("Bearer {token}");
    let headers = [
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
    ];
    request("POST", host, port, path, &headers, json, timeout_ms)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse(resp: &[u8]) -> Result<Response, Error> {
    let line_end = find(resp, b"\r\n").ok_or(Error::BadResponse)?;
    let line = &resp[..line_end]; // "HTTP/1.1 200 OK"
    let sp = line.iter().position(|&b| b == b' ').ok_or(Error::BadResponse)?;
    let rest = &line[sp + 1..];
    let code_end = rest.iter().position(|&b| b == b' ').unwrap_or(rest.len());
    let status: u16 = core::str::from_utf8(&rest[..code_end])
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(Error::BadResponse)?;
    let body = match find(resp, b"\r\n\r\n") {
        Some(h) => resp[h + 4..].to_vec(),
        None => Vec::new(),
    };
    Ok(Response { status, body })
}
