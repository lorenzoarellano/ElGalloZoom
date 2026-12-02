//! Shared macOS overlay toolkit: CoreGraphics types, Core Animation helpers, the
//! Capibara pill pieces (glow, gradient border), screens and grid placement.
//! Used by the keycast and the stopwatch so both look and position the same way.

#![allow(dead_code)]

use crate::config::KeycastPlacement;
use crate::keycast::theme::{Glow, Rgb, ThemeSpec, BLACK};
use objc::runtime::{Class, Object, BOOL, NO, YES};
use objc::{msg_send, sel, sel_impl};
use std::ffi::{c_char, c_void, CStr};
use std::ptr::{null, null_mut};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct CGPoint {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct CGSize {
    pub(crate) width: f64,
    pub(crate) height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct CGRect {
    pub(crate) origin: CGPoint,
    pub(crate) size: CGSize,
}

impl CGRect {
    pub(crate) fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
    }
    pub(crate) fn contains(&self, p: CGPoint) -> bool {
        p.x >= self.origin.x
            && p.x < self.origin.x + self.size.width
            && p.y >= self.origin.y
            && p.y < self.origin.y + self.size.height
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    pub(crate) fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> *mut c_void;
    pub(crate) fn CGColorRelease(color: *mut c_void);
    pub(crate) fn CGPathCreateWithRoundedRect(
        rect: CGRect,
        corner_w: f64,
        corner_h: f64,
        transform: *const c_void,
    ) -> *mut c_void;
    pub(crate) fn CGPathRelease(path: *mut c_void);
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    pub(crate) static NSFontAttributeName: *mut Object;
}

extern "C" {
    pub(crate) static _dispatch_main_q: c_void;
    pub(crate) fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
    pub(crate) fn dispatch_after_f(
        when: u64,
        queue: *const c_void,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
    pub(crate) fn dispatch_time(when: u64, delta_ns: i64) -> u64;
}

// ------------------------------------------------------------ theme layers

/// A layer that only draws a soft shadow in the shape of a rounded rect (glow).
pub(crate) unsafe fn glow_layer(
    parent: *mut Object,
    bounds: CGRect,
    radius: f64,
    g: Glow,
    s: f64,
) -> (*mut Object, f32, bool) {
    let l = new_layer("CALayer");
    let _: () = msg_send![l, setFrame: bounds];
    let r = radius.min(bounds.size.width / 2.0).min(bounds.size.height / 2.0);
    let path = CGPathCreateWithRoundedRect(
        CGRect::new(0.0, 0.0, bounds.size.width, bounds.size.height),
        r,
        r,
        null(),
    );
    let _: () = msg_send![l, setShadowPath: path];
    CGPathRelease(path);
    set_color(l, Prop::Shadow, g.color, 1.0);
    let _: () = msg_send![l, setShadowOpacity: g.opacity];
    let _: () = msg_send![l, setShadowRadius: g.radius * s];
    let _: () = msg_send![l, setShadowOffset: CGSize { width: 0.0, height: -g.offset_y * s }];
    let _: () = msg_send![parent, addSublayer: l];
    (l, g.opacity, g.color != BLACK)
}

/// 1px gradient ring: a gradient layer masked by a stroked rounded rect.
pub(crate) unsafe fn gradient_border(bounds: CGRect, radius: f64, th: &ThemeSpec) -> *mut Object {
    let border = new_layer("CAGradientLayer");
    let _: () = msg_send![border, setFrame: bounds];
    let stops: Vec<(Rgb, f64)> = th.border.iter().map(|c| (*c, 1.0)).collect();
    set_gradient(border, &stops, th.border_locs);
    if th.border_conic {
        let _: () = msg_send![border, setType: ns_string("conic")];
        let _: () = msg_send![border, setStartPoint: CGPoint { x: 0.5, y: 0.5 }];
        let _: () = msg_send![border, setEndPoint: CGPoint { x: 1.0, y: 0.5 }];
    } else {
        let _: () = msg_send![border, setStartPoint: CGPoint { x: 0.0, y: 1.0 }];
        let _: () = msg_send![border, setEndPoint: CGPoint { x: 1.0, y: 0.0 }];
    }
    let _: () = msg_send![border, setOpacity: th.border_opacity];

    let bw = th.border_width;
    let mask = new_layer("CAShapeLayer");
    let _: () = msg_send![mask, setFrame: bounds];
    let r = (radius - bw / 2.0).max(0.0);
    let path = CGPathCreateWithRoundedRect(
        CGRect::new(bw / 2.0, bw / 2.0, bounds.size.width - bw, bounds.size.height - bw),
        r,
        r,
        null(),
    );
    let _: () = msg_send![mask, setPath: path];
    CGPathRelease(path);
    let _: () = msg_send![mask, setFillColor: null_mut::<c_void>()];
    set_color(mask, Prop::Stroke, (0, 0, 0), 1.0);
    let _: () = msg_send![mask, setLineWidth: bw];
    let _: () = msg_send![border, setMask: mask];
    border
}

pub(crate) unsafe fn set_key(layer: *mut Object, key_path: &str, v: f64) {
    let Some(num_cls) = Class::get("NSNumber") else {
        return;
    };
    let n: *mut Object = msg_send![num_cls, numberWithDouble: v];
    let _: () = msg_send![layer, setValue: n forKeyPath: ns_string(key_path)];
}

pub(crate) unsafe fn tx_begin() -> Option<&'static Class> {
    let tx = Class::get("CATransaction")?;
    let _: () = msg_send![tx, begin];
    let _: () = msg_send![tx, setDisableActions: YES];
    Some(tx)
}

pub(crate) unsafe fn tx_commit(tx: Option<&'static Class>) {
    if let Some(tx) = tx {
        let _: () = msg_send![tx, commit];
    }
}

// ------------------------------------------------------------ screens

pub(crate) struct Screen {
    pub(crate) key: String,
    pub(crate) frame: CGRect,
    pub(crate) visible: CGRect,
    pub(crate) backing_scale: f64,
    pub(crate) is_main: bool,
}

/// Connected screens, keyed by their name ("Built-in Retina Display", "LG HDR 4K", ...).
/// Identical monitors get " #2", " #3" so each keeps its own placement.
pub(crate) unsafe fn screens() -> Vec<Screen> {
    let Some(screen_cls) = Class::get("NSScreen") else {
        return Vec::new();
    };
    let arr: *mut Object = msg_send![screen_cls, screens];
    if arr.is_null() {
        return Vec::new();
    }
    let count: usize = msg_send![arr, count];
    let mut out: Vec<Screen> = Vec::with_capacity(count);
    for i in 0..count {
        let s: *mut Object = msg_send![arr, objectAtIndex: i];
        let frame: CGRect = msg_send![s, frame];
        let visible: CGRect = msg_send![s, visibleFrame];
        let backing_scale: f64 = msg_send![s, backingScaleFactor];
        let base = screen_name(s).unwrap_or_else(|| format!("Pantalla {}", i + 1));
        let mut key = base.clone();
        let mut n = 2;
        while out.iter().any(|o| o.key == key) {
            key = format!("{base} #{n}");
            n += 1;
        }
        out.push(Screen { key, frame, visible, backing_scale, is_main: i == 0 });
    }
    out
}

pub(crate) unsafe fn screen_name(s: *mut Object) -> Option<String> {
    let responds: BOOL = msg_send![s, respondsToSelector: sel!(localizedName)];
    if responds == NO {
        return None;
    }
    let ns: *mut Object = msg_send![s, localizedName];
    if ns.is_null() {
        return None;
    }
    let c: *const c_char = msg_send![ns, UTF8String];
    (!c.is_null()).then(|| CStr::from_ptr(c).to_string_lossy().into_owned())
}

/// `target` screen, else `fixed` (if connected), else the screen under the mouse.
pub(crate) unsafe fn pick_screen(target: Option<&str>, fixed: Option<&str>) -> Screen {
    let mut list = screens();
    for k in [target, fixed].into_iter().flatten() {
        if let Some(i) = list.iter().position(|s| s.key == k) {
            return list.swap_remove(i);
        }
    }
    if let Some(event_cls) = Class::get("NSEvent") {
        let mouse: CGPoint = msg_send![event_cls, mouseLocation];
        if let Some(i) = list.iter().position(|s| s.frame.contains(mouse)) {
            return list.swap_remove(i);
        }
    }
    if !list.is_empty() {
        return list.swap_remove(0);
    }
    let r = CGRect::new(0.0, 0.0, 1440.0, 900.0);
    Screen { key: "Pantalla".into(), frame: r, visible: r, backing_scale: 2.0, is_main: true }
}

// ------------------------------------------------------------ placement

/// Distance kept from the usable area's edges (Dock / menu bar already excluded).
pub(crate) const SCREEN_MARGIN: f64 = 32.0;

/// Bottom-left (Cocoa) of a `w`×`h` box placed on the 3×3 grid of `vf` plus the % offset,
/// clamped inside the usable area.
pub(crate) fn place_box(vf: CGRect, place: &KeycastPlacement, w: f64, h: f64) -> CGPoint {
    let m = SCREEN_MARGIN;
    let fx = place.anchor.col() as f64 / 2.0;
    let fy = 1.0 - place.anchor.row() as f64 / 2.0; // Cocoa y grows upwards
    let px = vf.origin.x + m + fx * (vf.size.width - 2.0 * m - w)
        + place.offset_x as f64 / 100.0 * vf.size.width;
    let py = vf.origin.y + m + fy * (vf.size.height - 2.0 * m - h)
        + place.offset_y as f64 / 100.0 * vf.size.height;
    CGPoint {
        x: px.clamp(vf.origin.x, (vf.origin.x + vf.size.width - w).max(vf.origin.x)),
        y: py.clamp(vf.origin.y, (vf.origin.y + vf.size.height - h).max(vf.origin.y)),
    }
}

/// Inverse of `place_box`: the % offsets that put the box at `origin` for `place.anchor`.
pub(crate) fn offsets_for(vf: CGRect, place: &KeycastPlacement, w: f64, h: f64, origin: CGPoint) -> (f32, f32) {
    let m = SCREEN_MARGIN;
    let fx = place.anchor.col() as f64 / 2.0;
    let fy = 1.0 - place.anchor.row() as f64 / 2.0;
    let bx = vf.origin.x + m + fx * (vf.size.width - 2.0 * m - w);
    let by = vf.origin.y + m + fy * (vf.size.height - 2.0 * m - h);
    let ox = (origin.x - bx) / vf.size.width.max(1.0) * 100.0;
    let oy = (origin.y - by) / vf.size.height.max(1.0) * 100.0;
    ((ox as f32 * 10.0).round() / 10.0, (oy as f32 * 10.0).round() / 10.0)
}

// ------------------------------------------------------------ helpers

pub(crate) enum Prop {
    Background,
    Shadow,
    Stroke,
    Border,
}

pub(crate) unsafe fn set_color(layer: *mut Object, prop: Prop, rgb: (u8, u8, u8), alpha: f64) {
    let c = srgb(rgb, alpha);
    match prop {
        Prop::Background => {
            let _: () = msg_send![layer, setBackgroundColor: c];
        }
        Prop::Shadow => {
            let _: () = msg_send![layer, setShadowColor: c];
        }
        Prop::Stroke => {
            let _: () = msg_send![layer, setStrokeColor: c];
        }
        Prop::Border => {
            let _: () = msg_send![layer, setBorderColor: c];
        }
    }
    CGColorRelease(c);
}

pub(crate) unsafe fn srgb(rgb: (u8, u8, u8), alpha: f64) -> *mut c_void {
    CGColorCreateSRGB(rgb.0 as f64 / 255.0, rgb.1 as f64 / 255.0, rgb.2 as f64 / 255.0, alpha)
}

pub(crate) unsafe fn set_gradient(layer: *mut Object, stops: &[((u8, u8, u8), f64)], locations: &[f64]) {
    let (Some(arr_cls), Some(num_cls)) = (Class::get("NSArray"), Class::get("NSNumber")) else {
        return;
    };
    let colors_raw: Vec<*mut c_void> = stops.iter().map(|(rgb, a)| srgb(*rgb, *a)).collect();
    let colors: *mut Object = msg_send![
        arr_cls,
        arrayWithObjects: colors_raw.as_ptr() as *const *mut Object
        count: colors_raw.len()
    ];
    let nums: Vec<*mut Object> = locations
        .iter()
        .map(|v| {
            let n: *mut Object = msg_send![num_cls, numberWithDouble: *v];
            n
        })
        .collect();
    let locs: *mut Object = msg_send![arr_cls, arrayWithObjects: nums.as_ptr() count: nums.len()];
    let _: () = msg_send![layer, setColors: colors];
    let _: () = msg_send![layer, setLocations: locs];
    for c in colors_raw {
        CGColorRelease(c);
    }
}

pub(crate) unsafe fn new_layer(class: &str) -> *mut Object {
    let cls = Class::get(class).expect("QuartzCore layer class");
    msg_send![cls, layer]
}

pub(crate) unsafe fn ns_string(s: &str) -> *mut Object {
    let cls = Class::get("NSString").expect("NSString");
    let obj: *mut Object = msg_send![cls, alloc];
    let obj: *mut Object = msg_send![
        obj,
        initWithBytes: s.as_ptr() as *const c_void
        length: s.len()
        encoding: 4usize // NSUTF8StringEncoding
    ];
    msg_send![obj, autorelease]
}

/// Open Sans SemiBold if installed (brand font), otherwise the system font.
pub(crate) unsafe fn brand_font(size: f64) -> *mut Object {
    let cls = Class::get("NSFont").expect("NSFont");
    for name in ["OpenSans-SemiBold", "OpenSans-Semibold"] {
        let f: *mut Object = msg_send![cls, fontWithName: ns_string(name) size: size];
        if !f.is_null() {
            return f;
        }
    }
    msg_send![cls, systemFontOfSize: size weight: 0.3f64] // NSFontWeightSemibold
}

pub(crate) unsafe fn mono_font(size: f64, weight: f64) -> *mut Object {
    let cls = Class::get("NSFont").expect("NSFont");
    msg_send![cls, monospacedSystemFontOfSize: size weight: weight]
}

pub(crate) unsafe fn measure(text: &str, font: *mut Object) -> CGSize {
    let Some(dict_cls) = Class::get("NSDictionary") else {
        return CGSize { width: 0.0, height: 0.0 };
    };
    let attrs: *mut Object =
        msg_send![dict_cls, dictionaryWithObject: font forKey: NSFontAttributeName];
    msg_send![ns_string(text), sizeWithAttributes: attrs]
}

pub(crate) unsafe fn text_layer(text: &str, font: *mut Object, rgb: (u8, u8, u8), scale: f64) -> *mut Object {
    let layer = new_layer("CATextLayer");
    let size: f64 = msg_send![font, pointSize];
    let _: () = msg_send![layer, setString: ns_string(text)];
    let _: () = msg_send![layer, setFont: font];
    let _: () = msg_send![layer, setFontSize: size];
    let c = srgb(rgb, 1.0);
    let _: () = msg_send![layer, setForegroundColor: c];
    CGColorRelease(c);
    let _: () = msg_send![layer, setAlignmentMode: ns_string("center")];
    let _: () = msg_send![layer, setContentsScale: scale];
    layer
}
