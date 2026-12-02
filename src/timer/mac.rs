//! macOS stopwatch overlay: a Capibara pill (same themes as the keycast) in a
//! borderless window that OBS captures. Draggable unless locked; dragging saves the
//! new spot as that screen's placement. While running it can keep the Mac awake.

use super::{
    current_config, format_ms, now_ms, save_run, update_config, with_run, Cmd, Run,
};
use crate::config::{KeycastAnchor, KeycastScreenMode, TimerConfig, TimerFormat};
use crate::keycast::theme::{self, MINT, MUTED};
use crate::mackit::*;
use objc::runtime::{Class, Object, NO, YES};
use objc::{msg_send, sel, sel_impl};
use std::cell::RefCell;
use std::ffi::{c_char, c_void, CString};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: *const c_void,
        level: u32,
        name: *const c_void,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, encoding: u32) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_IOPM_ASSERTION_LEVEL_ON: u32 = 255;

// Between the magnifier (25) and the keycast (27): never magnified, never over the keycast.
const WINDOW_LEVEL: isize = 26;

const CONFIRM_FOR: Duration = Duration::from_millis(2500);
const CONFIRM_ABOVE_MS: u64 = 60_000;
const DOT_PERIOD_S: f64 = 1.6;
const BREATH_PERIOD_S: f64 = 2.4;
const ROTATE_PERIOD_S: f64 = 6.0;

// Layout at scale 1.0 (points)
const PILL_H: f64 = 56.0;
const PAD_X: f64 = 18.0;
const DOT: f64 = 10.0;
const GAP: f64 = 10.0;
const LABEL_FONT: f64 = 12.0;
const TIME_FONT: f64 = 28.0;
const EXTRA_FONT: f64 = 13.0;
const SHADOW_PAD: f64 = 40.0;
const KEY_DEPTH: f64 = 3.0;

struct Layers {
    glows: Vec<(*mut Object, f32, bool)>,
    border: *mut Object,
    dot: *mut Object,
    time: *mut Object,
}

impl Layers {
    fn empty() -> Self {
        Layers { glows: Vec::new(), border: null_mut(), dot: null_mut(), time: null_mut() }
    }
}

struct State {
    win: *mut Object,
    layers: Layers,
    screen_key: Option<String>,
    /// Window origin we set last; anything else means the user dragged it.
    placed_origin: CGPoint,
    pill_w: f64,
    pill_h: f64,
    pad: f64,
    time_text: String,
    ticking: bool,
    born: Instant,
    confirm_until: Option<Instant>,
    assertion: Option<u32>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        win: null_mut(),
        layers: Layers::empty(),
        screen_key: None,
        placed_origin: CGPoint::default(),
        pill_w: 0.0,
        pill_h: 0.0,
        pad: 0.0,
        time_text: String::new(),
        ticking: false,
        born: Instant::now(),
        confirm_until: None,
        assertion: None,
    });
}

/// Safe to call from any thread (hotkeys arrive on the event-tap thread).
pub fn command(cmd: Cmd) {
    let ctx = Box::new(cmd);
    unsafe {
        dispatch_async_f(
            &_dispatch_main_q as *const c_void,
            Box::into_raw(ctx) as *mut c_void,
            on_command_main,
        );
    }
}

unsafe extern "C" fn on_command_main(ctx: *mut c_void) {
    let cmd = *Box::from_raw(ctx as *mut Cmd);
    STATE.with(|s| s.borrow_mut().handle(cmd));
}

unsafe extern "C" fn tick_cb(_ctx: *mut c_void) {
    STATE.with(|s| s.borrow_mut().tick());
}

fn change(f: impl FnOnce(&mut Run)) -> Run {
    with_run(|r| {
        f(r);
        save_run(r);
        r.clone()
    })
}

impl State {
    fn confirming(&self) -> bool {
        self.confirm_until.map_or(false, |t| Instant::now() < t)
    }

