//! macOS side of the censor: one borderless, click-through window per display that
//! draws the boxes. Everything here runs on the main thread; other threads reach it
//! through `command` / `publish` (GCD main queue), like the timer overlay.
//!
//! The windows are listed in `window_numbers()` so the OCR capture can leave them
//! out: Vision always reads what is under the boxes, so there is no flicker, while a
//! recorder such as OBS captures the windows and the boxes show up in the video.

use super::geom::Rect;
use super::{current_config, ocr, toggle, Cmd, DisplayBoxes};
use crate::config::{CensorConfig, CensorStyle};
use crate::keycast::theme::MINT;
use crate::mackit::*;
use objc::runtime::{Class, Object, NO, YES};
use objc::{msg_send, sel, sel_impl};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Above the keycast (27) so a key combo never hides a box, below the screen saver.
const WINDOW_LEVEL: isize = 28;
const LABEL: &str = "OCULTO";
const RADIUS: f64 = 4.0;
// Capibara night tint (same family as the settings background) and teal accent.
const TINT: (u8, u8, u8) = (24, 22, 30);
const TEAL: (u8, u8, u8) = (23, 190, 187);

/// NSVisualEffectMaterialHUDWindow / BlendingModeBehindWindow / StateActive.
const VFX_MATERIAL_HUD: isize = 13;
const VFX_BEHIND_WINDOW: isize = 0;
const VFX_ACTIVE: isize = 1;

/// `(display id, window number)` of the live overlay windows.
static WINDOWS: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());
/// Bumped on every start / stop so frames from a stopped worker are ignored.
static GEN: AtomicU64 = AtomicU64::new(0);

pub(super) fn window_numbers() -> Vec<(u32, u32)> {
    WINDOWS.lock().map(|w| w.clone()).unwrap_or_default()
}

struct Win {
    ptr: *mut Object,
    frame: Rect,
    boxes: Vec<Rect>,
    /// Style the boxes were drawn with; a change forces a redraw.
    drawn: Option<(CensorStyle, bool)>,
}

struct Worker {
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    wins: HashMap<u32, Win>,
    worker: Option<Worker>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

enum Msg {
    Cmd(Cmd),
    Frame(u64, Vec<DisplayBoxes>),
    Shutdown,
}

fn post(msg: Msg) {
    unsafe {
        dispatch_async_f(
            &_dispatch_main_q as *const c_void,
            Box::into_raw(Box::new(msg)) as *mut c_void,
            on_main,
        );
    }
}

/// Safe from any thread (the hotkey arrives on the event-tap thread).
pub fn command(cmd: Cmd) {
    post(Msg::Cmd(cmd));
}

pub(super) fn publish(gen: u64, frames: Vec<DisplayBoxes>) {
    post(Msg::Frame(gen, frames));
}

/// Stops the worker and removes every overlay now (on the main thread) or as soon as
/// the main queue runs. Called on quit.
pub fn shutdown() {
    GEN.fetch_add(1, Ordering::SeqCst);
    if unsafe { libc::pthread_main_np() } != 0 {
        STATE.with(|s| s.borrow_mut().stop_all());
    } else {
        post(Msg::Shutdown);
    }
}

unsafe extern "C" fn on_main(ctx: *mut c_void) {
    let msg = *Box::from_raw(ctx as *mut Msg);
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        match msg {
            Msg::Cmd(Cmd::Toggle) => {
                toggle();
                st.refresh();
            }
            Msg::Cmd(Cmd::Refresh) => st.refresh(),
            Msg::Frame(gen, frames) => {
                if gen == GEN.load(Ordering::SeqCst) && st.worker.is_some() {
                    st.apply(&frames, &current_config());
                }
            }
            Msg::Shutdown => st.stop_all(),
        }
    });
}

impl State {
    /// Brings the worker and overlays in line with the config.
    fn refresh(&mut self) {
        let cfg = current_config();
        if !cfg.active {
            self.stop_all();
            return;
        }
        if self.worker.is_none() {
            self.start();
        } else {
            // Style / label changed: redraw what we have with the new look.
            let frames: Vec<DisplayBoxes> = self
                .wins
                .iter()
                .map(|(id, w)| DisplayBoxes { display: *id, frame: w.frame, boxes: w.boxes.clone() })
                .collect();
            self.apply(&frames, &cfg);
        }
    }

    fn start(&mut self) {
        let gen = GEN.fetch_add(1, Ordering::SeqCst) + 1;
        // The windows must exist before the first capture so it can exclude them.
        let frames = unsafe { screens_cocoa() };
        self.apply(&frames, &current_config());

        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("egz-censor".into())
            .spawn(move || ocr::run_worker(flag, gen));
        match spawned {
            Ok(_) => self.worker = Some(Worker { stop }),
            Err(e) => super::update_status(|s| s.error = Some(format!("no se pudo iniciar el hilo de OCR: {e}"))),
        }
    }

