// SPDX-License-Identifier: GPL-3.0-only
//! The app's Slint side. It draws into a buffer of RGB565 pixels that host/host.cpp puts on the unit's screen.
//! Every function here is called on the host's GUI thread.
#![no_std]
extern crate alloc;
use alloc::{boxed::Box, format, rc::Rc, vec::Vec, string::String};
use core::{alloc::{GlobalAlloc, Layout}, cell::{Cell, RefCell}, time::Duration};
use slint::platform::{software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel}, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::LogicalPosition;
slint::include_modules!();
#[allow(dead_code)] mod unit;
#[allow(dead_code)] mod telemetry;
#[allow(dead_code)] mod sys;
#[allow(dead_code)] mod http;
mod gateway;
mod ha;
mod more;
mod motion;

const SCALE: f32 = 1.4; // as in build.rs

extern "C" {
    fn ihu_alloc(n: usize) -> *mut u8;
    fn ihu_free(p: *mut u8);
    #[link_name = "ihu_x_GetTickCount"] fn GetTickCount() -> u32;
    fn host_log(utf16: *const u16);
    fn host_full_screen();
    fn host_fail() -> !;
    fn host_permit(way: i32, host: *const u8, port: i32, tls: i32, ips: *const u32, n: i32) -> i32;
    fn host_permit_release();
    fn host_car_permit(port: i32, ips: *const u32, n: i32) -> i32;
    fn host_copy_logs() -> i32;
}

struct Heap;
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let a = l.align().max(8);
        let raw = ihu_alloc(l.size() + a);
        if raw.is_null() { return raw }
        let p = raw.add(a - raw as usize % a);
        *(p as *mut usize).sub(1) = raw as usize;
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, _: Layout) { ihu_free(*(p as *mut usize).sub(1) as *mut u8) }
}
#[global_allocator] static HEAP: Heap = Heap;

fn log(s: &str) { let w: Vec<u16> = s.encode_utf16().chain([0]).collect(); unsafe { host_log(w.as_ptr()) } }
#[panic_handler] fn panic(i: &core::panic::PanicInfo) -> ! { log(&format!("[ui] {i}")); unsafe { host_fail() } }
fn now() -> u32 { unsafe { GetTickCount() } }

struct Unit { window: Rc<MinimalSoftwareWindow>, start: u32 }
impl Platform for Unit {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> { Ok(self.window.clone()) }
    fn duration_since_start(&self) -> Duration { Duration::from_millis(now().wrapping_sub(self.start) as u64) }
}

#[derive(Default)]
struct Speed { since: u32, frames: u32, spent: u32, worst: u32 }
struct App { window: Rc<MinimalSoftwareWindow>, ui: Main, speed: RefCell<Speed>, touch: Cell<Touch> }
/// A finger that rests is never quite still. Until it has gone this many pixels it has not moved: else a tap in a text selects some of it.
const STILL: i32 = 12;
#[derive(Clone, Copy, PartialEq)] enum Touch { None, Still(i32, i32), Moving }
struct Slot(RefCell<Option<Rc<App>>>);
unsafe impl Sync for Slot {} // one thread only, see above
static APP: Slot = Slot(RefCell::new(None));
fn app() -> Option<Rc<App>> { APP.0.borrow().clone() }

/* ---- Home Assistant link status, shown as State.link ---- */
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};
static HA_CONFIGURED: AtomicU8 = AtomicU8::new(0);  // 0 not set up, 1 off, 2 publishing
static HA_PUBLISH: AtomicU8 = AtomicU8::new(0);     // 0 idle, 1 connecting, 2 ok, 3 failed
static HA_WHEN: AtomicU32 = AtomicU32::new(0);      // tick of the last good publish
static HA_WHY: AtomicU32 = AtomicU32::new(0);       // of the last failure: an HTTP status, or an error number of the network

fn refresh_configured() {
    HA_CONFIGURED.store(match crate::ha::Config::stored() {
        None => 0,
        Some(c) if c.enabled && !c.host.is_empty() && !c.token.is_empty() => 2,
        Some(_) => 1,
    }, Relaxed);
}

