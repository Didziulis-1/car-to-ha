// SPDX-License-Identifier: GPL-3.0-only
//! A small no_std TCP client for the IHU, bound directly to the unit's Winsock 2 (WS2.dll).
//!
//! This is real platform build-out for the `armv7-ihu-ce7` target: the showcase host has no
//! sockets, so we link the winsock import library the SDK generates from `ws2.spec` and call the
//! `ihu_x_*` thunks from Rust. The call sequence (WSAStartup 0x0202, a non-blocking socket, connect
//! with a `select` timeout, `SO_ERROR` for the real failure) follows SensusRemoteLogger's
//! `sockets.c`, which is proven on the car.
//!
//! BLOCKING: `gethostbyname` can take a long time and cannot be cancelled, and `connect`/`recv`
//! wait on timeouts. Call this only from a worker thread (see unit::background), never the GUI
//! thread.

use alloc::vec;
use alloc::vec::Vec;
use core::mem::size_of;
use core::ptr;

mod ffi {
    extern "C" {
        #[link_name = "ihu_x_WSAStartup"]
        pub fn wsa_startup(ver: u16, data: *mut u8) -> i32;
        #[link_name = "ihu_x_WSAGetLastError"]
        pub fn wsa_get_last_error() -> i32;
        #[link_name = "ihu_x_socket"]
        pub fn socket(af: i32, ty: i32, proto: i32) -> u32;
        #[link_name = "ihu_x_connect"]
        pub fn connect(s: u32, addr: *const u8, len: i32) -> i32;
        #[link_name = "ihu_x_send"]
        pub fn send(s: u32, buf: *const u8, len: i32, flags: i32) -> i32;
        #[link_name = "ihu_x_recv"]
        pub fn recv(s: u32, buf: *mut u8, len: i32, flags: i32) -> i32;
        #[link_name = "ihu_x_closesocket"]
        pub fn closesocket(s: u32) -> i32;
        #[link_name = "ihu_x_select"]
        pub fn select(n: i32, rd: *mut u8, wr: *mut u8, ex: *mut u8, tv: *const u8) -> i32;
        #[link_name = "ihu_x_ioctlsocket"]
        pub fn ioctlsocket(s: u32, cmd: i32, arg: *mut u32) -> i32;
        #[link_name = "ihu_x_getsockopt"]
        pub fn getsockopt(s: u32, level: i32, name: i32, val: *mut u8, len: *mut i32) -> i32;
        #[link_name = "ihu_x_gethostbyname"]
        pub fn gethostbyname(name: *const u8) -> *const Hostent;
    }

    #[repr(C)]
    pub struct Hostent {
        pub h_name: *const u8,
        pub h_aliases: *const *const u8,
        pub h_addrtype: i16,
        pub h_length: i16,
        pub h_addr_list: *const *const u8,
    }
}

const AF_INET: i32 = 2;
const SOCK_STREAM: i32 = 1;
const IPPROTO_TCP: i32 = 6;
const INVALID_SOCKET: u32 = 0xFFFF_FFFF;
const FIONBIO: i32 = 0x8004_667E_u32 as i32; // set non-blocking
const SOL_SOCKET: i32 = 0xFFFF;
const SO_ERROR: i32 = 0x1007;
const WSAEWOULDBLOCK: i32 = 10035;

#[repr(C)]
struct SockAddrIn {
    sin_family: u16,
    sin_port: u16,    // network byte order
    sin_addr: [u8; 4], // network byte order
    sin_zero: [u8; 8],
}

#[repr(C)]
struct FdSet {
    fd_count: u32,
    fd_array: [u32; 1], // only ever one socket here
}

#[repr(C)]
struct Timeval {
    tv_sec: i32,
    tv_usec: i32,
}

/// What a connection can go wrong with. The `i32` is Winsock's error number where there is one
/// (e.g. 10061 refused, 10060 timed out, 10013 refused by the unit's firewall, 11001 name not found).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    Startup,
    Resolve(i32),
    NoAddress,
    Socket(i32),
    Connect(i32),
    Timeout,
    Send(i32),
    Recv(i32),
    Closed,
}

fn last_error() -> i32 {
    unsafe { ffi::wsa_get_last_error() }
}

/// WSAStartup(2.2), once per process.
fn startup() -> bool {
    use core::sync::atomic::{AtomicU8, Ordering::Relaxed};
    static STATE: AtomicU8 = AtomicU8::new(0); // 0 unknown, 1 ok, 2 failed
    match STATE.load(Relaxed) {
        1 => return true,
        2 => return false,
        _ => {}
    }
    let mut data = [0u8; 512]; // WSAData: bigger than the struct, we don't read it
    let ok = unsafe { ffi::wsa_startup(0x0202, data.as_mut_ptr()) } == 0;
    STATE.store(if ok { 1 } else { 2 }, Relaxed);
    ok
}

