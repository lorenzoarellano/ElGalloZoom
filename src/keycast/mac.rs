//! macOS keycast renderer: a borderless click-through NSWindow with Core Animation layers.
//!
//! The event tap (hook.rs) calls `submit` from its own thread and the settings UI
//! calls `preview`; both hop to the main queue, where all window, layer and
//! keyboard-layout work happens. Looks come from `super::theme`, size/position/motion
//! from `KeycastStyle`. Motion follows the Capibara rules: power3.out entrances,
//! sine.inOut loops, no bounces.

use super::theme;
use crate::mackit::*;
use super::{current_style, KeycastMode, ScreenInfo};
use crate::config::{KeycastEntrance, KeycastScreenMode, KeycastStyle};
use objc::runtime::{Class, Object, NO, YES};
use objc::{msg_send, sel, sel_impl};
use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};


#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *mut c_void;
    fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *const c_void;
    fn LMGetKbdType() -> u8;
    #[allow(clippy::too_many_arguments)]
    fn UCKeyTranslate(
        layout: *const c_void,
        virtual_key_code: u16,
        key_action: u16,
        modifier_key_state: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        max_len: usize,
        actual_len: *mut usize,
        unicode: *mut u16,
    ) -> i32;
}


// CGEventFlags
const FLAG_CAPS: u64 = 0x0001_0000;
const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_CONTROL: u64 = 0x0004_0000;
const FLAG_OPTION: u64 = 0x0008_0000;
const FLAG_COMMAND: u64 = 0x0010_0000;

// UCKeyTranslate modifier bits ((EventRecord.modifiers >> 8) & 0xFF)
const UC_SHIFT: u32 = 0x02;
const UC_CAPS: u32 = 0x04;
const UC_OPTION: u32 = 0x08;

const KEY_SPACE: u16 = 49;
const KEY_DELETE: u16 = 51;
const KEY_ESC: u16 = 53;

// Above the magnifier window (25) so the keycast is never magnified or captured by it.
const WINDOW_LEVEL: isize = 27;

// Timing
const COMBO_WINDOW: Duration = Duration::from_millis(1200);
const FADE_IN_MS: f64 = 420.0;
const FADE_OUT_MS: f64 = 450.0;
const FRAME_NS: i64 = 16_000_000;
const STAGGER_MS: f64 = 60.0;
const CHIP_IN_MS: f64 = 280.0;
const PULSE_MS: f64 = 520.0;
const BREATH_PERIOD_S: f64 = 2.4;
const ROTATE_PERIOD_S: f64 = 6.0;
const PREVIEW_HOLD_S: f64 = 2.5;

// Layout at scale 1.0 (points); everything is multiplied by the placement scale.
const PILL_H: f64 = 60.0;
const PILL_PAD_X: f64 = 9.0;
const CHIP_H: f64 = 42.0;
const CHIP_MIN_W: f64 = 42.0;
const CHIP_PAD_X: f64 = 12.0;
const CHIP_RADIUS: f64 = 12.0;
const GAP: f64 = 6.0;
const KEY_FONT: f64 = 22.0;
const TYPED_FONT: f64 = 20.0;
const COUNT_FONT: f64 = 15.0;
const SHADOW_PAD: f64 = 48.0;
const RISE_PX: f64 = 12.0;
const SLIDE_PX: f64 = 44.0;
const CHIP_RISE_PX: f64 = 8.0;
const KEY_DEPTH: f64 = 3.0;
const TYPED_MAX_CHARS: usize = 28;

const MODIFIERS: [&str; 4] = ["⌃", "⌥", "⇧", "⌘"];

struct KeyEvent {
    keycode: u16,
    flags: u64,
    mode: KeycastMode,
}

enum Input {
    Combo(Vec<String>),
    Char(String),
    Backspace,
}

#[derive(PartialEq, Clone)]
enum Content {
    Combo(Vec<String>),
    Typed(String),
}

struct Anim {
    start: Instant,
    from: f64,
    to: f64,
    dur_ms: f64,
    ease_out: bool,
}