/// What is known of a failure, as one number: an HTTP status, an error number of the network, or 20000 and more for BearSSL's.
fn why(e: &http::Error) -> u32 {
    use {http::Error::*, sys::net::NetError};
    match e {
        Status(n) => *n as u32,
        Tls(n) => 20000 + *n as u32,
        Net(NetError::Connect(n) | NetError::Socket(n) | NetError::Resolve(n) | NetError::Send(n) | NetError::Recv(n)) => *n as u32,
        _ => 0,
    }
}
fn why_text(n: u32) -> String {
    match n {
        10013 => "the unit does not let the app onto the network (10013)".into(),
        401 => "Home Assistant refused the token".into(),
        403 => "Home Assistant, or what is before it, refuses the car (403)".into(),
        502 | 503 | 504 | 520..=530 => "the server is there, but Home Assistant does not answer".into(),
        11001..=11004 => "the car is offline, or the server's name is wrong".into(),
        20054 => "the server's certificate is out of date, or the car's clock is wrong".into(),
        20056 => "the server's certificate is for another name".into(),
        20062 => "the server's certificate is not from a known authority".into(),
        n if n > 20000 => format!("no secure connection ({})", n - 20000),
        0 => "no good answer — check the server and port".into(),
        n => format!("no good answer ({n}) — check the server and port"),
    }
}

fn link_text() -> String {
    match HA_CONFIGURED.load(Relaxed) {
        0 => "Not set up: put CarToHa.txt on a USB stick, or fill this in".into(),
        1 => "publishing is off".into(),
        _ => match HA_PUBLISH.load(Relaxed) {
            1 => "connecting…".into(),
            2 => format!("published {}s ago", now().wrapping_sub(HA_WHEN.load(Relaxed)) / 1000),
            3 => why_text(HA_WHY.load(Relaxed)),
            4 => "nothing to publish: no data from the car".into(),
            _ => "waiting to publish…".into(),
        },
    }
}

fn heading_text(deg: f32) -> String {
    let pts = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    format!("{} {:.0}", pts[(((deg + 22.5) / 45.0) as usize) % 8], deg)
}

fn source_text() -> &'static str {
    match telemetry::source() {
        telemetry::Source::Car => "From the car. Which signal is the gear is not known yet",
        telemetry::Source::Demo => "Demo, not from the car",
        telemetry::Source::HeldBack => "Not reading the car: the app ended twice while it did. The next start tries again",
        telemetry::Source::Nothing => "This car gives the app no data",
    }
}

/// Settings that were entered or came from a stick: kept, and used from the next publish on.
fn use_settings(cfg: &ha::Config) {
    unit::save("ha", &cfg.to_record());
    refresh_configured();
    HA_PUBLISH.store(0, Relaxed);
    forget_permit();
}

/// While the app is on the screen: a CarToHa.txt on a USB stick sets it up, so that nobody has to type a token in a car.
/// The same file counts once in a run, so what is entered by hand afterwards stays.
fn look_at_stick(ui: &Main) {
    static LOOKED: AtomicU32 = AtomicU32::new(0);
    static SEEN: AtomicU32 = AtomicU32::new(0);         // the checksum of the last one
    let t = now();
    if LOOKED.load(Relaxed) != 0 && t.wrapping_sub(LOOKED.load(Relaxed)) < 3000 { return }
    LOOKED.store(t.max(1), Relaxed);
    // the second name is what Notepad makes of the first where Windows hides the endings
    let Some(raw) = unit::read_stick("CarToHa.txt").or_else(|| unit::read_stick("CarToHa.txt.txt")) else { return };
    let sum = unit::checksum([&raw, &[]]).max(1);
    if SEEN.swap(sum, Relaxed) == sum { return }
    let s = ui.global::<State>();
    match ha::Config::from_text(&raw) {
        Ok(cfg) => {
            use_settings(&cfg);
            load_settings(ui);
            s.set_ha_title("Home Assistant: set up from the USB stick".into());
            log("[ha] set up from the USB stick");
        }
        Err(why) => {
            s.set_ha_title(format!("CarToHa.txt on the USB stick: {why}").into());
            log(&format!("[ha] CarToHa.txt: {why}"));
        }
    }
}

