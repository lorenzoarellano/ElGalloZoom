//! Background capture + OCR. Runs on its own thread at utility QoS, so the 120 FPS
//! zoom loop and the UI never wait for it.
//!
//! Capture: ScreenCaptureKit (`SCScreenshotManager`, macOS 14+) with the overlay
//! windows listed in `excludingWindows`. On older systems, `CGWindowListCreateImage`
//! "below the overlay window" (looked up at runtime: newer systems may drop it).
//! OCR: `VNRecognizeTextRequest` with language correction off (it would "fix" keys).

use super::detect::{utf16_range, Detector};
use super::geom::{self, Rect, Tracker};
use super::{current_config, mac, update_status, DisplayBoxes};
use crate::mackit::CGRect;
use block::ConcreteBlock;
use objc::runtime::{Class, Object, BOOL, NO, YES};
use objc::{msg_send, sel, sel_impl};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGGetActiveDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(id: u32) -> CGRect;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayCopyDisplayMode(id: u32) -> *const c_void;
    fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: *const c_void) -> usize;
    fn CGDisplayModeRelease(mode: *const c_void);
    fn CGImageRetain(img: *const c_void) -> *const c_void;
    fn CGImageRelease(img: *mut c_void);
}

/// Longest side of the image fed to Vision. Retina 16" is 3456 px: no need to go beyond.
const MAX_SIDE: f64 = 3200.0;
const WAIT: Duration = Duration::from_secs(4);
const URL_SCREEN_RECORDING: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

// ------------------------------------------------------------ permission

pub fn screen_access_granted() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Shows the system prompt (first time only; afterwards the user must use Settings).
pub fn request_screen_access() -> bool {
    unsafe { CGRequestScreenCaptureAccess() }
}

pub fn open_screen_recording_settings() {
    let _ = std::process::Command::new("open").arg(URL_SCREEN_RECORDING).spawn();
}

// ------------------------------------------------------------ displays

struct Display {
    id: u32,
    /// CG global bounds (points, top-left origin).
    cg: Rect,
    /// Native pixel size of the current mode.
    pixels: (f64, f64),
}

fn rect_of(r: CGRect) -> Rect {
    Rect::new(r.origin.x, r.origin.y, r.size.width, r.size.height)
}

fn displays() -> Vec<Display> {
    unsafe {
        let mut ids = [0u32; 16];
        let mut n = 0u32;
        if CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut n) != 0 {
            return Vec::new();
        }
        ids[..n as usize]
            .iter()
            .map(|&id| {
                let cg = rect_of(CGDisplayBounds(id));
                let mode = CGDisplayCopyDisplayMode(id);
                let pixels = if mode.is_null() {
                    (cg.w * 2.0, cg.h * 2.0)
                } else {
                    let p = (CGDisplayModeGetPixelWidth(mode) as f64, CGDisplayModeGetPixelHeight(mode) as f64);
                    CGDisplayModeRelease(mode);
                    p
                };
                Display { id, cg, pixels }
            })
            .collect()
    }
}

// ------------------------------------------------------------ worker

