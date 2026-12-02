//! macOS teleprompter panel: a borderless, non-activating NSPanel (never takes the
//! keyboard from the app you're recording, never captured by OBS) hosting a WKWebView
//! that renders `panel.html`.
//!
//! Rust → page: `egz.config(cfg)`, `egz.load(script, restore)`, `egz.cmd(name)`, `egz.hover(b)`.
//! Page → Rust: JSON strings posted to `window.webkit.messageHandlers.egz`.
//!
//! Everything runs on the main thread; `command` can be called from any thread.

use super::script::{self, Script};
use super::{
    current_config, is_script_file, open_file, open_settings, publish_status, resolve_path, update_config,
    set_voice_note, Cmd, FileState, SavedState, WPM_RANGE, WPM_STEP,
};
use super::voice::{self, VoiceEvent};
use crate::config::{ScrollMode, TeleprompterConfig, TpFilter};
use objc::declare::ClassDecl;
use objc::runtime::{Class, Object, Protocol, Sel, BOOL, NO, YES};
use objc::{msg_send, sel, sel_impl};
use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Once;
use std::time::{Instant, SystemTime};

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

impl CGRect {
    fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
    }
    fn contains(&self, p: CGPoint) -> bool {
        p.x >= self.origin.x
            && p.x < self.origin.x + self.size.width
            && p.y >= self.origin.y
            && p.y < self.origin.y + self.size.height
    }
    fn top(&self) -> f64 {
        self.origin.y + self.size.height
    }
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    static NSPasteboardTypeString: *mut Object;
}

#[link(name = "Foundation", kind = "framework")]
extern "C" {
    static NSRunLoopCommonModes: *mut Object;
}

extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: unsafe extern "C" fn(*mut c_void));
    fn dispatch_after_f(
        when: u64,
        queue: *const c_void,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
    fn dispatch_time(when: u64, delta: i64) -> u64;
}

const NS_WINDOW_SHARING_NONE: usize = 0;
/// NSWindowStyleMaskNonactivatingPanel: clicks don't activate EGZ or steal focus.
const NONACTIVATING_PANEL: usize = 1 << 7;
/// NSFloatingWindowLevel: above normal apps, below the keycast / magnifier overlays.
const PANEL_LEVEL: isize = 3;
const MIN_W: f64 = 280.0;
const MIN_H: f64 = 160.0;
const TICK_SECS: f64 = 1.0 / 60.0;

const PANEL_HTML: &str = include_str!("panel.html");
const FONT_REGULAR: &[u8] = include_bytes!("../../assets/fonts/AtkinsonHyperlegible-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../../assets/fonts/AtkinsonHyperlegible-Bold.ttf");

/// A mouse press on the panel. It becomes a move (or a resize, from the bottom-right
/// corner) once the mouse travels a few points with the button held; a press that
/// doesn't move stays a normal click for the page.
#[derive(Clone, Copy)]
struct Drag {
    resize: bool,
    mouse: CGPoint,
    frame: CGRect,
    active: bool,
}

/// Points the mouse must travel before a press turns into a drag.
const DRAG_THRESHOLD: f64 = 4.0;
/// Size of the resize corner (bottom-right).
const RESIZE_CORNER: f64 = 26.0;

struct State {
    panel: *mut Object,
    web: *mut Object,
    timer: *mut Object,
    ready: bool,
    pending: Vec<String>,
    path: Option<PathBuf>,
    mtime: Option<SystemTime>,
    saved: Option<SavedState>,
    dirty: bool,
    last_save: Instant,
    hover: bool,
    drag: Option<Drag>,
    ticks: u32,
    /// Script word at the reading line (reported by the page).
    last_word: usize,
    /// (mic, language) the voice is running with.
    voice_key: (String, String),
    last_mouse: (i32, i32),
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        panel: null_mut(),
        web: null_mut(),
        timer: null_mut(),
        ready: false,
        pending: Vec::new(),
        path: None,
        mtime: None,
        saved: None,
        dirty: false,
        last_save: Instant::now(),
        hover: false,
        drag: None,
        ticks: 0,
        last_word: 0,
        voice_key: (String::new(), String::new()),
        last_mouse: (i32::MIN, i32::MIN),
    });
}

/// Runs `f` on the state unless it is already borrowed (re-entrant call from a modal
/// run loop, for instance).
fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|cell| cell.try_borrow_mut().ok().map(|mut s| f(&mut s)))
}