/// Load the saved Home Assistant settings into the fields. May be from an older version of the app.
fn load_settings(ui: &Main) {
    let s = ui.global::<State>();
    if let Some(c) = ha::Config::stored() {
        s.set_ha_host(c.host.into());
        s.set_ha_port(format!("{}", c.port).into());
        s.set_ha_token(c.token.into());
        s.set_ha_prefix(c.prefix.into());
        s.set_ha_enabled(c.enabled);
        log("[ha] settings loaded");
    }
    refresh_configured();
}

/// What stands in the fields, with the address in the form that is kept. Without a server it is not an error.
fn typed(ui: &Main) -> Result<ha::Config, &'static str> {
    let s = ui.global::<State>();
    let prefix = s.get_ha_prefix();
    let prefix = prefix.as_str().trim();
    let port = s.get_ha_port().as_str().trim().parse().ok();
    let mut cfg = ha::Config {
        host: s.get_ha_host().as_str().trim().into(),
        port: port.unwrap_or(8123),
        token: s.get_ha_token().as_str().trim().into(),
        prefix: if prefix.is_empty() { "volvo" } else { prefix }.into(),
        enabled: s.get_ha_enabled(),
    };
    if !cfg.host.is_empty() { cfg.set_address(port)? }
    Ok(cfg)
}

#[no_mangle] pub extern "C" fn app_start() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    slint::platform::set_platform(Box::new(Unit { window: window.clone(), start: now() })).unwrap();
    let ui = Main::new().unwrap();
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: SCALE });
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.on_open_full(|| unsafe { host_full_screen() });
    load_settings(&ui);
    let weak = ui.as_weak();
    ui.global::<State>().on_save_settings(move || {
        let Some(ui) = weak.upgrade() else { return };
        let s = ui.global::<State>();
        let cfg = match typed(&ui) { Ok(c) => c, Err(why) => { s.set_ha_title(format!("Not saved: {why}").into()); return } };
        s.set_ha_title("Home Assistant".into());
        s.set_ha_host(cfg.host.as_str().into());
        s.set_ha_port(format!("{}", cfg.port).into());
        use_settings(&cfg);
        s.set_link(link_text().into());
        s.set_test("Saved".into());
    });
    let weak = ui.as_weak();
    ui.global::<State>().on_test_settings(move || if let Some(ui) = weak.upgrade() { begin_test(&ui) });
    let weak = ui.as_weak();
    ui.global::<State>().on_check_car(move || if let Some(ui) = weak.upgrade() { begin_check(&ui) });
    let w = window.clone();
    ui.global::<Keys>().on_press(move |text| {
        w.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        w.dispatch_event(WindowEvent::KeyReleased { text });
    });
    ui.show().unwrap();
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    *APP.0.borrow_mut() = Some(Rc::new(App { window, ui, speed: Default::default(), touch: Cell::new(Touch::None) }));
    log(&format!("[tele] source: {:?}", telemetry::init()));
    log("[ui] ready");
}

/// The place the app has on the screen, in pixels. Its first `banner` lines get no touches.
#[no_mangle] pub extern "C" fn app_place(x: i32, y: i32, w: u32, h: u32, full: i32, banner: i32) {
    let Some(a) = app() else { return };
    a.ui.set_full(full != 0);
    a.ui.set_banner(banner as f32 / SCALE);
    log(&format!("[ui] {w} x {h} at {x}, {y}"));
    a.window.set_size(slint::PhysicalSize::new(w, h));
    a.window.request_redraw();
}

/// kind: 0 released, 1 pressed, 2 moved, 3 taken away; x and y in pixels within the place.
#[no_mangle] pub extern "C" fn app_touch(kind: i32, x: i32, y: i32) {
    let Some(a) = app() else { return };
    match (kind, a.touch.get()) {
        (1, _) => a.touch.set(Touch::Still(x, y)),
        (2, Touch::Still(x0, y0)) if (x - x0).abs().max((y - y0).abs()) < STILL => return,
        (2, _) => a.touch.set(Touch::Moving),
        _ => {}
    }
    // a still finger is released where it was pressed
    let (x, y) = match a.touch.get() { Touch::Still(x0, y0) => (x0, y0), _ => (x, y) };
    if kind != 1 && kind != 2 { a.touch.set(Touch::None) }
    let (position, button) = (LogicalPosition::new(x as f32 / SCALE, y as f32 / SCALE), PointerEventButton::Left);
    match kind {
        1 => { a.window.dispatch_event(WindowEvent::PointerMoved { position }); a.window.dispatch_event(WindowEvent::PointerPressed { position, button }) }
        2 => a.window.dispatch_event(WindowEvent::PointerMoved { position }),
        0 => { a.window.dispatch_event(WindowEvent::PointerReleased { position, button }); a.window.dispatch_event(WindowEvent::PointerExited) }
        _ => a.window.dispatch_event(WindowEvent::PointerExited),
    }
}