    fn handle(&mut self, cmd: Cmd) {
        let cfg = current_config();
        let run = match cmd {
            Cmd::StartPause => {
                self.confirm_until = None;
                change(|r| {
                    r.start_pause_at(now_ms());
                    r.visible = true;
                })
            }
            Cmd::Reset => {
                let elapsed = with_run(|r| r.elapsed());
                if elapsed > CONFIRM_ABOVE_MS && !self.confirming() {
                    // Long measurement: ask for a second ⌃⌥R before throwing it away.
                    self.confirm_until = Some(Instant::now() + CONFIRM_FOR);
                    with_run(|r| r.clone())
                } else {
                    self.confirm_until = None;
                    change(|r| r.reset())
                }
            }
            Cmd::Lap => change(|r| r.lap_at(now_ms())),
            Cmd::Toggle => change(|r| r.visible = !r.visible),
            Cmd::Refresh | Cmd::Restore => with_run(|r| r.clone()),
        };

        self.sync_awake(&cfg, &run);
        if run.visible {
            unsafe { self.render(&cfg, &run) };
            self.kick();
        } else if !self.win.is_null() {
            unsafe {
                let _: () = msg_send![self.win, orderOut: null_mut::<Object>()];
            }
        }
    }

    /// Holds a "don't sleep the display" assertion while running with keep_awake on.
    fn sync_awake(&mut self, cfg: &TimerConfig, run: &Run) {
        let want = cfg.keep_awake && run.running();
        match (want, self.assertion) {
            (true, None) => unsafe {
                let kind = cfstr("PreventUserIdleDisplaySleep");
                let name = cfstr("ElGalloZoom: cronómetro en marcha");
                let mut id = 0u32;
                if IOPMAssertionCreateWithName(kind, K_IOPM_ASSERTION_LEVEL_ON, name, &mut id) == 0 {
                    self.assertion = Some(id);
                }
                CFRelease(kind);
                CFRelease(name);
            },
            (false, Some(id)) => unsafe {
                IOPMAssertionRelease(id);
                self.assertion = None;
            },
            _ => {}
        }
    }

    fn kick(&mut self) {
        if !self.ticking {
            self.ticking = true;
            self.tick();
        }
    }

    fn tick(&mut self) {
        let run = with_run(|r| r.clone());
        if !run.visible || self.win.is_null() {
            self.ticking = false;
            return;
        }
        let cfg = current_config();

        unsafe {
            self.detect_drag(&cfg);

            let text = format_ms(run.elapsed(), cfg.format);
            let confirm_expired = self.confirm_until.map_or(false, |t| Instant::now() >= t);
            if confirm_expired {
                self.confirm_until = None;
            }
            if confirm_expired || text.len() != self.time_text.len() {
                self.render(&cfg, &run); // width changes: lay out again
            } else if text != self.time_text && !self.layers.time.is_null() {
                let tx = tx_begin();
                let _: () = msg_send![self.layers.time, setString: ns_string(&text)];
                tx_commit(tx);
                self.time_text = text;
            }
            self.animate(&cfg, &run);
        }

        let every_ms: i64 = match (run.running(), cfg.format) {
            (true, TimerFormat::Tenths) => 50,
            (true, _) => 100,
            _ => 250,
        };
        unsafe {
            dispatch_after_f(
                dispatch_time(0, every_ms * 1_000_000),
                &_dispatch_main_q as *const c_void,
                null_mut(),
                tick_cb,
            );
        }
    }