// ------------------------------------------------------------------ commands

pub fn command(cmd: Cmd) {
    let ctx = Box::into_raw(Box::new(cmd)) as *mut c_void;
    unsafe { dispatch_async_f(&_dispatch_main_q as *const c_void, ctx, on_command_main) };
}

unsafe extern "C" fn on_command_main(ctx: *mut c_void) {
    let cmd = *Box::from_raw(ctx as *mut Cmd);
    if with_state(|s| s.handle(cmd.clone())).is_none() {
        // Busy (inside a modal loop): try again shortly.
        let ctx = Box::into_raw(Box::new(cmd)) as *mut c_void;
        let when = dispatch_time(0, 50_000_000);
        dispatch_after_f(when, &_dispatch_main_q as *const c_void, ctx, on_command_main);
    }
}

impl State {
    fn visible(&self) -> bool {
        !self.panel.is_null() && unsafe { msg_send![self.panel, isVisible] }
    }

    fn saved(&mut self) -> &mut SavedState {
        self.saved.get_or_insert_with(SavedState::load)
    }

    fn file_state(&mut self) -> Option<&mut FileState> {
        let key = self.path.as_ref()?.to_string_lossy().into_owned();
        Some(self.saved().files.entry(key).or_default())
    }

    fn handle(&mut self, cmd: Cmd) {
        let cfg = current_config();
        let visible = self.visible();
        match cmd {
            Cmd::Refresh => {
                if visible {
                    self.sync_script(&cfg);
                    self.send_config(&cfg);
                    self.apply_size(&cfg);
                }
                self.sync_voice_settings(&cfg);
            }
            Cmd::Toggle if visible => self.hide(),
            Cmd::Toggle => self.show(&cfg),
            Cmd::ResetPosition => {
                let s = self.saved();
                s.x = None;
                s.top = None;
                self.dirty = true;
                if visible {
                    let (x, top) = self.initial_corner(cfg.panel_w as f64, cfg.panel_h as f64);
                    self.set_frame(CGRect::new(x, top - cfg.panel_h as f64, cfg.panel_w as f64, cfg.panel_h as f64));
                }
            }
            other => {
                if !visible {
                    self.show(&cfg);
                }
                match other {
                    Cmd::PlayPause if cfg.scroll_mode == ScrollMode::Voice => self.toggle_voice(&cfg),
                    Cmd::PlayPause => self.js("egz.cmd('play')"),
                    Cmd::NextBlock => self.js("egz.cmd('next')"),
                    Cmd::PrevBlock => self.js("egz.cmd('prev')"),
                    Cmd::CopyCommand => self.js("egz.cmd('copy')"),
                    Cmd::Faster | Cmd::Slower => {
                        let d = if other == Cmd::Faster { WPM_STEP } else { -WPM_STEP };
                        update_config(|c| c.wpm = (c.wpm + d).clamp(WPM_RANGE.0, WPM_RANGE.1));
                        let cfg = current_config();
                        self.send_config(&cfg);
                        self.js(&format!("egz.toast({})", js_str(&format!("{} ppm", cfg.wpm.round()))));
                    }
                    Cmd::ToggleCues => {
                        update_config(|c| c.show_cues = !c.show_cues);
                        let cfg = current_config();
                        self.send_config(&cfg);
                        let msg = if cfg.show_cues { "Indicaciones visibles" } else { "Indicaciones ocultas" };
                        self.js(&format!("egz.toast({})", js_str(msg)));
                    }
                    _ => {}
                }
            }
        }
    }

    fn show(&mut self, cfg: &TeleprompterConfig) {
        unsafe {
            if !self.ensure_panel() {
                return;
            }
        }
        let _ = voice::take_events(); // stale ones from the last time it was open
        self.sync_script(cfg);
        self.send_config(cfg);
        let (w, h) = (cfg.panel_w as f64, cfg.panel_h as f64);
        let (x, top) = self.initial_corner(w, h);
        self.set_frame(CGRect::new(x, top - h, w, h));
        unsafe {
            let _: () = msg_send![self.panel, orderFrontRegardless];
            self.start_timer();
        }
        publish_status(|s| s.visible = true);
    }