/* ---- leave to go onto the network: host/permit.cpp. All of it on the GUI thread ---- */
static WAY: AtomicU8 = AtomicU8::new(0);            // 0 none was needed yet, 1 to 3 the one that is in use
static WAY_WORKED: AtomicBool = AtomicBool::new(false);
static WAY_ROUNDS: AtomicU8 = AtomicU8::new(0);

/// The firewall has refused a connection: the next way, or the same once more if it had worked. True: worth trying again.
fn ask_permit(cfg: &ha::Config) -> bool {
    let (name, tls) = cfg.server();
    let mut host: Vec<u8> = name.bytes().filter(|b| *b != 0).collect();
    let ips = sys::net::addresses();
    host.push(0);
    let mut way = WAY.load(Relaxed);
    if WAY_WORKED.swap(false, Relaxed) && way > 0 { way -= 1 }
    while WAY_ROUNDS.load(Relaxed) < 3 {
        way += 1;
        if way > 3 { way = 0; WAY_ROUNDS.fetch_add(1, Relaxed); continue }
        WAY.store(way, Relaxed);
        log(&format!("[net] the unit's firewall refuses: way {way}"));
        if unsafe { host_permit(way as i32, host.as_ptr(), cfg.port as i32, tls as i32, ips.as_ptr(), ips.len() as i32) } == 1 { return true }
    }
    false
}
fn forget_permit() {
    unsafe { host_permit_release() }
    WAY.store(0, Relaxed); WAY_WORKED.store(false, Relaxed); WAY_ROUNDS.store(0, Relaxed);
}

/// A publish or a test is under way: one at a time, as they share the list of the server's addresses.
static BUSY: AtomicBool = AtomicBool::new(false);

struct Test { cfg: ha::Config, after: u32 }
struct Tests(RefCell<Option<Test>>);
unsafe impl Sync for Tests {} // the GUI thread only
static TEST: Tests = Tests(RefCell::new(None));

fn same_server(a: &ha::Config) -> bool { ha::Config::active().is_some_and(|b| b.host == a.host && b.port == a.port) }

/// The button Test: what is typed in, saved or not.
fn begin_test(ui: &Main) {
    let s = ui.global::<State>();
    let cfg = match typed(ui) {
        _ if s.get_ha_host().as_str().trim().is_empty() => Err("enter the server first"),
        _ if s.get_ha_token().as_str().trim().is_empty() => Err("enter the token first"),
        Ok(c) if !c.token.bytes().all(|b| b.is_ascii_graphic()) => Err("the token has a space or a strange character in it"),
        r => r,
    };
    match cfg {
        Err(why) => s.set_test(format!("Not tested: {why}").into()),
        Ok(cfg) => {
            if !same_server(&cfg) { forget_permit() } // the way that was opened is for the other one
            s.set_testing(true);
            s.set_test("Testing…".into());
            *TEST.0.borrow_mut() = Some(Test { cfg, after: now() });
        }
    }
}

