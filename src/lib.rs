// SPDX-License-Identifier: GPL-3.0-only
//! The app's Slint side. It draws into a buffer of RGB565 pixels that host/host.cpp puts on the unit's screen.
//! Every function here is called on the host's GUI thread.
#![no_std]
extern crate alloc;
use alloc::{boxed::Box, format, rc::Rc, vec::Vec, string::String};
use core::{alloc::{GlobalAlloc, Layout}, cell::{Cell, RefCell}, time::Duration};
use slint::platform::{software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel}, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{LogicalPosition, Model, ModelRc, VecModel};
slint::include_modules!();
#[allow(dead_code)] mod unit;
#[allow(dead_code)] mod telemetry;
#[allow(dead_code)] mod sys;
#[allow(dead_code)] mod http;
mod buttons;
mod car_list;
mod choices;
mod climate;
mod controls;
mod ha;
mod journal;
mod late;
mod list;
mod more;
mod motion;
mod oil;
mod peek;
mod probe;
mod say;
mod service;
mod settings;
mod trip;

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

/// Slint's clock is this many milliseconds ahead, see app_touch.
static LIFTED: AtomicU32 = AtomicU32::new(0);

struct Unit { window: Rc<MinimalSoftwareWindow>, start: u32 }
impl Platform for Unit {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> { Ok(self.window.clone()) }
    fn duration_since_start(&self) -> Duration { Duration::from_millis(now().wrapping_sub(self.start) as u64 + LIFTED.load(Relaxed) as u64) }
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
static HA_FAILS: AtomicU32 = AtomicU32::new(0);     // one after the other, since the last good publish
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
        0 => "Not set up: put CarToHa.txt on a USB stick, or open this and fill it in".into(),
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
        telemetry::Source::Car => "From the car",
        telemetry::Source::Demo => "Demo, not from the car",
        telemetry::Source::HeldBack => "Not reading the car: the app ended twice while it did. The next start tries again",
        telemetry::Source::Nothing => "This car gives the app no data",
    }
}