    /// Worker stopped, every overlay window gone, status cleared.
    fn stop_all(&mut self) {
        if let Some(w) = self.worker.take() {
            w.stop.store(true, Ordering::SeqCst);
        }
        GEN.fetch_add(1, Ordering::SeqCst);
        for (_, win) in self.wins.drain() {
            unsafe { close_window(win.ptr) };
        }
        if let Ok(mut w) = WINDOWS.lock() {
            w.clear();
        }
        super::update_status(|s| {
            s.running = false;
            s.boxes = 0;
        });
    }

    fn apply(&mut self, frames: &[DisplayBoxes], cfg: &CensorConfig) {
        unsafe {
            // Displays that were unplugged lose their window.
            let gone: Vec<u32> =
                self.wins.keys().copied().filter(|id| !frames.iter().any(|f| f.display == *id)).collect();
            for id in gone {
                if let Some(w) = self.wins.remove(&id) {
                    close_window(w.ptr);
                }
            }
            for f in frames {
                let win = match self.wins.get_mut(&f.display) {
                    Some(w) => w,
                    None => {
                        let Some(ptr) = new_window() else { continue };
                        self.wins.insert(
                            f.display,
                            Win { ptr, frame: Rect::default(), boxes: Vec::new(), drawn: None },
                        );
                        self.wins.get_mut(&f.display).expect("just inserted")
                    }
                };
                if win.frame != f.frame {
                    let fr = CGRect::new(f.frame.x, f.frame.y, f.frame.w, f.frame.h);
                    let _: () = msg_send![win.ptr, setFrame: fr display: NO];
                    win.frame = f.frame;
                    win.drawn = None; // positions are relative to the window
                }
                let look = (cfg.style, cfg.show_label);
                if win.drawn != Some(look) || win.boxes != f.boxes {
                    render(win.ptr, &f.frame, &f.boxes, cfg);
                    win.boxes = f.boxes.clone();
                    win.drawn = Some(look);
                }
                let _: () = msg_send![win.ptr, orderFrontRegardless];
            }
            let nums: Vec<(u32, u32)> = self
                .wins
                .iter()
                .map(|(id, w)| {
                    let n: isize = msg_send![w.ptr, windowNumber];
                    (*id, n.max(0) as u32)
                })
                .collect();
            if let Ok(mut w) = WINDOWS.lock() {
                *w = nums;
            }
        }
    }
}

/// Empty boxes for every connected screen (their Cocoa frames), to create the windows.
unsafe fn screens_cocoa() -> Vec<DisplayBoxes> {
    let Some(cls) = Class::get("NSScreen") else { return Vec::new() };
    let arr: *mut Object = msg_send![cls, screens];
    let n: usize = msg_send![arr, count];
    let mut out = Vec::new();
    for i in 0..n {
        let s: *mut Object = msg_send![arr, objectAtIndex: i];
        let fr: CGRect = msg_send![s, frame];
        // NSScreenNumber is the CGDirectDisplayID the worker uses.
        let desc: *mut Object = msg_send![s, deviceDescription];
        let key = ns_string("NSScreenNumber");
        let num: *mut Object = msg_send![desc, objectForKey: key];
        if num.is_null() {
            continue;
        }
        let id: u32 = msg_send![num, unsignedIntValue];
        out.push(DisplayBoxes {
            display: id,
            frame: Rect::new(fr.origin.x, fr.origin.y, fr.size.width, fr.size.height),
            boxes: Vec::new(),
        });
    }
    out
}

unsafe fn new_window() -> Option<*mut Object> {
    let (win_cls, color_cls) = (Class::get("NSWindow")?, Class::get("NSColor")?);
    let alloc: *mut Object = msg_send![win_cls, alloc];
    let w: *mut Object = msg_send![
        alloc,
        initWithContentRect: CGRect::new(0.0, 0.0, 100.0, 100.0)
        styleMask: 0usize // borderless: can never become key, never takes the keyboard
        backing: 2usize
        defer: NO
    ];
    if w.is_null() {
        return None;
    }
    let clear: *mut Object = msg_send![color_cls, clearColor];
    let _: () = msg_send![w, setOpaque: NO];
    let _: () = msg_send![w, setBackgroundColor: clear];
    let _: () = msg_send![w, setHasShadow: NO];
    let _: () = msg_send![w, setReleasedWhenClosed: NO];
    let _: () = msg_send![w, setLevel: WINDOW_LEVEL];
    let _: () = msg_send![w, setIgnoresMouseEvents: YES]; // click-through
    // CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenAuxiliary
    let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
    let _: () = msg_send![w, setCollectionBehavior: behavior];
    let view: *mut Object = msg_send![w, contentView];
    let _: () = msg_send![view, setWantsLayer: YES];
    Some(w)
}