fn test_tick() {
    if BUSY.load(Relaxed) || !TEST.0.borrow().as_ref().is_some_and(|t| now().wrapping_sub(t.after) < 1 << 31) { return }
    let Some(Test { cfg, .. }) = TEST.0.borrow_mut().take() else { return };
    BUSY.store(true, Relaxed);
    log("[ha] testing");
    let (t, asked) = (now(), cfg.clone());
    let started = unit::background(move |_| ha::check(&cfg), move |news| {
        let unit::News::Done(r) = news else { return };
        BUSY.store(false, Relaxed);
        let ms = now().wrapping_sub(t);
        if let ha::Check::Failed(e) = &r {
            log(&format!("[ha] test failed: {e:?} after {ms} ms"));
            if why(e) == 10013 && ask_permit(&asked) { // the unit needs a moment to open the way
                *TEST.0.borrow_mut() = Some(Test { cfg: asked.clone(), after: now().wrapping_add(2500) });
                return;
            }
        }
        let text = match r {
            ha::Check::Good => {
                WAY_WORKED.store(true, Relaxed);
                WAY_ROUNDS.store(0, Relaxed);
                format!("It works: Home Assistant accepts the car ({}.{} s)", ms / 1000, ms % 1000 / 100)
            }
            ha::Check::WrongToken => "Home Assistant answers, but does not accept this token".into(),
            ha::Check::NotAdmin => "The token works, but its user is not an administrator, so Home Assistant would refuse the car's data".into(),
            ha::Check::NotHomeAssistant => "A server answers, but it is not Home Assistant".into(),
            ha::Check::Failed(e) => format!("Failed: {}", why_text(why(&e))),
        };
        log(&format!("[ha] test: {text}"));
        end_test(&text, &asked);
    });
    if started.is_none() { BUSY.store(false, Relaxed); if let Some(a) = app() { a.ui.global::<State>().set_testing(false) } }
}
fn end_test(text: &str, tested: &ha::Config) {
    if !same_server(tested) { forget_permit() }
    let Some(a) = app() else { return };
    let s = a.ui.global::<State>();
    s.set_testing(false);
    // not for what has been typed since
    let now = typed(&a.ui).is_ok_and(|c| c.host == tested.host && c.port == tested.port && c.token == tested.token);
    let saved = ha::Config::stored().is_some_and(|c| c.host == tested.host && c.port == tested.port && c.token == tested.token);
    s.set_test(if !now { "".into() } else if text.starts_with("It works") && !saved { format!("{text}. Now press Save").into() } else { text.into() });
}

/* ---- the button "Check car": src/gateway.rs ---- */

struct Check { after: u32, permitted: bool, running: Option<unit::Task> }
struct Checks(RefCell<Option<Check>>);
unsafe impl Sync for Checks {} // the GUI thread only
static CHECK: Checks = Checks(RefCell::new(None));

/// Worked out from the position. A standing car's jumps by a metre or two do not count.
fn moving() -> bool { telemetry::sample().speed_kmh.is_some_and(|v| v >= 5.0) }

fn begin_check(ui: &Main) {
    let s = ui.global::<State>();
    if CHECK.0.borrow().is_some() { return }
    if moving() { s.set_check("Not checked: the car is moving. Park first".into()); log("[gate] not while the car moves"); return }
    log("[gate] checking");
    s.set_checking(true);
    s.set_check("Asking the car…".into());
    *CHECK.0.borrow_mut() = Some(Check { after: now(), permitted: false, running: None });
}