    /// Running dot pulse, breathing glow and the rotating Aurora border.
    unsafe fn animate(&self, cfg: &TimerConfig, run: &Run) {
        let t = self.born.elapsed().as_secs_f64();
        let wave = |period: f64| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * t / period).cos();
        let tx = tx_begin();
        if !self.layers.dot.is_null() {
            let o = if run.running() { 0.45 + 0.55 * wave(DOT_PERIOD_S) } else { 1.0 };
            let _: () = msg_send![self.layers.dot, setOpacity: o as f32];
        }
        let breath = if run.running() { 0.65 + 0.35 * wave(BREATH_PERIOD_S) } else { 0.8 };
        for (g, base, breathes) in &self.layers.glows {
            let f = if *breathes { breath } else { 1.0 };
            let _: () = msg_send![*g, setShadowOpacity: (*base as f64 * f) as f32];
        }
        if !self.layers.border.is_null() && theme::spec(cfg.theme).border_rotates {
            let a = 2.0 * std::f64::consts::PI * t / ROTATE_PERIOD_S;
            let end = CGPoint { x: 0.5 + 0.5 * a.cos(), y: 0.5 + 0.5 * a.sin() };
            let _: () = msg_send![self.layers.border, setEndPoint: end];
        }
        tx_commit(tx);
    }

    /// When the user drops the panel somewhere new, save it as that screen's placement.
    unsafe fn detect_drag(&mut self, cfg: &TimerConfig) {
        if cfg.locked {
            return;
        }
        let f: CGRect = msg_send![self.win, frame];
        let moved = (f.origin.x - self.placed_origin.x).abs() > 0.5
            || (f.origin.y - self.placed_origin.y).abs() > 0.5;
        let Some(ev) = Class::get("NSEvent") else { return };
        let buttons: usize = msg_send![ev, pressedMouseButtons];
        if !moved || buttons != 0 {
            return;
        }
        let origin = CGPoint { x: f.origin.x + self.pad, y: f.origin.y + self.pad };
        let center = CGPoint { x: origin.x + self.pill_w / 2.0, y: origin.y + self.pill_h / 2.0 };
        let list = screens();
        let Some(screen) = list.iter().find(|s| s.frame.contains(center)).or(list.first()) else {
            return;
        };
        // Re-anchor to the grid cell under the pill's center so the % offsets stay small.
        let vf = screen.visible;
        let third = |v: f64, start: f64, len: f64| (((v - start) / len.max(1.0)) * 3.0).floor().clamp(0.0, 2.0) as usize;
        let col = third(center.x, vf.origin.x, vf.size.width);
        let row = 2 - third(center.y, vf.origin.y, vf.size.height); // Cocoa y grows upwards
        let mut place = cfg.placement_for(&screen.key);
        place.anchor = KeycastAnchor::ALL[row * 3 + col];
        let (ox, oy) = offsets_for(vf, &place, self.pill_w, self.pill_h, origin);
        place.offset_x = ox;
        place.offset_y = oy;
        let key = screen.key.clone();
        update_config(|t| {
            t.per_screen.insert(key.clone(), place);
            if t.screen_mode == KeycastScreenMode::Fixed {
                t.fixed_screen = key.clone();
            }
        });
        self.screen_key = Some(key);
        self.placed_origin = f.origin;
    }

    unsafe fn ensure_window(&mut self) -> bool {
        if !self.win.is_null() {
            return true;
        }
        let (Some(win_cls), Some(color_cls)) = (Class::get("NSWindow"), Class::get("NSColor")) else {
            return false;
        };
        let alloc: *mut Object = msg_send![win_cls, alloc];
        let w: *mut Object = msg_send![
            alloc,
            initWithContentRect: CGRect::new(0.0, 0.0, 200.0, 100.0)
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
        let _: () = msg_send![w, setReleasedWhenClosed: NO];
        let _: () = msg_send![w, setLevel: WINDOW_LEVEL];
        // CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenAuxiliary
        let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
        let _: () = msg_send![w, setCollectionBehavior: behavior];
        let view: *mut Object = msg_send![w, contentView];
        let _: () = msg_send![view, setWantsLayer: YES];
        self.win = w;
        true
    }

    unsafe fn render(&mut self, cfg: &TimerConfig, run: &Run) {
        if !self.ensure_window() {
            return;
        }
        let th = theme::spec(cfg.theme);

        // Stay on the same screen across redraws; a fixed screen wins when set.
        let wanted = if cfg.screen_mode == KeycastScreenMode::Fixed && !cfg.fixed_screen.is_empty() {
            Some(cfg.fixed_screen.clone())
        } else {
            self.screen_key.clone()
        };
        let screen = pick_screen(wanted.as_deref(), None);
        self.screen_key = Some(screen.key.clone());
        let place = cfg.placement_for(&screen.key);
        let s = (place.scale as f64).clamp(0.5, 2.5);
        let bs = screen.backing_scale;

        let h = (PILL_H * s).round();
        let pad_x = PAD_X * s;
        let gap = GAP * s;
        let dot = (DOT * s).round();

        let label = cfg.label.trim().to_uppercase();
        let label_font = mono_font(LABEL_FONT * s, 0.45);
        let time_font = mono_font(TIME_FONT * s, 0.35);
        let extra_font = mono_font(EXTRA_FONT * s, 0.2);

        let time_text = format_ms(run.elapsed(), cfg.format);
        // Measure with zeros so the pill never wobbles as digits change.
        let template: String = time_text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        let time_size = measure(&template, time_font);
        let time_w = time_size.width.ceil() + 2.0;

        let extra: Option<(String, theme::Rgb)> = if self.confirming() {
            Some(("¿REINICIAR? ⌃⌥R".into(), MINT))
        } else if cfg.show_last_lap {
            run.laps.last().map(|l| {
                let fmt = if cfg.format == TimerFormat::Tenths { TimerFormat::MinSec } else { cfg.format };
                (format!("V{} {}", run.laps.len(), format_ms(*l, fmt)), MUTED)
            })
        } else {
            None
        };

        let label_size = (!label.is_empty()).then(|| measure(&label, label_font));
        let extra_size = extra.as_ref().map(|(t, _)| measure(t, extra_font));
        let mut w = pad_x + dot + gap + time_w + pad_x;
        if let Some(ls) = label_size {
            w += ls.width.ceil() + gap;
        }
        if let Some(es) = extra_size {
            w += gap * 1.4 + es.width.ceil();
        }
        let w = w.ceil();

        let pad = SHADOW_PAD * s;
        let p = place_box(screen.visible, &place, w, h);
        let origin = CGPoint { x: (p.x - pad).round(), y: (p.y - pad).round() };
        let frame = CGRect::new(origin.x, origin.y, w + 2.0 * pad, h + 2.0 * pad);
        let _: () = msg_send![self.win, setFrame: frame display: NO];
        self.placed_origin = origin;
        self.pill_w = w;
        self.pill_h = h;
        self.pad = pad;

        let _: () = msg_send![self.win, setIgnoresMouseEvents: if cfg.locked { YES } else { NO }];
        let _: () = msg_send![self.win, setMovableByWindowBackground: if cfg.locked { NO } else { YES }];

        let view: *mut Object = msg_send![self.win, contentView];
        let root: *mut Object = msg_send![view, layer];
        if root.is_null() {
            return;
        }
        let tx = tx_begin();
        let _: () = msg_send![root, setSublayers: null_mut::<Object>()];

        let content = new_layer("CALayer");
        let _: () = msg_send![content, setFrame: CGRect::new(pad, pad, w, h)];
        let _: () = msg_send![root, addSublayer: content];

        let bounds = CGRect::new(0.0, 0.0, w, h);
        let radius = h / 2.0;
        let bg = (cfg.bg_opacity as f64).clamp(0.3, 1.0);
        let glow = theme::resolved_glow(th, cfg.accent);
        let mut layers = Layers::empty();

        if th.pill {
            for g in [th.glow2, glow].into_iter().flatten() {
                layers.glows.push(glow_layer(content, bounds, radius, g, s));
            }
            let pill = new_layer("CALayer");
            let _: () = msg_send![pill, setFrame: bounds];
            let _: () = msg_send![pill, setCornerRadius: radius];
            set_color(pill, Prop::Background, th.fill, bg);
            let _: () = msg_send![content, addSublayer: pill];

            if th.sheen > 0.0 {
                let sheen = new_layer("CAGradientLayer");
                let _: () = msg_send![sheen, setFrame: bounds];
                let _: () = msg_send![sheen, setCornerRadius: radius];
                let _: () = msg_send![sheen, setMasksToBounds: YES];
                set_gradient(sheen, &[((255, 255, 255), 0.35), ((255, 255, 255), 0.0)], &[0.0, 0.4]);
                let _: () = msg_send![sheen, setStartPoint: CGPoint { x: 0.0, y: 1.0 }];
                let _: () = msg_send![sheen, setEndPoint: CGPoint { x: 0.6, y: 0.0 }];
                let _: () = msg_send![sheen, setOpacity: th.sheen];
                let _: () = msg_send![content, addSublayer: sheen];
            }
            let border = gradient_border(bounds, radius, th);
            let _: () = msg_send![content, addSublayer: border];
            layers.border = border;
        } else {
            // Keycap theme: one physical key holding the whole readout.
            let r = 14.0 * s;
            if let Some(g) = glow {
                layers.glows.push(glow_layer(content, bounds, r, g, s));
            }
            let depth = KEY_DEPTH * s;
            let base = new_layer("CALayer");
            let _: () = msg_send![base, setFrame: CGRect::new(0.0, -depth, w, h)];
            let _: () = msg_send![base, setCornerRadius: r];
            set_color(base, Prop::Background, (6, 6, 6), bg);
            let _: () = msg_send![content, addSublayer: base];
            let cap = new_layer("CAGradientLayer");
            let _: () = msg_send![cap, setFrame: bounds];
            let _: () = msg_send![cap, setCornerRadius: r];
            let _: () = msg_send![cap, setMasksToBounds: YES];
            set_gradient(cap, &[((40, 40, 40), bg), ((20, 20, 20), bg)], &[0.0, 1.0]);
            let _: () = msg_send![cap, setStartPoint: CGPoint { x: 0.5, y: 1.0 }];
            let _: () = msg_send![cap, setEndPoint: CGPoint { x: 0.5, y: 0.0 }];
            if let Some((c, a)) = th.chip_border {
                set_color(cap, Prop::Border, c, a);
                let _: () = msg_send![cap, setBorderWidth: 1.0f64];
            }
            let _: () = msg_send![content, addSublayer: cap];
        }

        let accent = theme::resolved_counter(th, cfg.accent);
        let mut x = pad_x;

        // Status dot: accent and pulsing while running, grey when paused.
        let d = new_layer("CALayer");
        let _: () = msg_send![d, setFrame: CGRect::new(x, ((h - dot) / 2.0).round(), dot, dot)];
        let _: () = msg_send![d, setCornerRadius: dot / 2.0];
        let dot_color = if run.running() { accent } else { MUTED };
        set_color(d, Prop::Background, dot_color, 1.0);
        if run.running() {
            set_color(d, Prop::Shadow, accent, 1.0);
            let _: () = msg_send![d, setShadowOpacity: 0.8f32];
            let _: () = msg_send![d, setShadowRadius: 4.0 * s];
            let _: () = msg_send![d, setShadowOffset: CGSize { width: 0.0, height: 0.0 }];
        }
        let _: () = msg_send![content, addSublayer: d];
        layers.dot = d;
        x += dot + gap;

        if let Some(ls) = label_size {
            let l = text_layer(&label, label_font, accent, bs);
            let _: () = msg_send![
                l,
                setFrame: CGRect::new(x, ((h - ls.height) / 2.0).round(), ls.width.ceil(), ls.height.ceil())
            ];
            let _: () = msg_send![content, addSublayer: l];
            x += ls.width.ceil() + gap;
        }

        let time_color = if run.running() || run.elapsed() == 0 { th.text } else { theme::BODY };
        let t = text_layer(&time_text, time_font, time_color, bs);
        let _: () = msg_send![
            t,
            setFrame: CGRect::new(x, ((h - time_size.height) / 2.0).round(), time_w, time_size.height.ceil())
        ];
        let _: () = msg_send![content, addSublayer: t];
        layers.time = t;
        x += time_w;

        if let (Some((text, color)), Some(es)) = (&extra, extra_size) {
            x += gap * 1.4;
            let e = text_layer(text, extra_font, *color, bs);
            let _: () = msg_send![
                e,
                setFrame: CGRect::new(x, ((h - es.height) / 2.0).round(), es.width.ceil(), es.height.ceil())
            ];
            let _: () = msg_send![content, addSublayer: e];
        }

        self.layers = layers;
        self.time_text = time_text;
        self.animate(cfg, run);
        tx_commit(tx);
        let _: () = msg_send![self.win, orderFrontRegardless];
    }
}

unsafe fn cfstr(s: &str) -> *const c_void {
    let c = CString::new(s).unwrap_or_default();
    CFStringCreateWithCString(null(), c.as_ptr(), K_CF_STRING_ENCODING_UTF8)
}