    /// Voice mode: play starts / stops listening.
    fn toggle_voice(&mut self, cfg: &TeleprompterConfig) {
        if voice::is_listening() {
            voice::stop();
        } else {
            self.js("egz.cmd('pause')");
            voice::set_pos(self.last_word);
            self.voice_key = (cfg.mic.clone(), cfg.voice_locale.clone());
            voice::start(&cfg.mic, &cfg.voice_locale);
        }
    }

    /// Settings changed while listening: leave voice mode, or switch microphone / language.
    fn sync_voice_settings(&mut self, cfg: &TeleprompterConfig) {
        if !voice::is_listening() {
            return;
        }
        if cfg.scroll_mode != ScrollMode::Voice {
            voice::stop();
            return;
        }
        let key = (cfg.mic.clone(), cfg.voice_locale.clone());
        if key != self.voice_key {
            self.voice_key = key;
            voice::restart_if_listening(&cfg.mic, &cfg.voice_locale);
        }
    }

    fn on_voice(&mut self, e: VoiceEvent) {
        match e {
            VoiceEvent::Word(w) => {
                self.last_word = w;
                self.js(&format!("egz.voice({w})"));
            }
            VoiceEvent::Listening { on, mic, on_device } => {
                self.js(&format!("egz.listening({on},{})", js_str(&mic)));
                let note = if !on {
                    "Micrófono apagado".to_string()
                } else if on_device {
                    format!("Escuchando: {mic}")
                } else {
                    format!("Escuchando: {mic} (este idioma usa reconocimiento en línea)")
                };
                self.js(&format!("egz.toast({})", js_str(&note)));
                set_voice_note(&note);
                publish_status(|s| s.listening = on);
            }
            VoiceEvent::Note(msg) => {
                self.js(&format!("egz.toast({})", js_str(&msg)));
                set_voice_note(&msg);
            }
        }
    }

    fn hide(&mut self) {
        voice::stop();
        self.js("egz.cmd('pause')");
        self.remember_frame();
        self.save_now();
        unsafe {
            let _: () = msg_send![self.panel, orderOut: null_mut::<Object>()];
            self.stop_timer();
        }
        self.hover = false;
        self.drag = None;
        publish_status(|s| {
            s.visible = false;
            s.playing = false;
        });
    }

    /// (Re)loads the script when the file or its contents changed. A new file resumes
    /// where you left it last time; a live edit keeps your current place.
    fn sync_script(&mut self, cfg: &TeleprompterConfig) {
        let path = resolve_path(cfg);
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let same_file = self.path.as_ref() == Some(&path);
        if same_file && mtime == self.mtime {
            return;
        }
        self.path = Some(path.clone());
        self.mtime = mtime;
        let mut parsed: Script = std::fs::read_to_string(&path).map(|t| script::parse(&t)).unwrap_or_default();
        let fs = self.file_state().cloned().unwrap_or_default();
        parsed.apply_checks(&fs.checks);
        voice::set_script(parsed.spoken_tokens(), parsed.hint_words(100));
        let restore = if same_file {
            "{\"keep\":true}".to_string()
        } else {
            format!("{{\"anchor\":{},\"frac\":{}}}", fs.anchor, fs.frac)
        };
        let json = serde_json::to_string(&parsed).unwrap_or_else(|_| "{\"blocks\":[]}".into());
        self.js(&format!("egz.load({json},{restore})"));
        if same_file {
            self.js("egz.toast('Guion actualizado')");
        }
    }

    fn send_config(&mut self, cfg: &TeleprompterConfig) {
        if let Ok(json) = serde_json::to_string(cfg) {
            self.js(&format!("egz.config({json})"));
        }
    }

    fn js(&mut self, code: &str) {
        if self.ready && !self.web.is_null() {
            unsafe {
                let _: () = msg_send![
                    self.web,
                    evaluateJavaScript: ns_string(code)
                    completionHandler: null_mut::<Object>()
                ];
            }
        } else {
            self.pending.push(code.to_string());
        }
    }

    // -------------------------------------------------------------- page messages