/// Runs until `stop` is set. `gen` tags published frames so late ones are dropped.
pub fn run_worker(stop: Arc<AtomicBool>, gen: u64) {
    unsafe {
        // Utility QoS: yields to the zoom loop and the UI under load.
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    update_status(|s| {
        s.running = true;
        s.error = None;
    });
    let mut trackers: HashMap<u32, Tracker> = HashMap::new();
    let mut detector: Option<(Vec<String>, bool, Detector)> = None;

    while !stop.load(Ordering::SeqCst) {
        let started = Instant::now();
        let cfg = current_config();
        let interval = Duration::from_millis(cfg.interval() as u64);

        if !screen_access_granted() {
            update_status(|s| {
                s.boxes = 0;
                s.error = Some("Falta el permiso de Grabación de pantalla".into());
            });
            sleep_unless_stopped(&stop, Duration::from_millis(1000));
            continue;
        }

        // Rebuild the detector only when the patterns changed.
        if detector.as_ref().map_or(true, |(c, b, _)| *c != cfg.custom || *b != cfg.builtin) {
            detector = Some((cfg.custom.clone(), cfg.builtin, Detector::new(cfg.builtin, &cfg.custom)));
        }
        let det = &detector.as_ref().expect("just built").2;

        let list = displays();
        let primary_h = unsafe { rect_of(CGDisplayBounds(CGMainDisplayID())).h };
        let exclude = mac::window_numbers();
        let mut frames = Vec::with_capacity(list.len());
        let mut error: Option<String> = None;

        for d in &list {
            let frame = geom::display_cocoa_frame(d.cg, primary_h);
            let mut boxes = Vec::new();
            let mut failed = false;
            match objc::rc::autoreleasepool(|| scan(d, &exclude, cfg.accurate, det)) {
                Ok(norm) => {
                    for n in norm {
                        let cocoa = geom::vision_to_cocoa(n, d.cg, primary_h);
                        if let Some(r) = geom::pad_and_clamp(cocoa, cfg.padding as f64, frame) {
                            boxes.push(r);
                        }
                    }
                }
                Err(e) => {
                    failed = true;
                    error = Some(e);
                }
            }
            let tracker = trackers.entry(d.id).or_default();
            if failed {
                // A failed capture must not uncover secrets: keep what was drawn.
                boxes = tracker.update(&[], 255);
            } else {
                boxes = tracker.update(&boxes, Tracker::grace_for(cfg.interval()));
            }
            frames.push(DisplayBoxes { display: d.id, frame, boxes });
        }
        trackers.retain(|id, _| list.iter().any(|d| d.id == *id));

        if stop.load(Ordering::SeqCst) {
            break;
        }
        let total: usize = frames.iter().map(|f| f.boxes.len()).sum();
        update_status(|s| {
            s.last_ms = started.elapsed().as_millis() as u32;
            s.boxes = total;
            s.error = error;
        });
        mac::publish(gen, frames);

        // Fixed cadence, but always leave the machine a breather.
        let rest = interval.saturating_sub(started.elapsed()).max(Duration::from_millis(30));
        sleep_unless_stopped(&stop, rest);
    }
    update_status(|s| {
        s.running = false;
        s.boxes = 0;
    });
}

fn sleep_unless_stopped(stop: &AtomicBool, total: Duration) {
    let end = Instant::now() + total;
    while !stop.load(Ordering::SeqCst) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// Captures one display and returns the normalised Vision boxes of every secret.
fn scan(d: &Display, exclude: &[(u32, u32)], accurate: bool, det: &Detector) -> Result<Vec<Rect>, String> {
    let img = capture(d, exclude)?;
    let boxes = unsafe { recognize(img, accurate, det) };
    unsafe { CGImageRelease(img as *mut c_void) };
    boxes
}

// ------------------------------------------------------------ capture

/// A retained CGImage; the caller releases it.
fn capture(d: &Display, exclude: &[(u32, u32)]) -> Result<*const c_void, String> {
    let ids: Vec<u32> = exclude.iter().map(|(_, w)| *w).collect();
    match unsafe { capture_sck(d, &ids) } {
        Ok(img) => Ok(img),
        Err(SckError::Unavailable) => unsafe { capture_cg(d, exclude) },
        Err(SckError::Failed(e)) => Err(e),
    }
}

enum SckError {
    /// macOS older than 14: use the CoreGraphics path.
    Unavailable,
    Failed(String),
}

unsafe fn ns_to_string(ns: *mut Object) -> Option<String> {
    if ns.is_null() {
        return None;
    }
    let c: *const c_char = msg_send![ns, UTF8String];
    (!c.is_null()).then(|| CStr::from_ptr(c).to_string_lossy().into_owned())
}

unsafe fn error_text(err: *mut Object) -> String {
    if err.is_null() {
        return "sin detalle".into();
    }
    let d: *mut Object = msg_send![err, localizedDescription];
    ns_to_string(d).unwrap_or_else(|| "sin detalle".into())
}

unsafe fn capture_sck(d: &Display, exclude_ids: &[u32]) -> Result<*const c_void, SckError> {
    let (Some(content_cls), Some(mgr_cls), Some(filter_cls), Some(cfg_cls)) = (
        Class::get("SCShareableContent"),
        Class::get("SCScreenshotManager"),
        Class::get("SCContentFilter"),
        Class::get("SCStreamConfiguration"),
    ) else {
        return Err(SckError::Unavailable);
    };

    // 1. The shareable windows/displays (to find our overlay's SCWindow).
    let (tx, rx) = channel::<Result<usize, String>>();
    let blk = ConcreteBlock::new(move |content: *mut Object, err: *mut Object| {
        if content.is_null() {
            let _ = tx.send(Err(error_text(err)));
        } else {
            let _: *mut Object = msg_send![content, retain];
            let _ = tx.send(Ok(content as usize));
        }
    })
    .copy();
    let _: () = msg_send![
        content_cls,
        getShareableContentExcludingDesktopWindows: NO
        onScreenWindowsOnly: YES
        completionHandler: &*blk
    ];
    let content = match rx.recv_timeout(WAIT) {
        Ok(Ok(p)) => p as *mut Object,
        Ok(Err(e)) => return Err(SckError::Failed(format!("ScreenCaptureKit: {e}"))),
        Err(_) => return Err(SckError::Failed("ScreenCaptureKit no respondió".into())),
    };

    // 2. Filter: this display, minus our overlay windows.
    let displays: *mut Object = msg_send![content, displays];
    let windows: *mut Object = msg_send![content, windows];
    let n_disp: usize = msg_send![displays, count];
    let mut display: *mut Object = null_mut();
    for i in 0..n_disp {
        let o: *mut Object = msg_send![displays, objectAtIndex: i];
        let id: u32 = msg_send![o, displayID];
        if id == d.id {
            display = o;
            break;
        }
    }
    if display.is_null() {
        let _: () = msg_send![content, release];
        return Err(SckError::Failed("pantalla no disponible para captura".into()));
    }
    let excluded: *mut Object = msg_send![Class::get("NSMutableArray").expect("NSMutableArray"), array];
    let n_win: usize = msg_send![windows, count];
    for i in 0..n_win {
        let w: *mut Object = msg_send![windows, objectAtIndex: i];
        let wid: u32 = msg_send![w, windowID];
        if exclude_ids.contains(&wid) {
            let _: () = msg_send![excluded, addObject: w];
        }
    }
    let filter: *mut Object = msg_send![filter_cls, alloc];
    let filter: *mut Object = msg_send![filter, initWithDisplay: display excludingWindows: excluded];

    // 3. Configuration: native pixels (capped), no cursor.
    let scale = (MAX_SIDE / d.pixels.0.max(d.pixels.1)).min(1.0);
    let config: *mut Object = msg_send![cfg_cls, alloc];
    let config: *mut Object = msg_send![config, init];
    let _: () = msg_send![config, setWidth: (d.pixels.0 * scale).round() as usize];
    let _: () = msg_send![config, setHeight: (d.pixels.1 * scale).round() as usize];
    let _: () = msg_send![config, setShowsCursor: NO];

    // 4. The screenshot.
    let (tx, rx) = channel::<Result<usize, String>>();
    let blk = ConcreteBlock::new(move |image: *const c_void, err: *mut Object| {
        if image.is_null() {
            let _ = tx.send(Err(error_text(err)));
        } else {
            let kept = CGImageRetain(image);
            if tx.send(Ok(kept as usize)).is_err() {
                CGImageRelease(kept as *mut c_void); // we stopped waiting
            }
        }
    })
    .copy();
    let _: () = msg_send![
        mgr_cls,
        captureImageWithFilter: filter
        configuration: config
        completionHandler: &*blk
    ];
    let result = rx.recv_timeout(WAIT);
    let _: () = msg_send![filter, release];
    let _: () = msg_send![config, release];
    let _: () = msg_send![content, release];
    match result {
        Ok(Ok(p)) => Ok(p as *const c_void),
        Ok(Err(e)) => Err(SckError::Failed(format!("captura: {e}"))),
        Err(_) => Err(SckError::Failed("la captura no respondió".into())),
    }
}

/// macOS < 14. `CGWindowListCreateImage` is resolved at runtime because recent SDKs
/// mark it unavailable and a hard link would stop the whole app from launching if the
/// symbol ever disappears.
unsafe fn capture_cg(d: &Display, exclude: &[(u32, u32)]) -> Result<*const c_void, String> {
    type CreateImage = unsafe extern "C" fn(CGRect, u32, u32, u32) -> *const c_void;
    let sym = libc::dlsym(libc::RTLD_DEFAULT, c"CGWindowListCreateImage".as_ptr());
    if sym.is_null() {
        return Err("esta versión de macOS no permite capturar la pantalla (se requiere macOS 14+)".into());
    }
    let create: CreateImage = std::mem::transmute(sym);
    const ON_SCREEN_ONLY: u32 = 1 << 0;
    const BELOW_WINDOW: u32 = 1 << 1;
    // Everything under this display's overlay window = everything but the censor boxes.
    let (opts, below) = match exclude.iter().find(|(disp, _)| *disp == d.id) {
        Some((_, win)) => (BELOW_WINDOW, *win),
        None => (ON_SCREEN_ONLY, 0),
    };
    let r = CGRect::new(d.cg.x, d.cg.y, d.cg.w, d.cg.h);
    let img = create(r, opts, below, 0);
    if img.is_null() {
        Err("CGWindowListCreateImage devolvió una imagen vacía".into())
    } else {
        Ok(img)
    }
}

// ------------------------------------------------------------ Vision

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRange {
    location: usize,
    length: usize,
}

/// Normalised (bottom-left origin) boxes of every secret in `img`.
unsafe fn recognize(img: *const c_void, accurate: bool, det: &Detector) -> Result<Vec<Rect>, String> {
    let (Some(handler_cls), Some(req_cls), Some(dict_cls), Some(arr_cls)) = (
        Class::get("VNImageRequestHandler"),
        Class::get("VNRecognizeTextRequest"),
        Class::get("NSDictionary"),
        Class::get("NSArray"),
    ) else {
        return Err("Apple Vision no está disponible".into());
    };

    let opts: *mut Object = msg_send![dict_cls, dictionary];
    let handler: *mut Object = msg_send![handler_cls, alloc];
    let handler: *mut Object = msg_send![handler, initWithCGImage: img options: opts];
    let request: *mut Object = msg_send![req_cls, alloc];
    let request: *mut Object = msg_send![request, init];
    // VNRequestTextRecognitionLevelAccurate = 0, Fast = 1.
    let _: () = msg_send![request, setRecognitionLevel: if accurate { 0isize } else { 1isize }];
    // Correction would rewrite "sk-proj-0O1l" into words.
    let _: () = msg_send![request, setUsesLanguageCorrection: NO];

    let requests: *mut Object = msg_send![arr_cls, arrayWithObject: request];
    let mut err: *mut Object = null_mut();
    let ok: BOOL = msg_send![handler, performRequests: requests error: &mut err];
    let mut out = Vec::new();
    let mut failure = None;

    if ok == NO {
        failure = Some(format!("Vision: {}", error_text(err)));
    } else {
        let results: *mut Object = msg_send![request, results];
        let n: usize = if results.is_null() { 0 } else { msg_send![results, count] };
        for i in 0..n {
            let obs: *mut Object = msg_send![results, objectAtIndex: i];
            let cands: *mut Object = msg_send![obs, topCandidates: 1usize];
            let count: usize = msg_send![cands, count];
            if count == 0 {
                continue;
            }
            let cand: *mut Object = msg_send![cands, objectAtIndex: 0usize];
            let ns: *mut Object = msg_send![cand, string];
            let Some(text) = ns_to_string(ns) else { continue };
            let hits = det.find(&text);
            if hits.is_empty() {
                continue;
            }
            let chars: Vec<char> = text.chars().collect();
            for h in hits {
                let (location, length) = utf16_range(&chars, h.start, h.end);
                let mut e: *mut Object = null_mut();
                let sub: *mut Object =
                    msg_send![cand, boundingBoxForRange: NSRange { location, length } error: &mut e];
                // No per-range box: hide the whole recognised line rather than nothing.
                let bb: CGRect = if sub.is_null() { msg_send![obs, boundingBox] } else { msg_send![sub, boundingBox] };
                    if bb.size.width > 0.0 && bb.size.height > 0.0 {
                    out.push(Rect::new(bb.origin.x, bb.origin.y, bb.size.width, bb.size.height));
                }
            }
        }
    }
    let _: () = msg_send![request, release];
    let _: () = msg_send![handler, release];
    match failure {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mackit::{mono_font, ns_string, NSFontAttributeName};

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(cs: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            w: usize,
            h: usize,
            bpc: usize,
            bpr: usize,
            cs: *mut c_void,
            info: u32,
        ) -> *mut c_void;
        fn CGBitmapContextCreateImage(ctx: *mut c_void) -> *const c_void;
        fn CGContextSetRGBFillColor(ctx: *mut c_void, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(ctx: *mut c_void, rect: CGRect);
        fn CGContextSetTextPosition(ctx: *mut c_void, x: f64, y: f64);
        fn CGContextRelease(ctx: *mut c_void);
    }
    #[link(name = "CoreText", kind = "framework")]
    extern "C" {
        fn CTLineCreateWithAttributedString(s: *const Object) -> *const c_void;
        fn CTLineDraw(line: *const c_void, ctx: *mut c_void);
    }

    /// Black monospace `text` on white, 1600x240 px, text baseline at y=90 (from bottom).
    unsafe fn render(text: &str) -> *const c_void {
        let (w, h) = (1600usize, 240usize);
        let cs = CGColorSpaceCreateDeviceRGB();
        // premultiplied-first, 32-bit little endian: what AppKit uses.
        let ctx = CGBitmapContextCreate(null_mut(), w, h, 8, 0, cs, 2 | (2 << 12));
        CGColorSpaceRelease(cs);
        assert!(!ctx.is_null());
        CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
        CGContextFillRect(ctx, CGRect::new(0.0, 0.0, w as f64, h as f64));
        CGContextSetRGBFillColor(ctx, 0.0, 0.0, 0.0, 1.0);
        let attrs: *mut Object = msg_send![
            Class::get("NSDictionary").unwrap(),
            dictionaryWithObject: mono_font(44.0, 0.0) forKey: NSFontAttributeName
        ];
        let astr: *mut Object = msg_send![Class::get("NSAttributedString").unwrap(), alloc];
        let astr: *mut Object = msg_send![astr, initWithString: ns_string(text) attributes: attrs];
        let line = CTLineCreateWithAttributedString(astr);
        CGContextSetTextPosition(ctx, 20.0, 90.0);
        CTLineDraw(line, ctx);
        let img = CGBitmapContextCreateImage(ctx);
        CGContextRelease(ctx);
        img
    }

    /// End to end through Apple Vision: the glue (NSRange, boundingBoxForRange, struct
    /// returns) is the part unit tests of pure code cannot cover. Needs no permission.
    #[test]
    fn vision_finds_the_secret_and_boxes_only_it() {
        let text = "export OPENAI_API_KEY=sk-proj-AbCd1234EfGh5678IjKl9012 ok";
        let det = Detector::new(true, &[]);
        let boxes = objc::rc::autoreleasepool(|| unsafe {
            let img = render(text);
            assert!(!img.is_null());
            let r = recognize(img, true, &det);
            CGImageRelease(img as *mut c_void);
            r
        })
        .expect("Vision ran");
        assert_eq!(boxes.len(), 1, "one secret expected, got {boxes:?}");
        let b = boxes[0];
        // Vision snaps ranges to whitespace-delimited words, so the box starts at
        // "OPENAI_API_KEY=..." (char 7 of 57, x ~ 0.13) rather than at the line start
        // (0.008): "export" stays visible, the whole assignment is covered. That is
        // the conservative direction: it never leaves part of a secret uncovered.
        assert!(b.x > 0.05 && b.x < 0.39, "covers the key from its word start: {b:?}");
        assert!(b.x + b.w > 0.9 && b.x + b.w < 0.97, "stops before the trailing word: {b:?}");
        // Baseline 90 px from the bottom of 240 px (Vision origin: bottom-left).
        assert!(b.y > 0.25 && b.y < 0.5 && b.h < 0.3, "vertical placement: {b:?}");
    }

    /// Live check of the ScreenCaptureKit path. Needs Screen Recording permission for
    /// the process running the tests, so it is opt-in: `cargo test -- --ignored sck`.
    #[test]
    #[ignore]
    fn sck_captures_the_main_display() {
        assert!(screen_access_granted(), "grant Screen Recording to this terminal first");
        let d = displays().into_iter().next().expect("a display");
        let img = capture(&d, &[]).expect("capture");
        assert!(!img.is_null());
        unsafe { CGImageRelease(img as *mut c_void) };
    }
}