/// Layers that are animated per frame (owned by the window's layer tree).
struct Layers {
    content: *mut Object,
    /// (layer, base shadow opacity, breathes)
    glows: Vec<(*mut Object, f32, bool)>,
    border: *mut Object,
    chips: Vec<*mut Object>,
    count: *mut Object,
}

impl Layers {
    fn empty() -> Self {
        Layers {
            content: null_mut(),
            glows: Vec::new(),
            border: null_mut(),
            chips: Vec::new(),
            count: null_mut(),
        }
    }
}

struct State {
    win: *mut Object,
    content: Option<Content>,
    count: u32,
    last_at: Option<Instant>,
    gen: usize,
    /// Eased visibility 0..1 (drives alpha and the entrance transform).
    vis: f64,
    anim: Option<Anim>,
    ticking: bool,
    /// When the current set of chips appeared (drives the stagger).
    content_at: Instant,
    pulse_at: Option<Instant>,
    /// Phase origin for the breathing glow and rotating border.
    born: Instant,
    base_origin: CGPoint,
    slide_dir: (f64, f64),
    scale: f64,
    /// Screen forced by a preview from the settings UI.
    target: Option<String>,
    style: KeycastStyle,
    layers: Layers,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        win: null_mut(),
        content: None,
        count: 0,
        last_at: None,
        gen: 0,
        vis: 0.0,
        anim: None,
        ticking: false,
        content_at: Instant::now(),
        pulse_at: None,
        born: Instant::now(),
        base_origin: CGPoint::default(),
        slide_dir: (0.0, -1.0),
        scale: 1.0,
        target: None,
        style: KeycastStyle::default(),
        layers: Layers::empty(),
    });
}

/// Called from the event-tap thread on every key-down.
pub fn submit(keycode: u16, flags: u64, mode: KeycastMode) {
    let ev = Box::new(KeyEvent { keycode, flags, mode });
    unsafe {
        dispatch_async_f(
            &_dispatch_main_q as *const c_void,
            Box::into_raw(ev) as *mut c_void,
            on_key_main,
        );
    }
}

/// Shows a sample shortcut (⌘ ⇧ P) with the current style, on `screen_key`
/// (or wherever the style would normally put it). `replay` restarts the entrance
/// animation; without it the preview just updates in place (live slider edits).
/// Safe to call from any thread.
pub fn preview(screen_key: Option<String>, replay: bool) {
    let ctx = Box::new((screen_key, replay));
    unsafe {
        dispatch_async_f(
            &_dispatch_main_q as *const c_void,
            Box::into_raw(ctx) as *mut c_void,
            on_preview_main,
        );
    }
}

/// Screens currently connected. Must be called on the main thread (egui's update is).
pub fn connected_screens() -> Vec<ScreenInfo> {
    unsafe {
        screens()
            .into_iter()
            .map(|s| ScreenInfo {
                key: s.key,
                width: s.frame.size.width,
                height: s.frame.size.height,
                is_main: s.is_main,
            })
            .collect()
    }
}

unsafe extern "C" fn on_key_main(ctx: *mut c_void) {
    let ev = Box::from_raw(ctx as *mut KeyEvent);
    if let Some(input) = classify(&ev) {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.target = None;
            s.show(input, false);
        });
    }
}

unsafe extern "C" fn on_preview_main(ctx: *mut c_void) {
    let (key, replay) = *Box::from_raw(ctx as *mut (Option<String>, bool));
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if replay {
            s.content = None;
            s.anim = None;
            s.vis = 0.0;
        }
        s.target = key;
        s.show(Input::Combo(vec!["⌘".into(), "⇧".into(), "P".into()]), true);
    });
}

unsafe extern "C" fn tick_cb(_ctx: *mut c_void) {
    STATE.with(|s| s.borrow_mut().tick());
}

unsafe extern "C" fn hide_cb(ctx: *mut c_void) {
    let gen = ctx as usize;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.gen == gen {
            s.animate_to(0.0, FADE_OUT_MS, false);
        }
    });
}