    /// Returns true when the page asked to pick a file (done after the state borrow ends,
    /// because the open panel runs a modal loop).
    fn on_message(&mut self, msg: &serde_json::Value) -> bool {
        let kind = msg["type"].as_str().unwrap_or_default();
        match kind {
            "ready" => {
                self.ready = true;
                for code in std::mem::take(&mut self.pending) {
                    self.js(&code);
                }
            }
            "copy" => copy_to_clipboard(msg["text"].as_str().unwrap_or_default()),
            "check" => {
                let key = msg["key"].as_str().unwrap_or_default().to_string();
                let on = msg["on"].as_bool().unwrap_or(false);
                if let Some(fs) = self.file_state() {
                    fs.checks.insert(key, on);
                }
                self.save_now();
            }
            "word" => {
                // Scrolled by hand while listening: follow from there.
                self.last_word = msg["w"].as_u64().unwrap_or(0) as usize;
                voice::set_pos(self.last_word);
            }
            "listen" => {
                let cfg = current_config();
                self.toggle_voice(&cfg);
            }
            "pos" => {
                if let Some(w) = msg["w"].as_u64() {
                    if !voice::is_listening() {
                        self.last_word = w as usize;
                    }
                }
                let anchor = msg["anchor"].as_u64().unwrap_or(0) as usize;
                let frac = msg["frac"].as_f64().unwrap_or(0.0);
                if let Some(fs) = self.file_state() {
                    fs.anchor = anchor;
                    fs.frac = frac;
                }
                self.dirty = true;
            }
            "status" => {
                let playing = msg["playing"].as_bool().unwrap_or(false);
                let block = msg["block"].as_u64().unwrap_or(0) as usize;
                let blocks = msg["blocks"].as_u64().unwrap_or(0) as usize;
                publish_status(|s| {
                    s.playing = playing;
                    s.block = block;
                    s.blocks = blocks;
                });
            }
            "set" => {
                apply_setting(msg["key"].as_str().unwrap_or_default(), &msg["value"]);
                let cfg = current_config();
                self.send_config(&cfg);
                self.apply_size(&cfg);
                self.sync_voice_settings(&cfg);
            }
            // Pressed a slider or a dropdown: that press must not move the panel.
            "nodrag" => {
                if self.drag.map_or(false, |d| !d.active) {
                    self.drag = None;
                }
            }
            "settings" => open_settings(),
            "hide" => self.hide(),
            "open" => return true,
            "jserror" => eprintln!("[ELGalloZoom] teleprompter JS error: {}", msg["msg"].as_str().unwrap_or_default()),
            _ => {}
        }
        false
    }

    // -------------------------------------------------------------- timer: hover, drag, live reload

    fn tick(&mut self) {
        if !self.visible() {
            return;
        }
        self.ticks = self.ticks.wrapping_add(1);
        unsafe {
            let mouse: CGPoint = msg_send![objc::class!(NSEvent), mouseLocation];
            let frame: CGRect = msg_send![self.panel, frame];

            if let Some(mut d) = self.drag {
                let buttons: usize = msg_send![objc::class!(NSEvent), pressedMouseButtons];
                let (dx, dy) = (mouse.x - d.mouse.x, mouse.y - d.mouse.y);
                if !d.active && buttons & 1 != 0 && dx.hypot(dy) >= DRAG_THRESHOLD {
                    d.active = true;
                    self.drag = Some(d);
                }
                if buttons & 1 == 0 {
                    // Released: a press that never moved was just a click.
                    self.drag = None;
                    if d.active {
                        self.remember_frame();
                        self.save_now();
                    }
                    if d.active && d.resize {
                        let f: CGRect = msg_send![self.panel, frame];
                        update_config(|c| {
                            c.panel_w = f.size.width.round() as f32;
                            c.panel_h = f.size.height.round() as f32;
                        });
                    }
                } else if !d.active {
                    // Not moved enough yet.
                } else if d.resize {
                    let w = (d.frame.size.width + dx).max(MIN_W);
                    let h = (d.frame.size.height - dy).max(MIN_H);
                    self.set_frame(CGRect::new(d.frame.origin.x, d.frame.top() - h, w, h));
                } else {
                    let f = d.frame;
                    self.set_frame(CGRect::new(f.origin.x + dx, f.origin.y + dy, f.size.width, f.size.height));
                }
            }

            let inside = frame.contains(mouse) || self.drag.map_or(false, |d| d.active);
            if inside != self.hover {
                self.hover = inside;
                self.js(if inside { "egz.hover(true)" } else { "egz.hover(false)" });
            }
            // The page never gets mouse-move events (the panel is never key): send the
            // pointer so it can show hover states and tooltips.
            if inside && self.drag.map_or(true, |d| !d.active) {
                let p = ((mouse.x - frame.origin.x) as i32, (frame.top() - mouse.y) as i32);
                if p != self.last_mouse {
                    self.last_mouse = p;
                    self.js(&format!("egz.mouse({},{})", p.0, p.1));
                }
            } else {
                self.last_mouse = (i32::MIN, i32::MIN);
            }
        }

        for e in voice::take_events() {
            self.on_voice(e);
        }
        if voice::is_listening() {
            let cfg = current_config();
            voice::tick(&cfg.mic, &cfg.voice_locale);
            if self.ticks % 6 == 0 {
                self.js(&format!("egz.level({:.2})", voice::level()));
            }
        }

        // Live reload: the script changed on disk (your editor or your AI saved it).
        if self.ticks % 30 == 0 {
            let cfg = current_config();
            self.sync_script(&cfg);
        }
        if self.dirty && self.last_save.elapsed().as_secs() >= 3 {
            self.save_now();
        }
    }