unsafe fn close_window(w: *mut Object) {
    let _: () = msg_send![w, orderOut: null_mut::<Object>()];
    let _: () = msg_send![w, close];
    let _: () = msg_send![w, release];
}

/// Redraws every box of one display. `frame` is the window's Cocoa frame.
unsafe fn render(win: *mut Object, frame: &Rect, boxes: &[Rect], cfg: &CensorConfig) {
    let view: *mut Object = msg_send![win, contentView];
    let root: *mut Object = msg_send![view, layer];
    if root.is_null() {
        return;
    }
    let scale: f64 = msg_send![win, backingScaleFactor];
    let tx = tx_begin();
    let _: () = msg_send![root, setSublayers: null_mut::<Object>()];
    let empty: *mut Object = msg_send![Class::get("NSArray").expect("NSArray"), array];
    let _: () = msg_send![view, setSubviews: empty];

    let font = mono_font(11.0, 0.45);
    let label_w = measure(LABEL, font).width.ceil();
    for b in boxes {
        let local = CGRect::new(b.x - frame.x, b.y - frame.y, b.w, b.h);
        match cfg.style {
            CensorStyle::Solid => solid_box(root, local, cfg.show_label, label_w, font, scale),
            CensorStyle::Blur => blur_box(view, local),
        }
    }
    tx_commit(tx);
}

/// Opaque black box with a thin teal edge and, when it fits, the "OCULTO" label.
unsafe fn solid_box(root: *mut Object, r: CGRect, label: bool, label_w: f64, font: *mut Object, scale: f64) {
    let layer = new_layer("CALayer");
    let _: () = msg_send![layer, setFrame: r];
    let _: () = msg_send![layer, setCornerRadius: RADIUS.min(r.size.height / 2.0)];
    set_color(layer, Prop::Background, (0, 0, 0), 1.0);
    set_color(layer, Prop::Border, TEAL, 0.55);
    let _: () = msg_send![layer, setBorderWidth: 1.0f64];
    let _: () = msg_send![root, addSublayer: layer];

    let fits = r.size.width >= label_w + 12.0 && r.size.height >= 14.0;
    if label && fits {
        let h = 14.0;
        let t = text_layer(LABEL, font, MINT, scale);
        let _: () = msg_send![
            t,
            setFrame: CGRect::new(0.0, ((r.size.height - h) / 2.0).round(), r.size.width, h)
        ];
        let _: () = msg_send![layer, addSublayer: t];
    }
}

/// Live blur of whatever is behind the window plus a dark Capibara tint on top. The
/// tint is strong on purpose: blur alone leaves large text half readable, and the
/// box must never show a secret during the frame the blur takes to warm up.
unsafe fn blur_box(view: *mut Object, r: CGRect) {
    let (Some(vfx_cls), Some(view_cls)) = (Class::get("NSVisualEffectView"), Class::get("NSView")) else {
        return;
    };
    let vfx: *mut Object = msg_send![vfx_cls, alloc];
    let vfx: *mut Object = msg_send![vfx, initWithFrame: r];
    let _: () = msg_send![vfx, setMaterial: VFX_MATERIAL_HUD];
    let _: () = msg_send![vfx, setBlendingMode: VFX_BEHIND_WINDOW];
    let _: () = msg_send![vfx, setState: VFX_ACTIVE];
    let _: () = msg_send![vfx, setWantsLayer: YES];
    let vl: *mut Object = msg_send![vfx, layer];
    if !vl.is_null() {
        let _: () = msg_send![vl, setCornerRadius: RADIUS];
        let _: () = msg_send![vl, setMasksToBounds: YES];
    }
    let _: () = msg_send![view, addSubview: vfx];
    let _: () = msg_send![vfx, release];

    let tint: *mut Object = msg_send![view_cls, alloc];
    let tint: *mut Object = msg_send![tint, initWithFrame: r];
    let _: () = msg_send![tint, setWantsLayer: YES];
    let tl: *mut Object = msg_send![tint, layer];
    if !tl.is_null() {
        let _: () = msg_send![tl, setCornerRadius: RADIUS];
        set_color(tl, Prop::Background, TINT, 0.82);
        set_color(tl, Prop::Border, TEAL, 0.5);
        let _: () = msg_send![tl, setBorderWidth: 1.0f64];
    }
    let _: () = msg_send![view, addSubview: tint];
    let _: () = msg_send![tint, release];
}