fn classify(ev: &KeyEvent) -> Option<Input> {
    let f = ev.flags;
    let cmd_ctrl = f & (FLAG_CONTROL | FLAG_COMMAND) != 0;
    let opt = f & FLAG_OPTION != 0;
    let special = special_key_name(ev.keycode);
    let always = ev.keycode == KEY_ESC || special.map_or(false, is_fkey);

    match ev.mode {
        KeycastMode::Shortcuts => {
            if !(cmd_ctrl || always) {
                return None;
            }
        }
        KeycastMode::AllKeys => {
            if !cmd_ctrl {
                if ev.keycode == KEY_SPACE && !opt {
                    return Some(Input::Char(" ".into()));
                }
                if ev.keycode == KEY_DELETE && !opt {
                    return Some(Input::Backspace);
                }
                if special.is_none() {
                    // Plain typing; Option alone produces symbols (e.g. @ on Spanish layouts).
                    let mut m = 0;
                    if f & FLAG_SHIFT != 0 {
                        m |= UC_SHIFT;
                    }
                    if f & FLAG_CAPS != 0 {
                        m |= UC_CAPS;
                    }
                    if opt {
                        m |= UC_OPTION;
                    }
                    return translate_key(ev.keycode, m).map(Input::Char);
                }
            }
        }
    }

    let mut tokens: Vec<String> = Vec::new();
    if f & FLAG_CONTROL != 0 {
        tokens.push("⌃".into());
    }
    if opt {
        tokens.push("⌥".into());
    }
    if f & FLAG_SHIFT != 0 {
        tokens.push("⇧".into());
    }
    if f & FLAG_COMMAND != 0 {
        tokens.push("⌘".into());
    }
    let key = match special {
        Some(name) => name.to_string(),
        None => translate_key(ev.keycode, 0)?.to_uppercase(),
    };
    tokens.push(key);
    Some(Input::Combo(tokens))
}

fn is_fkey(name: &str) -> bool {
    name.len() > 1 && name.starts_with('F') && name[1..].chars().all(|c| c.is_ascii_digit())
}

fn special_key_name(keycode: u16) -> Option<&'static str> {
    Some(match keycode {
        36 => "↩",
        76 => "⌤",
        48 => "⇥",
        49 => "space",
        51 => "⌫",
        117 => "⌦",
        53 => "esc",
        123 => "←",
        124 => "→",
        125 => "↓",
        126 => "↑",
        115 => "↖",
        119 => "↘",
        116 => "⇞",
        121 => "⇟",
        122 => "F1",
        120 => "F2",
        99 => "F3",
        118 => "F4",
        96 => "F5",
        97 => "F6",
        98 => "F7",
        100 => "F8",
        101 => "F9",
        109 => "F10",
        103 => "F11",
        111 => "F12",
        105 => "F13",
        107 => "F14",
        113 => "F15",
        106 => "F16",
        64 => "F17",
        79 => "F18",
        _ => return None,
    })
}

/// Character produced by `keycode` on the user's current keyboard layout.
fn translate_key(keycode: u16, modifiers: u32) -> Option<String> {
    unsafe {
        let mut src = TISCopyCurrentKeyboardLayoutInputSource();
        let mut data = if src.is_null() {
            null()
        } else {
            TISGetInputSourceProperty(src, kTISPropertyUnicodeKeyLayoutData)
        };
        if data.is_null() {
            // Input methods (e.g. CJK) have no layout data; use the ASCII-capable one.
            if !src.is_null() {
                CFRelease(src);
            }
            src = TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
            if src.is_null() {
                return None;
            }
            data = TISGetInputSourceProperty(src, kTISPropertyUnicodeKeyLayoutData);
        }

        let mut out = None;
        if !data.is_null() {
            let layout = CFDataGetBytePtr(data);
            let mut dead: u32 = 0;
            let mut len: usize = 0;
            let mut buf = [0u16; 8];
            let err = UCKeyTranslate(
                layout as *const c_void,
                keycode,
                0, // kUCKeyActionDown
                modifiers,
                LMGetKbdType() as u32,
                1, // kUCKeyTranslateNoDeadKeysMask
                &mut dead,
                buf.len(),
                &mut len,
                buf.as_mut_ptr(),
            );
            if err == 0 && len > 0 {
                out = String::from_utf16(&buf[..len]).ok();
            }
        }
        CFRelease(src);
        out.filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
    }
}