fn parse_ipv4(host: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = host.split('.');
    for b in out.iter_mut() {
        *b = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() {
        None
    } else {
        Some(out)
    }
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(s.len() + 1);
    v.extend_from_slice(s.as_bytes());
    v.push(0);
    v
}

/// Resolve a host to one IPv4 address (network byte order). An IP literal skips DNS.
fn resolve(host: &str) -> Result<[u8; 4], NetError> {
    if let Some(ip) = parse_ipv4(host) {
        return Ok(ip);
    }
    let name = cstr(host);
    let he = unsafe { ffi::gethostbyname(name.as_ptr()) };
    if he.is_null() {
        return Err(NetError::Resolve(last_error()));
    }
    let he = unsafe { &*he };
    if he.h_length != 4 || he.h_addr_list.is_null() {
        return Err(NetError::NoAddress);
    }
    let first = unsafe { *he.h_addr_list };
    if first.is_null() {
        return Err(NetError::NoAddress);
    }
    let mut ip = [0u8; 4];
    unsafe { ptr::copy_nonoverlapping(first, ip.as_mut_ptr(), 4) }; // already network order
    Ok(ip)
}

/// A connected TCP socket. Non-blocking; closes itself when dropped.
pub struct Tcp(u32);

impl Drop for Tcp {
    fn drop(&mut self) {
        unsafe { ffi::closesocket(self.0) };
    }
}

/// Wait until the socket is readable or writable, or the timeout elapses.
fn wait(s: u32, for_write: bool, timeout_ms: u32) -> Result<(), NetError> {
    let mut set = FdSet { fd_count: 1, fd_array: [s] };
    let mut err = FdSet { fd_count: 1, fd_array: [s] };
    let tv = Timeval {
        tv_sec: (timeout_ms / 1000) as i32,
        tv_usec: ((timeout_ms % 1000) * 1000) as i32,
    };
    let set_p = (&mut set as *mut FdSet).cast::<u8>();
    let (rd, wr) = if for_write {
        (ptr::null_mut(), set_p)
    } else {
        (set_p, ptr::null_mut())
    };
    let r = unsafe {
        ffi::select(
            0,
            rd,
            wr,
            (&mut err as *mut FdSet).cast::<u8>(),
            (&tv as *const Timeval).cast::<u8>(),
        )
    };
    if r == 0 {
        return Err(NetError::Timeout);
    }
    if r < 0 {
        return Err(NetError::Connect(last_error()));
    }
    if set.fd_count == 0 {
        return Err(NetError::Connect(last_error())); // only the error set fired
    }
    Ok(())
}

/// Connect to host:port, resolving a name if needed. Runs on a worker thread only.
pub fn connect(host: &str, port: u16, timeout_ms: u32) -> Result<Tcp, NetError> {
    if !startup() {
        return Err(NetError::Startup);
    }
    let ip = resolve(host)?;
    let s = unsafe { ffi::socket(AF_INET, SOCK_STREAM, IPPROTO_TCP) };
    if s == INVALID_SOCKET {
        return Err(NetError::Socket(last_error()));
    }
    let tcp = Tcp(s); // owns the socket from here, so every early return closes it

    let mut on: u32 = 1;
    unsafe { ffi::ioctlsocket(s, FIONBIO, &mut on) };

    let sa = SockAddrIn {
        sin_family: AF_INET as u16,
        sin_port: port.to_be(),
        sin_addr: ip,
        sin_zero: [0; 8],
    };
    let r = unsafe {
        ffi::connect(s, (&sa as *const SockAddrIn).cast::<u8>(), size_of::<SockAddrIn>() as i32)
    };
    if r != 0 {
        let e = last_error();
        if e != WSAEWOULDBLOCK {
            return Err(NetError::Connect(e));
        }
        wait(s, true, timeout_ms)?;
        // non-blocking connect reports its real result through SO_ERROR
        let mut so: i32 = 0;
        let mut n = size_of::<i32>() as i32;
        unsafe {
            ffi::getsockopt(s, SOL_SOCKET, SO_ERROR, (&mut so as *mut i32).cast::<u8>(), &mut n)
        };
        if so != 0 {
            return Err(NetError::Connect(so));
        }
    }
    Ok(tcp)
}

impl Tcp {
    /// Send the whole buffer, or fail.
    pub fn send_all(&self, mut buf: &[u8], timeout_ms: u32) -> Result<(), NetError> {
        while !buf.is_empty() {
            wait(self.0, true, timeout_ms)?;
            let chunk = buf.len().min(16384) as i32;
            let n = unsafe { ffi::send(self.0, buf.as_ptr(), chunk, 0) };
            if n < 0 {
                if last_error() == WSAEWOULDBLOCK {
                    continue;
                }
                return Err(NetError::Send(last_error()));
            }
            if n == 0 {
                return Err(NetError::Closed);
            }
            buf = &buf[n as usize..];
        }
        Ok(())
    }

    /// Read once. Returns 0 when the peer has closed.
    pub fn recv(&self, buf: &mut [u8], timeout_ms: u32) -> Result<usize, NetError> {
        loop {
            wait(self.0, false, timeout_ms)?;
            let n = unsafe { ffi::recv(self.0, buf.as_mut_ptr(), buf.len() as i32, 0) };
            if n < 0 {
                if last_error() == WSAEWOULDBLOCK {
                    continue;
                }
                return Err(NetError::Recv(last_error()));
            }
            return Ok(n as usize);
        }
    }

    /// Read until the peer closes (for `Connection: close`), capped at `limit` bytes.
    pub fn recv_to_end(&self, limit: usize, timeout_ms: u32) -> Result<Vec<u8>, NetError> {
        let mut out = Vec::new();
        let mut tmp = vec![0u8; 2048];
        loop {
            match self.recv(&mut tmp, timeout_ms) {
                Ok(0) => break,
                Ok(n) => {
                    if out.len() + n > limit {
                        out.extend_from_slice(&tmp[..limit - out.len()]);
                        break;
                    }
                    out.extend_from_slice(&tmp[..n]);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }
}