    /// Called from the web view's native mouseDown, before the page sees the click.
    fn begin_press(&mut self) {
        if self.panel.is_null() {
            return;
        }
        unsafe {
            let mouse: CGPoint = msg_send![objc::class!(NSEvent), mouseLocation];
            let frame: CGRect = msg_send![self.panel, frame];
            let right = frame.origin.x + frame.size.width;
            let resize = mouse.x >= right - RESIZE_CORNER && mouse.y <= frame.origin.y + RESIZE_CORNER;
            self.drag = Some(Drag { resize, mouse, frame, active: false });
        }
    }

    fn save_now(&mut self) {
        self.saved().save();
        self.dirty = false;
        self.last_save = Instant::now();
    }

    // -------------------------------------------------------------- geometry

    fn set_frame(&mut self, f: CGRect) {
        unsafe {
            let _: () = msg_send![self.panel, setFrame: f display: YES];
        }
    }

    fn remember_frame(&mut self) {
        if self.panel.is_null() {
            return;
        }
        let f: CGRect = unsafe { msg_send![self.panel, frame] };
        let s = self.saved();
        s.x = Some(f.origin.x);
        s.top = Some(f.top());
        self.dirty = true;
    }

    /// Applies the configured size, keeping the top-left corner in place.
    fn apply_size(&mut self, cfg: &TeleprompterConfig) {
        if !self.visible() || self.drag.is_some() {
            return;
        }
        let f: CGRect = unsafe { msg_send![self.panel, frame] };
        let (w, h) = ((cfg.panel_w as f64).max(MIN_W), (cfg.panel_h as f64).max(MIN_H));
        if (f.size.width - w).abs() > 1.0 || (f.size.height - h).abs() > 1.0 {
            self.set_frame(CGRect::new(f.origin.x, f.top() - h, w, h));
        }
    }

    /// Saved position if it's still on a connected screen, otherwise top centre of the
    /// main screen (right under the camera).
    fn initial_corner(&mut self, w: f64, h: f64) -> (f64, f64) {
        if self.visible() {
            let f: CGRect = unsafe { msg_send![self.panel, frame] };
            return (f.origin.x, f.top());
        }
        let screens = unsafe { screen_frames() };
        let s = self.saved();
        if let (Some(x), Some(top)) = (s.x, s.top) {
            if screens.iter().any(|(f, _)| f.contains(CGPoint { x: x + 10.0, y: top - 10.0 })) {
                return (x, top);
            }
        }
        match screens.first() {
            Some((_, vf)) => (vf.origin.x + (vf.size.width - w) / 2.0, vf.top() - 8.0),
            None => (100.0, 100.0 + h),
        }
    }

    // -------------------------------------------------------------- setup

    unsafe fn start_timer(&mut self) {
        if !self.timer.is_null() {
            return;
        }
        let handler: *mut Object = msg_send![handler_class(), new];
        let timer: *mut Object = msg_send![
            objc::class!(NSTimer),
            timerWithTimeInterval: TICK_SECS
            target: handler
            selector: sel!(tick:)
            userInfo: null_mut::<Object>()
            repeats: YES
        ];
        let run_loop: *mut Object = msg_send![objc::class!(NSRunLoop), mainRunLoop];
        let _: () = msg_send![run_loop, addTimer: timer forMode: NSRunLoopCommonModes];
        let _: () = msg_send![handler, release]; // the timer retains its target
        self.timer = timer;
    }