/// Settings that were entered or came from a stick: kept, and used from the next publish on.
fn use_settings(cfg: &ha::Config) {
    if cfg.log && ha::Config::stored().is_some_and(|c| !c.log) { journal::skip() }
    unit::save("ha", &cfg.to_record());
    refresh_configured();
    HA_PUBLISH.store(0, Relaxed);
    HA_FAILS.store(0, Relaxed);
    TOLD.0.borrow_mut().sent.clear();
    late::forget();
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
    let text = ha::decode(&raw);
    let all = ha::Config::from_text(&text).map_err(String::from).and_then(|cfg| Ok((cfg, buttons::from_text(&text)?)));
    match all {
        Ok((cfg, new)) => {
            use_settings(&cfg);
            log(&format!("[ha] {} buttons", new.len()));
            buttons::replace(new); // all of them: with a file that has none, they are gone
            load_settings(ui);
            s.set_ha_title("Home Assistant: set up from the USB stick".into());
            log("[ha] set up from the USB stick");
        }
        Err(why) => {
            s.set_ha_title(format!("CarToHa.txt on the USB stick: {why}").into());
            s.set_page(2);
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
        s.set_ha_log(c.log);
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
        log: s.get_ha_log(),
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
    if HA_CONFIGURED.load(Relaxed) == 0 { ui.global::<State>().set_page(2) } // nothing works before that
    buttons::load();
    ui.global::<State>().on_press(|i| { buttons::tap(i as usize); TAPPED.store(true, Relaxed) });
    ui.global::<State>().on_climate_press(|i| { let _ = climate::press(i as usize, &|s| log(s)); TAPPED.store(true, Relaxed) });
    ui.global::<State>().on_try_out(|i| { controls::tap(i as usize, &|s| log(s)); TAPPED.store(true, Relaxed) });
    ui.global::<State>().on_try_say(|i| { say::tap(i as usize, &|s| log(s)); TAPPED.store(true, Relaxed) });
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
    let w = window.clone();
    ui.global::<Keys>().on_press(move |text| {
        w.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        w.dispatch_event(WindowEvent::KeyReleased { text });
    });
    ui.show().unwrap();
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    *APP.0.borrow_mut() = Some(Rc::new(App { window, ui, speed: Default::default(), touch: Cell::new(Touch::None) }));
    if let Some(raw) = unit::load("address") { sys::net::remember(&raw) }
    if let Some(r) = unit::load("trip").and_then(|raw| trip::Report::from_record(&raw)) { telemetry::set_trip(r) }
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
    // When a finger is lifted, Slint flings the page on with the speed of the last few touches. A busy unit gives those in
    // bursts, which looks like a very fast finger: a short drag threw the page to its end (0.9.13). A finger that has
    // rested for 40 ms does not fling, so for Slint every one has: the page goes as far as the finger, and no further.
    if kind != 1 && kind != 2 && a.touch.get() == Touch::Moving {
        LIFTED.fetch_add(50, Relaxed);
        slint::platform::update_timers_and_animations();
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

/// A tap on one of the buttons. It goes before all else, but not beside it: see BUSY.
fn press_tick() {
    if BUSY.load(Relaxed) { return }
    let Some(p) = buttons::next() else { return };
    let which = p.which;
    let Some(cfg) = ha::Config::complete() else { return buttons::end(which, buttons::End::NotSent(401)) };
    BUSY.store(true, Relaxed);
    log(&format!("[ha] button {}", which + 1)); // never its name or its entity: the log is meant to be shown to others
    let (t, asked, button) = (now(), cfg.clone(), p.button.clone());
    let mut p = Some(p);
    let started = unit::background(move |_| buttons::send(&cfg, &button), move |news| {
        let unit::News::Done(how) = news else { return };
        BUSY.store(false, Relaxed);
        let ms = now().wrapping_sub(t);
        log(&format!("[ha] button {}: {} after {ms} ms", which + 1, match how {
            buttons::End::Done => "done".into(),
            buttons::End::Refused(n) => format!("refused {n}"),
            buttons::End::NotSent(n) => format!("not sent {n}"),
            buttons::End::Unknown => "no answer".into(),
        }));
        // refused by the unit's own firewall: the way is opened, and as nothing went out it may go once more
        if how == buttons::End::NotSent(10013) && ask_permit(&asked) { if let Some(p) = p.take() { return buttons::again(p) } }
        if how == buttons::End::Done { WAY_WORKED.store(true, Relaxed); WAY_ROUNDS.store(0, Relaxed) }
        buttons::end(which, how);
    });
    if started.is_none() { BUSY.store(false, Relaxed); buttons::end(which, buttons::End::NotSent(0)) }
}
fn show_buttons(st: &State) {
    let all: Vec<Act> = buttons::shown().into_iter().map(|(name, note, how)| Act { name: name.into(), note: note.into(), how }).collect();
    show(&st.get_first(), all[..all.len().min(3)].to_vec(), |m| st.set_first(m));
    show(&st.get_buttons(), all, |m| st.set_buttons(m));
    st.set_trouble(buttons::trouble().into());
    if st.get_page() == 0 {
        let (all, text) = climate::shown();
        show(&st.get_climate(), all.into_iter().map(|(name, note, how)| Act { name: name.into(), note: note.into(), how }).collect(), |m| st.set_climate(m));
        st.set_climate_text(text.into());
        let (all, text) = controls::shown();
        show(&st.get_tests(), all.into_iter().map(|(name, note, how)| Act { name: name.into(), note: note.into(), how }).collect(), |m| st.set_tests(m));
        st.set_tested(text.into());
        let (all, text) = say::shown();
        show(&st.get_says(), all.into_iter().map(|(name, note, how)| Act { name: name.into(), note: note.into(), how }).collect(), |m| st.set_says(m));
        st.set_said(text.into());
    }
}

/* ---- what is sent only when it has changed ---- */

struct Sent { sum: u32, when: u32, entity: String }
struct ToHa { sent: Vec<Sent>, health: ha::Health }
struct Told(RefCell<ToHa>);
unsafe impl Sync for Told {} // the GUI thread only
static TOLD: Told = Told(RefCell::new(ToHa { sent: Vec::new(), health: ha::Health { shown: false, failed_shown: 0, failed_hidden: 0, last_failure: String::new(), longest_gap_s: 0, running_min: 0 } }));
const AGAIN_MS: u32 = 600_000;

fn is_new(i: &ha::Item) -> bool {
    let sum = unit::checksum([i.json.as_bytes(), &[]]);
    !TOLD.0.borrow().sent.iter().any(|s| s.entity == i.entity && s.sum == sum && now().wrapping_sub(s.when) < AGAIN_MS)
}
fn have_sent(items: &[ha::Item]) {
    let sent = &mut TOLD.0.borrow_mut().sent;
    for i in items {
        sent.retain(|s| s.entity != i.entity);
        sent.push(Sent { sum: unit::checksum([i.json.as_bytes(), &[]]), when: now(), entity: i.entity.clone() });
    }
}

/// Small things to find again after a restart: the trip, and the server's address. Each only when it has changed.
fn keep() {
    struct Last(RefCell<[u32; 2]>);
    unsafe impl Sync for Last {} // the GUI thread only
    static LAST: Last = Last(RefCell::new([0; 2]));
    let trip = telemetry::trip();
    let records = [("trip", if trip.moved == 0 { Vec::new() } else { trip.to_record().into_bytes() }), ("address", sys::net::remembered())];
    for (i, (name, raw)) in records.iter().enumerate() {
        let sum = unit::checksum([raw, &[]]);
        if !raw.is_empty() && core::mem::replace(&mut LAST.0.borrow_mut()[i], sum) != sum { unit::save(name, raw); }
    }
}

/// After a lost connection, and after news such as the car having been parked.
const AGAIN_SOON_MS: u32 = 5000;

/// Out on the internet it is somebody's data plan, so every thirty seconds is enough for a car that stands. One that drives tells
/// more often: the place where it is parked should have arrived before the phone, and with it the internet, leaves the car.
const STANDING_MS: u32 = 30_000;
const DRIVING_MS: u32 = 10_000;
const MOVED_M: f64 = 25.0;
struct Place(Cell<Option<(f64, f64)>>);
unsafe impl Sync for Place {} // the GUI thread only
static ARRIVED: Place = Place(Cell::new(None)); // the last one that Home Assistant has taken
fn has_moved() -> bool {
    match (telemetry::place_now(), ARRIVED.0.get()) { (Some(a), Some(b)) => trip::metres_between(a, b) >= MOVED_M, (a, _) => a.is_some() }
}

/// Notes the way while nothing gets through: after a failure, or when a sending takes long. Every ten seconds, as it would have been sent.
fn keep_way() {
    static KEPT: AtomicU32 = AtomicU32::new(0);
    let t = now();
    if HA_CONFIGURED.load(Relaxed) != 2 || t.wrapping_sub(KEPT.load(Relaxed)) < DRIVING_MS { return }
    let slow = HA_PUBLISH.load(Relaxed) == 1 && t.wrapping_sub(LAST.load(Relaxed)) >= DRIVING_MS;
    if HA_FAILS.load(Relaxed) == 0 && !slow { return }
    KEPT.store(t, Relaxed);
    late::keep(&telemetry::sample());
}

static LAST: AtomicU32 = AtomicU32::new(0); // when the last sending began, or is to be taken to have begun
/// Publishes the telemetry to Home Assistant on a cadence, from a worker thread (the network
/// blocks). Does nothing until the app is set up (no "ha" config). Runs even while the tile is
/// closed, so the car keeps reporting.
fn publish_tick() {
    static EVERY: AtomicU32 = AtomicU32::new(10_000);
    static SOON: AtomicBool = AtomicBool::new(false);
    let t = now();
    if telemetry::news() | choices::news() | oil::news() | service::news() | list::news() | probe::news() | say::news() | climate::news() { SOON.store(true, Relaxed) }
    let wait = if SOON.load(Relaxed) { AGAIN_SOON_MS } else { EVERY.load(Relaxed) };
    let gone = t.wrapping_sub(LAST.load(Relaxed));
    // not after a failure: that has its own pace, below
    if LAST.load(Relaxed) != 0 && gone < wait && !(gone >= DRIVING_MS && HA_FAILS.load(Relaxed) == 0 && has_moved()) { return }
    if BUSY.load(Relaxed) { return }
    let Some(cfg) = ha::Config::active() else { return };
    let every = if cfg.server().1 { STANDING_MS } else { DRIVING_MS };
    EVERY.store(every, Relaxed);
    let (snap, opened) = telemetry::sample_to_send();
    let place = snap.position;
    TOLD.0.borrow_mut().health.running_min = t.wrapping_sub(STARTED.load(Relaxed)) / 60_000;
    LAST.store(t.max(1), Relaxed);
    SOON.store(false, Relaxed);
    keep();
    let empty = snap.is_empty(); // the log and the app's state go out all the same: they may say why
    BUSY.store(true, Relaxed);
    HA_PUBLISH.store(1, Relaxed);
    let asked = cfg.clone();
    let items: Vec<ha::Item> = ha::items(&cfg, &snap, &telemetry::trip(), &TOLD.0.borrow().health).into_iter().filter(is_new).collect();
    let sending = items.clone();
    let (journal, end) = if cfg.log { let (j, end) = journal::next(&cfg); (j, Some(end)) } else { (Vec::new(), None) };
    let off: Vec<ha::Item> = (!cfg.log).then(|| journal::off(&cfg)).into_iter().filter(is_new).collect();
    let (mut extra, until) = late::next(&cfg);
    let n_late = extra.len();
    extra.extend(journal);
    extra.extend(off.iter().cloned());
    let failed = snap.clone();
    let (list, say) = (list::due(), say::due());
    log("[ha] sending");
    let started = unit::background(move |_| ha::publish(&cfg, &snap, &sending, &extra, list, say), move |news| {
        if let unit::News::Done(r) = news {
            BUSY.store(false, Relaxed);
            match r {
                Ok((list, say)) => {
                    if let Some(list) = list.filter(|_| same_server(&asked)) { list::answered(&list, &|s| log(s)) }
                    if let Some(say) = say.filter(|_| same_server(&asked)) { say::answered(&say, &|s| log(s)) }
                    let last = HA_WHEN.load(Relaxed);
                    if last != 0 { let h = &mut TOLD.0.borrow_mut().health; h.longest_gap_s = h.longest_gap_s.max(now().wrapping_sub(last) / 1000) }
                    HA_FAILS.store(0, Relaxed);
                    if same_server(&asked) { have_sent(&items); have_sent(&off); ARRIVED.0.set(place.or(ARRIVED.0.get()));
                        if let Some(end) = end { journal::taken(end) }
                        if let Some(at) = place { late::arrived(at) }
                        if n_late > 0 {
                            log(&format!("[ha] and {n_late} places from before"));
                            if late::taken(until) { SOON.store(true, Relaxed) }
                        }
                    }
                    HA_PUBLISH.store(if empty { 4 } else { 2 }, Relaxed); HA_WHEN.store(now().max(1), Relaxed); WAY_WORKED.store(true, Relaxed); WAY_ROUNDS.store(0, Relaxed); log(&format!("[ha] published after {} ms", now().wrapping_sub(t)));
                }
                Err(e) => {
                    telemetry::not_told(opened);
                    if same_server(&asked) { late::keep(&failed) }
                    HA_WHY.store(why(&e), Relaxed);
                    HA_PUBLISH.store(3, Relaxed); log(&format!("[ha] publish failed: {e:?} after {} ms", now().wrapping_sub(t)));
                    {
                        let h = &mut TOLD.0.borrow_mut().health;
                        if h.shown { h.failed_shown += 1 } else { h.failed_hidden += 1 }
                        h.last_failure = format!("{e:?}");
                    }
                    let fails = HA_FAILS.fetch_add(1, Relaxed);
                    let lost = matches!(e, http::Error::Net(_) | http::Error::BadResponse);
                    // sooner than after ten seconds, but not before the unit has had two to open the way
                    if HA_WHY.load(Relaxed) == 10013 { if ask_permit(&asked) { LAST.store(now().wrapping_sub(every - 3000).max(1), Relaxed) } }
                    // a connection that was lost is mostly back soon. Not for ever: a server that is away need not be asked so often
                    else if lost && fails < 20 { LAST.store(now().wrapping_sub(every - AGAIN_SOON_MS).max(1), Relaxed) }
                }
            }
        }
    });
    if started.is_none() { telemetry::not_told(opened); BUSY.store(false, Relaxed); HA_PUBLISH.store(3, Relaxed); }
}

static STARTED: AtomicU32 = AtomicU32::new(0);
/// Brings the news of second threads, also while the tile is closed.
#[no_mangle] pub extern "C" fn app_poll() {
    static BEAT: AtomicU32 = AtomicU32::new(0);
    let t = now();
    if STARTED.load(Relaxed) == 0 { STARTED.store(t.max(1), Relaxed) }
    let before = BEAT.swap(t.max(1), Relaxed);
    if before != 0 && t.wrapping_sub(before) > 2000 { log(&format!("[ui] stood still for {} ms", t.wrapping_sub(before))) }
    telemetry::settle();
    if let Some(line) = telemetry::watch() { log(&line) }
    settings::beat(&|s| log(s));
    choices::beat(&|s| log(s));
    oil::beat(&|s| log(s));
    service::beat(&|s| log(s));
    list::beat(&|s| log(s));
    probe::beat(&|s| log(s));
    more::beat(&|s| log(s));
    climate::beat(&|s| log(s));
    controls::beat(&|s| log(s));
    say::beat(&|s| log(s));
    press_tick();
    test_tick();
    keep_way();
    publish_tick();
    unit::poll()
}
#[no_mangle] pub extern "C" fn app_hidden() { TOLD.0.borrow_mut().health.shown = false; unit::flush() }

/// Puts lines into a list on the screen. Only those that are new, so that only they are drawn again.
fn show<T: Clone + PartialEq + 'static>(now: &ModelRc<T>, lines: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if now.row_count() != lines.len() { return set(ModelRc::new(VecModel::from(lines))) }
    for (i, l) in lines.into_iter().enumerate() { if now.row_data(i).as_ref() != Some(&l) { now.set_row_data(i, l) } }
}

static TAPPED: AtomicBool = AtomicBool::new(false); // a button: its new look is not to wait
/// Moves timers and animations on.
#[no_mangle] pub extern "C" fn app_tick() {
    TOLD.0.borrow_mut().health.shown = true;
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
        static BUTTONS: AtomicU32 = AtomicU32::new(0);
        let st = a.ui.global::<State>();
        if TAPPED.swap(false, Relaxed) || t.wrapping_sub(BUTTONS.load(Relaxed)) >= 100 { BUTTONS.store(t, Relaxed); show_buttons(&st) }
        // at once when the list was opened for the first time
        if t.wrapping_sub(UI.load(Relaxed)) >= 500 || st.get_page() == 1 && st.get_known().row_count() == 0 {
            UI.store(t, Relaxed);
            let snap = telemetry::sample();
            st.set_source(source_text().into());
            st.set_range(snap.range_km.map_or("—".into(), |v| format!("{v} km").into()));
            st.set_speed(snap.speed_kmh.map_or("—".into(), |v| format!("{v:.0} km/h").into()));
            st.set_heading(snap.heading_deg.map_or("—".into(), |v| heading_text(v).into()));
            if st.get_page() == 1 {
                let row = |(name, value): car_list::Line| Row { name: name.into(), value: value.into() };
                show(&st.get_known(), car_list::known(&snap, &telemetry::trip()).into_iter().map(row).collect(), |m| st.set_known(m));
                let mut raw = car_list::raw(&snap).into_iter().map(row);
                let pairs = core::iter::from_fn(|| Some(Pair { left: raw.next()?, right: raw.next().unwrap_or_default() })).collect();
                show(&st.get_raw(), pairs, |m| st.set_raw(m));
            }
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