fn check_tick() {
    let permitted = {
        let c = CHECK.0.borrow();
        let Some(c) = c.as_ref() else { return };
        if let Some(task) = &c.running { if moving() { task.stop() } return }
        if BUSY.load(Relaxed) || now().wrapping_sub(c.after) >= 1 << 31 { return }
        c.permitted
    };
    if moving() { end_check("Not checked: the car is moving. Park first"); return }
    BUSY.store(true, Relaxed);
    let t = now();
    let (to, networks) = gateway::places();
    let ask = to.clone();
    let task = unit::background(move |line| gateway::check(line, &ask, &networks), move |news| {
        let r = match news {
            unit::News::Progress(n) => {
                if let Some(a) = app() { a.ui.global::<State>().set_check(format!("The car lets the app in. Question {n} of {}…", gateway::QUESTIONS).into()) }
                return;
            }
            unit::News::Done(r) => r,
        };
        BUSY.store(false, Relaxed);
        if matches!(r.outcome, gateway::Outcome::None(10013)) && !permitted {
            log("[gate] the unit's firewall refuses");
            if unsafe { host_car_permit(gateway::PORT as i32, to.as_ptr(), to.len() as i32) } == 1 {
                *CHECK.0.borrow_mut() = Some(Check { after: now().wrapping_add(2500), permitted: true, running: None });
                return;
            }
        }
        for l in r.text.lines().filter(|l| !l.is_empty()) { log(&format!("[gate] {l}")) }
        log(&format!("[gate] done after {} ms", now().wrapping_sub(t)));
        let mut text = match r.outcome {
            gateway::Outcome::In { values, answered: 0 } if values.is_empty() => "The car lets the app in, but none of its computers answered. Is the ignition on?".into(),
            gateway::Outcome::In { values, answered } => {
                let list = if values.is_empty() { String::new() } else { format!(": {}", values.join(", ")) };
                format!("It works: {answered} of {} questions answered, {} values{list}", gateway::QUESTIONS, values.len())
            }
            gateway::Outcome::Refused(code) => format!("The car's gateway is there, but does not let the app in (code {code:#04x})"),
            gateway::Outcome::Mute => "The car's gateway is there, but gives no answer that is understood".into(),
            gateway::Outcome::None(10013) => "The unit does not let the app onto the car's network (10013)".into(),
            gateway::Outcome::None(n) => format!("The car's gateway does not answer ({n}), so there is no data to be had in this way"),
            gateway::Outcome::Stopped => "Stopped: the car is moving. Park first".into(),
        };
        let kept = unit::write("car-check.txt", r.text.as_bytes());
        text.push_str(if kept && unsafe { host_copy_logs() } > 0 { ".\nThe result is on the USB stick: CarToHa-check.txt" } else { ".\nNo USB stick: put one in, and wait a minute for the result" });
        end_check(&text);
    });
    match task {
        Some(task) => if let Some(c) = CHECK.0.borrow_mut().as_mut() { c.running = Some(task) },
        None => { BUSY.store(false, Relaxed); end_check("Not checked: the unit has no room for it now") }
    }
}

fn end_check(text: &str) {
    unsafe { host_car_permit(gateway::PORT as i32, core::ptr::null(), 0) };
    CHECK.0.borrow_mut().take();
    log(&format!("[gate] shown: {}", text.replace('\n', " ")));
    if let Some(a) = app() {
        let s = a.ui.global::<State>();
        s.set_check(text.into());
        s.set_checking(false);
    }
}

/// Publishes the telemetry to Home Assistant on a cadence, from a worker thread (the network
/// blocks). Does nothing until the app is set up (no "ha" config). Runs even while the tile is
/// closed, so the car keeps reporting.
fn publish_tick() {
    static LAST: AtomicU32 = AtomicU32::new(0);
    static EVERY: AtomicU32 = AtomicU32::new(10_000);
    let t = now();
    if LAST.load(Relaxed) != 0 && t.wrapping_sub(LAST.load(Relaxed)) < EVERY.load(Relaxed) { return }
    if BUSY.load(Relaxed) { return }
    let Some(cfg) = ha::Config::active() else { return };
    let every = if cfg.server().1 { 30_000 } else { 10_000 }; // out on the internet it is somebody's data plan
    EVERY.store(every, Relaxed);
    let snap = telemetry::sample();
    LAST.store(t.max(1), Relaxed);
    if snap.is_empty() { HA_PUBLISH.store(4, Relaxed); return }
    BUSY.store(true, Relaxed);
    HA_PUBLISH.store(1, Relaxed);
    let asked = cfg.clone();
    log("[ha] sending");
    let started = unit::background(move |_| ha::publish(&cfg, &snap), move |news| {
        if let unit::News::Done(r) = news {
            BUSY.store(false, Relaxed);
            match r {
                Ok(()) => { HA_PUBLISH.store(2, Relaxed); HA_WHEN.store(now(), Relaxed); WAY_WORKED.store(true, Relaxed); WAY_ROUNDS.store(0, Relaxed); log(&format!("[ha] published after {} ms", now().wrapping_sub(t))); }
                Err(e) => {
                    HA_WHY.store(why(&e), Relaxed);
                    HA_PUBLISH.store(3, Relaxed); log(&format!("[ha] publish failed: {e:?} after {} ms", now().wrapping_sub(t)));
                    // sooner than after ten seconds, but not before the unit has had two to open the way
                    if HA_WHY.load(Relaxed) == 10013 && ask_permit(&asked) { LAST.store(now().wrapping_sub(every - 3000).max(1), Relaxed) }
                }
            }
        }
    });
    if started.is_none() { BUSY.store(false, Relaxed); HA_PUBLISH.store(3, Relaxed); }
}