    unsafe fn stop_timer(&mut self) {
        if !self.timer.is_null() {
            let _: () = msg_send![self.timer, invalidate];
            self.timer = null_mut();
        }
    }

    unsafe fn ensure_panel(&mut self) -> bool {
        if !self.panel.is_null() {
            return true;
        }
        let (Some(panel_cls), Some(web_cls)) = (Class::get("NSPanel"), webview_class()) else {
            return false;
        };
        let alloc: *mut Object = msg_send![panel_cls, alloc];
        let p: *mut Object = msg_send![
            alloc,
            initWithContentRect: CGRect::new(100.0, 100.0, 680.0, 380.0)
            styleMask: NONACTIVATING_PANEL
            backing: 2usize
            defer: NO
        ];
        if p.is_null() {
            return false;
        }
        let clear: *mut Object = msg_send![objc::class!(NSColor), clearColor];
        let _: () = msg_send![p, setOpaque: NO];
        let _: () = msg_send![p, setBackgroundColor: clear];
        let _: () = msg_send![p, setHasShadow: NO];
        let _: () = msg_send![p, setReleasedWhenClosed: NO];
        let _: () = msg_send![p, setHidesOnDeactivate: NO];
        let _: () = msg_send![p, setFloatingPanel: YES];
        let _: () = msg_send![p, setBecomesKeyOnlyIfNeeded: YES];
        let _: () = msg_send![p, setLevel: PANEL_LEVEL];
        // CanJoinAllSpaces | IgnoresCycle | FullScreenAuxiliary
        let behavior: usize = (1 << 0) | (1 << 6) | (1 << 8);
        let _: () = msg_send![p, setCollectionBehavior: behavior];
        // The whole point: OBS / screen recorders don't capture this window.
        let _: () = msg_send![p, setSharingType: NS_WINDOW_SHARING_NONE];

        let config: *mut Object = msg_send![objc::class!(WKWebViewConfiguration), new];
        let ucc: *mut Object = msg_send![config, userContentController];
        let handler: *mut Object = msg_send![handler_class(), new];
        let _: () = msg_send![ucc, addScriptMessageHandler: handler name: ns_string("egz")];
        let _: () = msg_send![handler, release];

        let content: *mut Object = msg_send![p, contentView];
        let bounds: CGRect = msg_send![content, bounds];
        let alloc: *mut Object = msg_send![web_cls, alloc];
        let web: *mut Object = msg_send![alloc, initWithFrame: bounds configuration: config];
        let _: () = msg_send![config, release];
        if web.is_null() {
            return false;
        }
        let no: *mut Object = msg_send![objc::class!(NSNumber), numberWithBool: NO];
        let _: () = msg_send![web, setValue: no forKey: ns_string("drawsBackground")];
        let _: () = msg_send![web, setAllowsMagnification: NO];
        let _: () = msg_send![web, setAllowsBackForwardNavigationGestures: NO];
        let _: () = msg_send![web, setAutoresizingMask: 18usize]; // width | height sizable
        let types = ns_array(&[ns_string("public.file-url")]);
        let _: () = msg_send![web, registerForDraggedTypes: types];
        let _: () = msg_send![p, setContentView: web];
        let _: () = msg_send![web, loadHTMLString: ns_string(&panel_html()) baseURL: null_mut::<Object>()];

        self.panel = p;
        self.web = web;
        self.ready = false;
        true
    }
}

fn apply_setting(key: &str, v: &serde_json::Value) {
    match key {
        "wpm" => {
            if let Some(x) = v.as_f64() {
                update_config(|c| c.wpm = (x as f32).clamp(WPM_RANGE.0, WPM_RANGE.1));
            }
        }
        "font_px" => {
            if let Some(x) = v.as_f64() {
                update_config(|c| c.font_px = (x as f32).clamp(18.0, 110.0));
            }
        }
        "opacity" => {
            if let Some(x) = v.as_f64() {
                update_config(|c| c.opacity = (x as f32).clamp(0.3, 1.0));
            }
        }
        "scroll_mode" => {
            let m = if v.as_str() == Some("voice") { ScrollMode::Voice } else { ScrollMode::Speed };
            update_config(|c| c.scroll_mode = m);
        }
        "show_cues" => {
            if let Some(b) = v.as_bool() {
                update_config(|c| c.show_cues = b);
            }
        }
        "filter" => {
            let f = match v.as_str() {
                Some("cam") => TpFilter::Cam,
                Some("screen") => TpFilter::Screen,
                Some("shorts") => TpFilter::Shorts,
                _ => TpFilter::All,
            };
            update_config(|c| c.filter = f);
        }
        _ => {}
    }
}