// ---------------------------------------------------------------- easing
fn power3_out(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

fn sine_in_out(t: f64) -> f64 {
    -((std::f64::consts::PI * t).cos() - 1.0) / 2.0
}

fn ms_since(t: Instant, now: Instant) -> f64 {
    now.saturating_duration_since(t).as_secs_f64() * 1000.0
}

impl State {
    fn show(&mut self, input: Input, preview: bool) {
        self.style = current_style();
        let now = Instant::now();
        let recent = self.vis > 0.01
            && self.last_at.map_or(false, |t| now.duration_since(t) < COMBO_WINDOW);
        let before = self.content.clone();
        let before_count = self.count;

        match input {
            Input::Combo(tokens) => self.push_combo(tokens, recent),
            Input::Char(c) => {
                let mut buf = match (&self.content, recent) {
                    (Some(Content::Typed(b)), true) => b.clone(),
                    _ => String::new(),
                };
                buf.push_str(&c);
                let n = buf.chars().count();
                if n > TYPED_MAX_CHARS {
                    buf = buf.chars().skip(n - TYPED_MAX_CHARS).collect();
                }
                self.content = Some(Content::Typed(buf));
                self.count = 1;
            }
            Input::Backspace => match (&mut self.content, recent) {
                (Some(Content::Typed(b)), true) if !b.is_empty() => {
                    b.pop();
                }
                _ => self.push_combo(vec!["⌫".into()], recent),
            },
        }

        // New chips stagger in; a repeated combo pulses its counter instead.
        // Previews never count up, so dragging a slider doesn't replay anything.
        let new_chips = if preview {
            self.count = 1;
            before != self.content
        } else {
            match (&before, &self.content) {
                (Some(Content::Typed(_)), Some(Content::Typed(_))) => !recent,
                (b, a) => b != a || self.count == 1,
            }
        };
        if new_chips {
            self.content_at = now;
        }
        if self.count > 1 && self.count > before_count {
            self.pulse_at = Some(now);
        }

        self.last_at = Some(now);
        unsafe { self.render() };

        let hold = if preview { PREVIEW_HOLD_S } else { self.style.hold_secs.clamp(0.5, 6.0) as f64 };
        self.gen = self.gen.wrapping_add(1);
        unsafe {
            dispatch_after_f(
                dispatch_time(0, (hold * 1e9) as i64),
                &_dispatch_main_q as *const c_void,
                self.gen as *mut c_void,
                hide_cb,
            );
        }
        if self.vis < 1.0 || self.anim.is_some() {
            self.animate_to(1.0, FADE_IN_MS, true);
        } else {
            self.kick();
        }
    }

    fn push_combo(&mut self, tokens: Vec<String>, recent: bool) {
        if recent && matches!(&self.content, Some(Content::Combo(t)) if *t == tokens) {
            self.count += 1;
        } else {
            self.content = Some(Content::Combo(tokens));
            self.count = 1;
        }
    }

    fn animate_to(&mut self, to: f64, dur_ms: f64, ease_out: bool) {
        self.anim = Some(Anim { start: Instant::now(), from: self.vis, to, dur_ms, ease_out });
        self.kick();
    }

    /// Starts the frame loop if it is not already running.
    fn kick(&mut self) {
        if !self.ticking {
            self.ticking = true;
            self.tick();
        }
    }

    /// Something besides the show/hide fade still needs frames?
    fn has_live_motion(&self, now: Instant) -> bool {
        let st = &self.style;
        if st.reduce_motion {
            return false;
        }
        let th = theme::spec(st.theme);
        let breathing = st.glow_breathing && self.layers.glows.iter().any(|g| g.2);
        let stagger = st.stagger
            && ms_since(self.content_at, now)
                < STAGGER_MS * self.layers.chips.len() as f64 + CHIP_IN_MS;
        let pulse = st.counter_pulse && self.pulse_at.map_or(false, |p| ms_since(p, now) < PULSE_MS);
        breathing || th.border_rotates || stagger || pulse
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if let Some(anim) = &self.anim {
            let t = (ms_since(anim.start, now) / anim.dur_ms).clamp(0.0, 1.0);
            let e = if anim.ease_out { power3_out(t) } else { sine_in_out(t) };
            self.vis = anim.from + (anim.to - anim.from) * e;
            if t >= 1.0 {
                self.anim = None;
            }
        }
        unsafe { self.apply_visual(now) };

        if self.anim.is_none() && self.vis <= 0.001 {
            if !self.win.is_null() {
                unsafe {
                    let _: () = msg_send![self.win, orderOut: null_mut::<Object>()];
                }
            }
            self.content = None;
            self.target = None;
            self.ticking = false;
            return;
        }

        if self.anim.is_some() || self.has_live_motion(now) {
            unsafe {
                dispatch_after_f(
                    dispatch_time(0, FRAME_NS),
                    &_dispatch_main_q as *const c_void,
                    null_mut(),
                    tick_cb,
                );
            }
        } else {
            self.ticking = false;
        }
    }

    /// Per-frame properties: window alpha/position, entrance scale, chip stagger,
    /// counter pulse, breathing glow and rotating border.
    unsafe fn apply_visual(&self, now: Instant) {
        if self.win.is_null() {
            return;
        }
        let st = &self.style;
        let reduce = st.reduce_motion;
        let s = self.scale;
        let e = self.vis;
        let inv = 1.0 - e;

        let _: () = msg_send![self.win, setAlphaValue: e];

        let entrance = if reduce { KeycastEntrance::Fade } else { st.entrance };
        let (dx, dy, sc) = match entrance {
            KeycastEntrance::FadeRise => (0.0, -inv * RISE_PX * s, 1.0),
            KeycastEntrance::Slide => (
                self.slide_dir.0 * inv * SLIDE_PX * s,
                self.slide_dir.1 * inv * SLIDE_PX * s,
                1.0,
            ),
            KeycastEntrance::Scale => (0.0, 0.0, 0.9 + 0.1 * e),
            KeycastEntrance::Fade => (0.0, 0.0, 1.0),
        };
        let origin = CGPoint { x: self.base_origin.x + dx, y: self.base_origin.y + dy };
        let _: () = msg_send![self.win, setFrameOrigin: origin];

        let tx = tx_begin();
        let l = &self.layers;

        if !l.content.is_null() {
            set_key(l.content, "transform.scale", sc);
        }

        let since = ms_since(self.content_at, now);
        for (i, chip) in l.chips.iter().enumerate() {
            let p = if st.stagger && !reduce {
                ((since - i as f64 * STAGGER_MS) / CHIP_IN_MS).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let q = power3_out(p);
            let _: () = msg_send![*chip, setOpacity: q as f32];
            set_key(*chip, "transform.translation.y", -(1.0 - q) * CHIP_RISE_PX * s);
        }

        let pulse = match self.pulse_at {
            Some(p) if st.counter_pulse && !reduce => {
                let q = ms_since(p, now) / PULSE_MS;
                if q < 1.0 {
                    (std::f64::consts::PI * q).sin()
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        if !l.count.is_null() {
            set_key(l.count, "transform.scale", 1.0 + 0.22 * pulse);
        }

        let t = now.saturating_duration_since(self.born).as_secs_f64();
        let breath = if st.glow_breathing && !reduce {
            let b = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * t / BREATH_PERIOD_S).cos();
            0.65 + 0.35 * b
        } else {
            1.0
        };
        for (g, base, breathes) in &l.glows {
            let f = if *breathes { breath } else { 1.0 };
            let o = (*base as f64 * f * (1.0 + 0.9 * pulse)).min(1.0);
            let _: () = msg_send![*g, setShadowOpacity: o as f32];
        }

        if !l.border.is_null() && theme::spec(st.theme).border_rotates && !reduce {
            let a = 2.0 * std::f64::consts::PI * t / ROTATE_PERIOD_S;
            let end = CGPoint { x: 0.5 + 0.5 * a.cos(), y: 0.5 + 0.5 * a.sin() };
            let _: () = msg_send![l.border, setEndPoint: end];
        }

        tx_commit(tx);
    }

    unsafe fn ensure_window(&mut self) -> bool {
        if !self.win.is_null() {
            return true;
        }
        let (Some(win_cls), Some(color_cls)) = (Class::get("NSWindow"), Class::get("NSColor"))
        else {
            return false;
        };
        let alloc: *mut Object = msg_send![win_cls, alloc];
        let w: *mut Object = msg_send![
            alloc,
            initWithContentRect: CGRect::new(0.0, 0.0, 100.0, 100.0)
            styleMask: 0usize
            backing: 2usize
            defer: NO
        ];
        if w.is_null() {
            return false;
        }
        let clear: *mut Object = msg_send![color_cls, clearColor];
        let _: () = msg_send![w, setOpaque: NO];
        let _: () = msg_send![w, setBackgroundColor: clear];
        let _: () = msg_send![w, setHasShadow: NO];
        let _: () = msg_send![w, setIgnoresMouseEvents: YES];
        let _: () = msg_send![w, setReleasedWhenClosed: NO];
        let _: () = msg_send![w, setLevel: WINDOW_LEVEL];
        // CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenAuxiliary
        let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
        let _: () = msg_send![w, setCollectionBehavior: behavior];
        let _: () = msg_send![w, setAlphaValue: 0.0f64];
        let view: *mut Object = msg_send![w, contentView];
        let _: () = msg_send![view, setWantsLayer: YES];
        self.win = w;
        true
    }

    /// Rebuilds the layer tree for the current content, theme, screen and size.
    unsafe fn render(&mut self) {
        let Some(content) = self.content.clone() else {
            return;
        };
        if !self.ensure_window() {
            return;
        }
        let st = self.style.clone();
        let th = theme::spec(st.theme);
        let fixed = (st.screen_mode == KeycastScreenMode::Fixed && !st.fixed_screen.is_empty())
            .then_some(st.fixed_screen.as_str());
        let screen = pick_screen(self.target.as_deref(), fixed);
        let place = st.placement_for(&screen.key);
        let s = (place.scale as f64).clamp(0.5, 2.5);
        self.scale = s;
        let bs = screen.backing_scale;

        let pill_h = (PILL_H * s).round();
        let chip_h = (CHIP_H * s).round();
        let pad_x = PILL_PAD_X * s;
        let gap = GAP * s;
        let chip_radius = CHIP_RADIUS * s;

        let key_font = if th.mono_keys {
            mono_font(KEY_FONT * s, 0.23)
        } else {
            brand_font(KEY_FONT * s)
        };
        let typed_font = mono_font(TYPED_FONT * s, 0.0);
        let count_font = mono_font(COUNT_FONT * s, 0.3);

        // (text, font, is_modifier)
        let chips: Vec<(String, *mut Object, bool)> = match &content {
            Content::Combo(tokens) => tokens
                .iter()
                .map(|t| (t.clone(), key_font, MODIFIERS.contains(&t.as_str())))
                .collect(),
            Content::Typed(text) => {
                vec![(text.replace(' ', "\u{2009}␣\u{2009}"), typed_font, false)]
            }
        };
        let is_typed = matches!(content, Content::Typed(_));
        let count_text = (self.count > 1).then(|| format!("×{}", self.count));

        let mut chip_sizes = Vec::with_capacity(chips.len());
        let mut pill_w = pad_x * 2.0;
        for (text, font, _) in &chips {
            let sz = measure(text, *font);
            let w = (sz.width + CHIP_PAD_X * s * 2.0).max(CHIP_MIN_W * s).ceil();
            chip_sizes.push((w, sz.height));
            pill_w += w;
        }
        pill_w += gap * chips.len().saturating_sub(1) as f64;
        let count_size = count_text.as_ref().map(|t| measure(t, count_font));
        if let Some(cs) = count_size {
            pill_w += gap + cs.width.ceil() + 4.0 * s;
        }
        let pill_w = pill_w.ceil().max(pill_h);

        // ---- position: anchor on a 3×3 grid of the usable area + % offset
        let pad = SHADOW_PAD * s;
        let col = place.anchor.col();
        let row = place.anchor.row();
        let p = place_box(screen.visible, &place, pill_w, pill_h);
        let (px, py) = (p.x, p.y);
        self.base_origin = CGPoint { x: (px - pad).round(), y: (py - pad).round() };
        self.slide_dir = match (col, row) {
            (0, _) => (-1.0, 0.0),
            (2, _) => (1.0, 0.0),
            (_, 0) => (0.0, 1.0),
            _ => (0.0, -1.0),
        };

        let frame = CGRect::new(
            self.base_origin.x,
            self.base_origin.y,
            pill_w + pad * 2.0,
            pill_h + pad * 2.0,
        );
        let _: () = msg_send![self.win, setFrame: frame display: NO];

        let view: *mut Object = msg_send![self.win, contentView];
        let root: *mut Object = msg_send![view, layer];
        if root.is_null() {
            return;
        }

        let tx = tx_begin();
        let _: () = msg_send![root, setSublayers: null_mut::<Object>()];

        // Container: the entrance "Scale" animation transforms it around its center.
        let content_l = new_layer("CALayer");
        let _: () = msg_send![content_l, setFrame: CGRect::new(pad, pad, pill_w, pill_h)];
        let _: () = msg_send![root, addSublayer: content_l];

        let bounds = CGRect::new(0.0, 0.0, pill_w, pill_h);
        let radius = pill_h / 2.0;
        let glow = theme::resolved_glow(th, st.accent);
        let bg = (st.bg_opacity as f64).clamp(0.3, 1.0);
        let mut layers = Layers::empty();
        layers.content = content_l;

        if th.pill {
            for g in [th.glow2, glow].into_iter().flatten() {
                layers.glows.push(glow_layer(content_l, bounds, radius, g, s));
            }

            let pill = new_layer("CALayer");
            let _: () = msg_send![pill, setFrame: bounds];
            let _: () = msg_send![pill, setCornerRadius: radius];
            set_color(pill, Prop::Background, th.fill, bg);
            let _: () = msg_send![content_l, addSublayer: pill];

            if th.sheen > 0.0 {
                // white 0.35 -> clear from the top-left
                let sheen = new_layer("CAGradientLayer");
                let _: () = msg_send![sheen, setFrame: bounds];
                let _: () = msg_send![sheen, setCornerRadius: radius];
                let _: () = msg_send![sheen, setMasksToBounds: YES];
                set_gradient(sheen, &[((255, 255, 255), 0.35), ((255, 255, 255), 0.0)], &[0.0, 0.4]);
                let _: () = msg_send![sheen, setStartPoint: CGPoint { x: 0.0, y: 1.0 }];
                let _: () = msg_send![sheen, setEndPoint: CGPoint { x: 0.6, y: 0.0 }];
                let _: () = msg_send![sheen, setOpacity: th.sheen];
                let _: () = msg_send![content_l, addSublayer: sheen];
            }

            let border = gradient_border(bounds, radius, th);
            let _: () = msg_send![content_l, addSublayer: border];
            layers.border = border;
        }

        // ---- key chips
        let mark = theme::resolved_mark(th, st.accent);
        let depth = if th.keycap { KEY_DEPTH * s } else { 0.0 };
        let chip_y = ((pill_h - chip_h) / 2.0 + depth / 2.0).round();
        let mut x = pad_x;
        for ((text, font, is_mod), (w, text_h)) in chips.iter().zip(chip_sizes.iter()) {
            let w = *w;
            let local = CGRect::new(0.0, 0.0, w, chip_h);
            let holder = new_layer("CALayer");
            let _: () = msg_send![holder, setFrame: CGRect::new(x, chip_y, w, chip_h)];
            let _: () = msg_send![content_l, addSublayer: holder];

            if th.keycap {
                if let Some(g) = glow {
                    layers.glows.push(glow_layer(holder, local, chip_radius, g, s));
                }
                // Darker base under the cap gives the key its depth.
                let base = new_layer("CALayer");
                let _: () = msg_send![base, setFrame: CGRect::new(0.0, -depth, w, chip_h)];
                let _: () = msg_send![base, setCornerRadius: chip_radius];
                set_color(base, Prop::Background, (6, 6, 6), bg);
                let _: () = msg_send![holder, addSublayer: base];

                let cap = new_layer("CAGradientLayer");
                let _: () = msg_send![cap, setFrame: local];
                let _: () = msg_send![cap, setCornerRadius: chip_radius];
                let _: () = msg_send![cap, setMasksToBounds: YES];
                set_gradient(cap, &[((40, 40, 40), bg), ((20, 20, 20), bg)], &[0.0, 1.0]);
                let _: () = msg_send![cap, setStartPoint: CGPoint { x: 0.5, y: 1.0 }];
                let _: () = msg_send![cap, setEndPoint: CGPoint { x: 0.5, y: 0.0 }];
                if let Some((c, a)) = th.chip_border {
                    set_color(cap, Prop::Border, c, a);
                    let _: () = msg_send![cap, setBorderWidth: 1.0f64];
                }
                let _: () = msg_send![holder, addSublayer: cap];
            } else {
                let cap = new_layer("CALayer");
                let _: () = msg_send![cap, setFrame: local];
                let _: () = msg_send![cap, setCornerRadius: chip_radius];
                set_color(cap, Prop::Background, th.chip_fill.0, th.chip_fill.1);
                if let Some((c, a)) = th.chip_border {
                    set_color(cap, Prop::Border, c, a);
                    let _: () = msg_send![cap, setBorderWidth: 1.0f64];
                }
                let _: () = msg_send![holder, addSublayer: cap];
            }

            let color = if is_typed { th.typed_text } else { th.text };
            let label = text_layer(text, *font, color, bs);
            let _: () = msg_send![
                label,
                setFrame: CGRect::new(0.0, ((chip_h - text_h) / 2.0).round(), w, text_h.ceil())
            ];
            let _: () = msg_send![holder, addSublayer: label];

            if let (Some(c), true) = (mark, *is_mod) {
                let u = new_layer("CALayer");
                let uw = (w * 0.36).round();
                let _: () = msg_send![
                    u,
                    setFrame: CGRect::new(((w - uw) / 2.0).round(), (5.0 * s).round(), uw, (2.0 * s).max(1.5))
                ];
                let _: () = msg_send![u, setCornerRadius: s];
                set_color(u, Prop::Background, c, 1.0);
                let _: () = msg_send![holder, addSublayer: u];
            }

            layers.chips.push(holder);
            x += w + gap;
        }

        // ---- repeat counter (×N)
        if let (Some(text), Some(cs)) = (&count_text, count_size) {
            let label = text_layer(text, count_font, theme::resolved_counter(th, st.accent), bs);
            let _: () = msg_send![
                label,
                setFrame: CGRect::new(x, ((pill_h - cs.height) / 2.0).round(), cs.width.ceil() + 4.0 * s, cs.height.ceil())
            ];
            let _: () = msg_send![content_l, addSublayer: label];
            layers.count = label;
        }

        self.layers = layers;
        self.apply_visual(Instant::now());
        tx_commit(tx);

        let _: () = msg_send![self.win, orderFrontRegardless];
    }
}