/// Brings the news of second threads, also while the tile is closed.
#[no_mangle] pub extern "C" fn app_poll() {
    static BEAT: AtomicU32 = AtomicU32::new(0);
    static STARTED: AtomicU32 = AtomicU32::new(0);
    let t = now();
    if STARTED.load(Relaxed) == 0 { STARTED.store(t.max(1), Relaxed) }
    let before = BEAT.swap(t.max(1), Relaxed);
    if before != 0 && t.wrapping_sub(before) > 2000 { log(&format!("[ui] stood still for {} ms", t.wrapping_sub(before))) }
    telemetry::settle();
    if let Some(line) = telemetry::watch() { log(&line) }
    more::beat(STARTED.load(Relaxed), &|s| log(s));
    test_tick();
    check_tick();
    publish_tick();
    unit::poll()
}
#[no_mangle] pub extern "C" fn app_hidden() { unit::flush() }

/// Moves timers and animations on.
#[no_mangle] pub extern "C" fn app_tick() {
    let Some(a) = app() else { return };
    // the keyboard moves the page, so it waits until the finger is off the screen
    let (keys, focused) = (a.ui.global::<Keys>(), a.ui.get_typing());
    if !focused || a.touch.get() == Touch::None { keys.set_open(focused) }
    slint::platform::update_timers_and_animations();
    if !focused { look_at_stick(&a.ui) }
    let t = now();
    {
        static UI: AtomicU32 = AtomicU32::new(0);
        static LOG: AtomicU32 = AtomicU32::new(0);
        if t.wrapping_sub(UI.load(Relaxed)) >= 500 {
            UI.store(t, Relaxed);
            let snap = telemetry::sample();
            let st = a.ui.global::<State>();
            st.set_source(source_text().into());
            st.set_gear(snap.gear.map_or("—", |g| g.label()).into());
            st.set_speed(snap.speed_kmh.map_or("—".into(), |v| format!("{v:.0} km/h").into()));
            st.set_heading(snap.heading_deg.map_or("—".into(), |v| heading_text(v).into()));
            st.set_coords(snap.position.map_or("no fix".into(), |(lat, lon)| format!("{lat:.5}, {lon:.5}").into()));
            st.set_link(link_text().into());
            if t.wrapping_sub(LOG.load(Relaxed)) >= 10_000 { LOG.store(t, Relaxed); log(&snap.summary()); }
        }
    }
    let mut s = a.speed.borrow_mut();
    if t.wrapping_sub(s.since) >= 5000 {
        if s.frames > 0 { log(&format!("[ui] {} frames in {} ms, drawing {} ms, slowest {} ms", s.frames, t.wrapping_sub(s.since), s.spent, s.worst)) }
        *s = Speed { since: t, ..Default::default() };
    }
}

/// Draws what changed. Returns 1 and the first and last+1 changed line if there was anything.
/// # Safety
/// buf holds stride * lines pixels, at least as many as the place needs.
#[no_mangle] pub unsafe extern "C" fn app_draw(buf: *mut Rgb565Pixel, stride: usize, lines: usize, from: *mut i32, to: *mut i32) -> i32 {
    let Some(a) = app() else { return 0 };
    let px = core::slice::from_raw_parts_mut(buf, stride * lines);
    let t = now();
    let mut changed = None;
    a.window.draw_if_needed(|r| {
        let region = r.render(px, stride);
        let (o, s) = (region.bounding_box_origin(), region.bounding_box_size());
        if s.width > 0 && s.height > 0 { changed = Some((o.y, o.y + s.height as i32)) }
    });
    let Some((y0, y1)) = changed else { return 0 };
    let mut s = a.speed.borrow_mut();
    let took = now().wrapping_sub(t);
    s.frames += 1; s.spent += took; s.worst = s.worst.max(took);
    *from = y0.max(0); *to = y1.min(lines as i32);
    1
}