fn panel_html() -> String {
    PANEL_HTML
        .replace("{{FONT_REGULAR}}", &base64(FONT_REGULAR))
        .replace("{{FONT_BOLD}}", &base64(FONT_BOLD))
}

/// A JS string literal.
fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "''".into())
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

// ------------------------------------------------------------------ Objective-C classes

/// NSObject subclass: receives page messages and the timer ticks.
fn handler_class() -> &'static Class {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        let mut decl = ClassDecl::new("EGZTeleHandler", objc::class!(NSObject)).expect("EGZTeleHandler");
        decl.add_method(
            sel!(userContentController:didReceiveScriptMessage:),
            on_script_message as extern "C" fn(&Object, Sel, *mut Object, *mut Object),
        );
        decl.add_method(sel!(tick:), on_tick as extern "C" fn(&Object, Sel, *mut Object));
        if let Some(proto) = Protocol::get("WKScriptMessageHandler") {
            decl.add_protocol(proto);
        }
        decl.register();
    });
    Class::get("EGZTeleHandler").expect("EGZTeleHandler registered")
}

/// WKWebView subclass: reacts to the first click (the panel is never key) and accepts
/// a dropped .md file instead of navigating to it.
fn webview_class() -> Option<&'static Class> {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        let Some(base) = Class::get("WKWebView") else { return };
        let Some(mut decl) = ClassDecl::new("EGZTeleWebView", base) else { return };
        decl.add_method(sel!(acceptsFirstMouse:), yes_with_arg as extern "C" fn(&Object, Sel, *mut Object) -> BOOL);
        decl.add_method(sel!(mouseDown:), on_mouse_down as extern "C" fn(&Object, Sel, *mut Object));
        decl.add_method(sel!(draggingEntered:), drag_copy as extern "C" fn(&Object, Sel, *mut Object) -> usize);
        decl.add_method(sel!(draggingUpdated:), drag_copy as extern "C" fn(&Object, Sel, *mut Object) -> usize);
        decl.add_method(
            sel!(prepareForDragOperation:),
            yes_with_arg as extern "C" fn(&Object, Sel, *mut Object) -> BOOL,
        );
        decl.add_method(
            sel!(performDragOperation:),
            on_drop as extern "C" fn(&Object, Sel, *mut Object) -> BOOL,
        );
        decl.register();
    });
    Class::get("EGZTeleWebView")
}

extern "C" fn yes_with_arg(_: &Object, _: Sel, _: *mut Object) -> BOOL {
    YES
}

/// Native press tracking: dragging works anywhere on the panel without relying on the
/// page receiving mouse events (the panel is never the key window).
extern "C" fn on_mouse_down(this: &Object, _: Sel, event: *mut Object) {
    with_state(|s| s.begin_press());
    unsafe {
        if let Some(base) = Class::get("WKWebView") {
            let _: () = msg_send![super(this, base), mouseDown: event];
        }
    }
}

extern "C" fn drag_copy(_: &Object, _: Sel, _: *mut Object) -> usize {
    1 // NSDragOperationCopy
}

extern "C" fn on_drop(_: &Object, _: Sel, info: *mut Object) -> BOOL {
    let path = unsafe {
        let pb: *mut Object = msg_send![info, draggingPasteboard];
        let classes = ns_array(&[objc::class!(NSURL) as *const Class as *mut Object]);
        let urls: *mut Object = msg_send![pb, readObjectsForClasses: classes options: null_mut::<Object>()];
        if urls.is_null() {
            return NO;
        }
        let url: *mut Object = msg_send![urls, firstObject];
        if url.is_null() {
            return NO;
        }
        let p: *mut Object = msg_send![url, path];
        rust_string(p)
    };
    let path = PathBuf::from(path);
    if is_script_file(&path) {
        open_file(&path);
    } else {
        with_state(|s| s.js("egz.toast('Solo archivos .md, .markdown o .txt')"));
    }
    YES
}

extern "C" fn on_script_message(_: &Object, _: Sel, _ucc: *mut Object, message: *mut Object) {
    let body = unsafe {
        let b: *mut Object = msg_send![message, body];
        rust_string(b)
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) else { return };
    if with_state(|s| s.on_message(&v)) == Some(true) {
        pick_and_open();
    }
}

extern "C" fn on_tick(_: &Object, _: Sel, _timer: *mut Object) {
    with_state(|s| s.tick());
}

// ------------------------------------------------------------------ helpers for the settings UI

/// Shows the open panel on the next main-loop turn (after the caller releases any locks:
/// the keyboard hook must never wait on a modal dialog) and loads the chosen script.
pub fn pick_and_open() {
    unsafe extern "C" fn work(_: *mut c_void) {
        if let Some(path) = pick_script_file() {
            open_file(&path);
        }
    }
    unsafe { dispatch_async_f(&_dispatch_main_q as *const c_void, null_mut(), work) };
}

/// Asks for a script with the system open panel (main thread only).
pub fn pick_script_file() -> Option<PathBuf> {
    unsafe {
        let app: *mut Object = msg_send![objc::class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, activateIgnoringOtherApps: YES];
        let panel: *mut Object = msg_send![objc::class!(NSOpenPanel), openPanel];
        let _: () = msg_send![panel, setCanChooseFiles: YES];
        let _: () = msg_send![panel, setCanChooseDirectories: NO];
        let _: () = msg_send![panel, setAllowsMultipleSelection: NO];
        let types = ns_array(&[ns_string("md"), ns_string("markdown"), ns_string("txt")]);
        let _: () = msg_send![panel, setAllowedFileTypes: types];
        let _: () = msg_send![panel, setMessage: ns_string("Elige el guion para el teleprompter")];
        let response: isize = msg_send![panel, runModal];
        if response != 1 {
            return None;
        }
        let url: *mut Object = msg_send![panel, URL];
        if url.is_null() {
            return None;
        }
        let p: *mut Object = msg_send![url, path];
        Some(PathBuf::from(rust_string(p)))
    }
}

/// Font families installed on this Mac, sorted.
pub fn system_font_families() -> Vec<String> {
    unsafe {
        let fm: *mut Object = msg_send![objc::class!(NSFontManager), sharedFontManager];
        let arr: *mut Object = msg_send![fm, availableFontFamilies];
        if arr.is_null() {
            return Vec::new();
        }
        let n: usize = msg_send![arr, count];
        let mut out: Vec<String> = (0..n)
            .map(|i| {
                let s: *mut Object = msg_send![arr, objectAtIndex: i];
                rust_string(s)
            })
            .filter(|s| !s.starts_with('.'))
            .collect();
        out.sort_by_key(|s| s.to_lowercase());
        out
    }
}

fn copy_to_clipboard(text: &str) {
    unsafe {
        let pb: *mut Object = msg_send![objc::class!(NSPasteboard), generalPasteboard];
        let _: isize = msg_send![pb, clearContents];
        let _: BOOL = msg_send![pb, setString: ns_string(text) forType: NSPasteboardTypeString];
    }
}

unsafe fn ns_string(s: &str) -> *mut Object {
    let obj: *mut Object = msg_send![objc::class!(NSString), alloc];
    let obj: *mut Object = msg_send![
        obj,
        initWithBytes: s.as_ptr() as *const c_void
        length: s.len()
        encoding: 4usize // NSUTF8StringEncoding
    ];
    msg_send![obj, autorelease]
}

unsafe fn ns_array(items: &[*mut Object]) -> *mut Object {
    msg_send![objc::class!(NSArray), arrayWithObjects: items.as_ptr() count: items.len()]
}

unsafe fn rust_string(ns: *mut Object) -> String {
    if ns.is_null() {
        return String::new();
    }
    let p: *const c_char = msg_send![ns, UTF8String];
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

/// (frame, visibleFrame) of every screen; the first one is the main screen.
unsafe fn screen_frames() -> Vec<(CGRect, CGRect)> {
    let arr: *mut Object = msg_send![objc::class!(NSScreen), screens];
    if arr.is_null() {
        return Vec::new();
    }
    let count: usize = msg_send![arr, count];
    (0..count)
        .map(|i| {
            let s: *mut Object = msg_send![arr, objectAtIndex: i];
            let f: CGRect = msg_send![s, frame];
            let vf: CGRect = msg_send![s, visibleFrame];
            (f, vf)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64(b"foobar"), "Zm9vYmFy");
    }
}
