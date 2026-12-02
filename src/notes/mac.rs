//! macOS notes panel: borderless NSWindow excluded from capture, with a wrapping
//! NSTextField showing the current step as an attributed string (Capibara styling).
//! All work happens on the main queue; `command` can be called from any thread.

use super::{current_config, inline_spans, parse_steps, publish_status, resolve_path, Cmd, SavedState, Span, Step};
use crate::config::NotesConfig;
use objc::runtime::{Class, Object, NO, YES};
use objc::{msg_send, sel, sel_impl};
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::time::SystemTime;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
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
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> *mut c_void;
    fn CGColorRelease(color: *mut c_void);
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    static NSFontAttributeName: *mut Object;
    static NSForegroundColorAttributeName: *mut Object;
    static NSParagraphStyleAttributeName: *mut Object;
}

extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
}

const NS_WINDOW_SHARING_NONE: usize = 0;
// NSFloatingWindowLevel: above normal apps, below the keycast/magnifier overlays.
const NOTES_LEVEL: isize = 3;
const PAD: f64 = 20.0;
const RADIUS: f64 = 20.0;
const EDGE: f64 = 24.0;

type Rgb = (u8, u8, u8);
const TEAL: Rgb = (23, 190, 187);
const MINT: Rgb = (212, 244, 221);
const HEADING: Rgb = (240, 240, 240);
const BODY: Rgb = (224, 224, 224);
const MUTED: Rgb = (136, 136, 136);

struct State {
    win: *mut Object,
    field: *mut Object,
    steps: Vec<Step>,
    idx: usize,
    path: Option<PathBuf>,
    mtime: Option<SystemTime>,
    saved: Option<SavedState>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        win: null_mut(),
        field: null_mut(),
        steps: Vec::new(),
        idx: 0,
        path: None,
        mtime: None,
        saved: None,
    });
}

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

impl State {
    fn visible(&self) -> bool {
        if self.win.is_null() {
            return false;
        }
        unsafe { msg_send![self.win, isVisible] }
    }

    fn handle(&mut self, cmd: Cmd) {
        let cfg = current_config();
        self.reload(&cfg);
        let visible = self.visible();
        let last = self.steps.len().saturating_sub(1);
        match cmd {
            Cmd::Toggle if visible => {
                self.persist();
                unsafe {
                    let _: () = msg_send![self.win, orderOut: null_mut::<Object>()];
                }
            }
            Cmd::Toggle => self.show(&cfg),
            // While hidden, the first press just brings the panel back.
            Cmd::Next | Cmd::Prev if !visible => self.show(&cfg),
            Cmd::Next => {
                self.idx = (self.idx + 1).min(last);
                self.show(&cfg);
            }
            Cmd::Prev => {
                self.idx = self.idx.saturating_sub(1);
                self.show(&cfg);
            }
            Cmd::Refresh if visible => self.show(&cfg),
            Cmd::Refresh => {}
        }
        if matches!(cmd, Cmd::Next | Cmd::Prev) {
            self.persist();
        }
        publish_status(self.visible(), self.idx, self.steps.len());
    }

    /// Re-reads the notes file when it changed (path or modification time).
    fn reload(&mut self, cfg: &NotesConfig) {
        let path = resolve_path(cfg);
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let same_file = self.path.as_ref() == Some(&path);
        if same_file && mtime == self.mtime && self.saved.is_some() {
            return;
        }
        let saved = self.saved.get_or_insert_with(SavedState::load);
        if !same_file {
            // Resume where you left off if this is the file from last time.
            self.idx = if saved.file == path.to_string_lossy() { saved.step } else { 0 };
        }
        self.steps = std::fs::read_to_string(&path)
            .map(|t| parse_steps(&t))
            .unwrap_or_default();
        self.idx = self.idx.min(self.steps.len().saturating_sub(1));
        self.path = Some(path);
        self.mtime = mtime;
    }

    fn persist(&mut self) {
        let frame = (!self.win.is_null()).then(|| unsafe {
            let f: CGRect = msg_send![self.win, frame];
            f
        });
        let path = self.path.as_ref().map(|p| p.to_string_lossy().into_owned());
        let saved = self.saved.get_or_insert_with(SavedState::load);
        saved.file = path.unwrap_or_default();
        saved.step = self.idx;
        if let Some(f) = frame {
            saved.x = Some(f.origin.x);
            saved.top = Some(f.origin.y + f.size.height);
        }
        saved.save();
    }

    fn show(&mut self, cfg: &NotesConfig) {
        unsafe {
            if !self.ensure_window() {
                return;
            }
            let was_visible = self.visible();
            let width = (cfg.width as f64).clamp(240.0, 900.0);
            let attr = build_text(&self.steps, self.idx, cfg);
            let _: () = msg_send![self.field, setAttributedStringValue: attr];
            let _: () = msg_send![self.field, setPreferredMaxLayoutWidth: width - 2.0 * PAD];
            let fit: CGSize = msg_send![self.field, fittingSize];

            let screens = screen_frames();
            let (x, top) = if was_visible {
                let f: CGRect = msg_send![self.win, frame];
                (f.origin.x, f.origin.y + f.size.height)
            } else {
                self.initial_corner(width, &screens)
            };
            let max_h = screens
                .iter()
                .find(|(f, _)| f.contains(CGPoint { x: x + 10.0, y: top - 10.0 }))
                .map_or(800.0, |(_, vf)| vf.size.height * 0.85);
            let h = (fit.height + 2.0 * PAD).ceil().min(max_h);

            let frame = CGRect::new(x, top - h, width, h);
            let _: () = msg_send![self.win, setFrame: frame display: YES];
            let _: () = msg_send![
                self.field,
                setFrame: CGRect::new(PAD, PAD, width - 2.0 * PAD, h - 2.0 * PAD)
            ];

            let view: *mut Object = msg_send![self.win, contentView];
            let root: *mut Object = msg_send![view, layer];
            if !root.is_null() {
                let bg = CGColorCreateSRGB(10.0 / 255.0, 10.0 / 255.0, 10.0 / 255.0, (cfg.opacity as f64).clamp(0.4, 1.0));
                let _: () = msg_send![root, setBackgroundColor: bg];
                CGColorRelease(bg);
            }
            let _: () = msg_send![self.win, invalidateShadow];
            let _: () = msg_send![self.win, orderFrontRegardless];
        }
    }

    /// Saved position if it is still on a connected screen, else top-right of the main screen.
    fn initial_corner(&mut self, width: f64, screens: &[(CGRect, CGRect)]) -> (f64, f64) {
        let saved = self.saved.get_or_insert_with(SavedState::load);
        if let (Some(x), Some(top)) = (saved.x, saved.top) {
            if screens
                .iter()
                .any(|(f, _)| f.contains(CGPoint { x: x + 10.0, y: top - 10.0 }))
            {
                return (x, top);
            }
        }
        match screens.first() {
            Some((_, vf)) => (
                vf.origin.x + vf.size.width - width - EDGE,
                vf.origin.y + vf.size.height - EDGE,
            ),
            None => (100.0, 800.0),
        }
    }

    unsafe fn ensure_window(&mut self) -> bool {
        if !self.win.is_null() {
            return true;
        }
        let (Some(win_cls), Some(color_cls), Some(field_cls)) =
            (Class::get("NSWindow"), Class::get("NSColor"), Class::get("NSTextField"))
        else {
            return false;
        };
        let alloc: *mut Object = msg_send![win_cls, alloc];
        let w: *mut Object = msg_send![
            alloc,
            initWithContentRect: CGRect::new(100.0, 100.0, 380.0, 200.0)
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
        let _: () = msg_send![w, setHasShadow: YES];
        let _: () = msg_send![w, setReleasedWhenClosed: NO];
        let _: () = msg_send![w, setMovableByWindowBackground: YES];
        let _: () = msg_send![w, setLevel: NOTES_LEVEL];
        // CanJoinAllSpaces | IgnoresCycle | FullScreenAuxiliary
        let behavior: usize = (1 << 0) | (1 << 6) | (1 << 8);
        let _: () = msg_send![w, setCollectionBehavior: behavior];
        // The whole point: OBS / screen recorders don't capture this window.
        let _: () = msg_send![w, setSharingType: NS_WINDOW_SHARING_NONE];

        let view: *mut Object = msg_send![w, contentView];
        let _: () = msg_send![view, setWantsLayer: YES];
        let root: *mut Object = msg_send![view, layer];
        if !root.is_null() {
            // Capibara glass card: near-black fill, teal hairline, radius 20.
            let _: () = msg_send![root, setCornerRadius: RADIUS];
            let _: () = msg_send![root, setMasksToBounds: YES];
            let border = CGColorCreateSRGB(23.0 / 255.0, 190.0 / 255.0, 187.0 / 255.0, 0.45);
            let _: () = msg_send![root, setBorderColor: border];
            CGColorRelease(border);
            let _: () = msg_send![root, setBorderWidth: 1.0f64];
        }

        let field: *mut Object = msg_send![field_cls, labelWithString: ns_string("")];
        let _: () = msg_send![field, setEditable: NO];
        let _: () = msg_send![field, setSelectable: NO];
        let _: () = msg_send![field, setDrawsBackground: NO];
        let _: () = msg_send![field, setBezeled: NO];
        let _: () = msg_send![field, setUsesSingleLineMode: NO];
        let _: () = msg_send![field, setMaximumNumberOfLines: 0isize];
        let _: () = msg_send![field, setLineBreakMode: 0usize]; // NSLineBreakByWordWrapping
        let cell: *mut Object = msg_send![field, cell];
        let _: () = msg_send![cell, setWraps: YES];
        let _: () = msg_send![view, addSubview: field];

        self.win = w;
        self.field = field;
        true
    }
}

// ------------------------------------------------------------ text

/// Builds the panel text: step counter, title, body (bullets, `code`, **bold**), next step.
unsafe fn build_text(steps: &[Step], idx: usize, cfg: &NotesConfig) -> *mut Object {
    let s = (cfg.font_size as f64).clamp(10.0, 40.0);
    let out = new_attr();
    let para = paragraph(s * 0.25, s * 0.35);

    let Some(step) = steps.get(idx) else {
        append(out, "Sin notas todavía.\n", brand_font(s * 1.1, true), HEADING, para);
        append(
            out,
            "Escríbelas en EGZ → Notas, o edita el archivo Markdown.",
            brand_font(s * 0.9, false),
            MUTED,
            para,
        );
        return out;
    };

    let counter = format!("PASO {} / {}\n", idx + 1, steps.len());
    append(out, &counter, mono_font(s * 0.7, 0.3), TEAL, paragraph(0.0, s * 0.35));

    if !step.title.is_empty() {
        append(out, &step.title, brand_font(s * 1.3, true), HEADING, paragraph(0.0, s * 0.55));
        if !step.body.is_empty() {
            append(out, "\n", brand_font(s * 0.6, false), BODY, para);
        }
    }

    let body_font = brand_font(s, false);
    let bold_font = brand_font(s, true);
    let code_font = mono_font(s * 0.92, 0.0);
    for (i, raw) in step.body.iter().enumerate() {
        let trimmed = raw.trim_start();
        let (bullet, text) = match trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            Some(rest) => (true, rest),
            None => (false, raw.as_str()),
        };
        if bullet {
            append(out, "•  ", body_font, TEAL, para);
        }
        for span in inline_spans(text) {
            match span {
                Span::Text(t) => append(out, t, body_font, BODY, para),
                Span::Bold(t) => append(out, t, bold_font, HEADING, para),
                Span::Code(t) => append(out, t, code_font, MINT, para),
            }
        }
        if i + 1 < step.body.len() {
            append(out, "\n", body_font, BODY, para);
        }
    }

    if cfg.show_next {
        if let Some(next) = steps.get(idx + 1) {
            let label = if next.title.is_empty() {
                next.body.iter().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default()
            } else {
                next.title.clone()
            };
            append(out, "\n\n", body_font, BODY, para);
            append(out, &format!("Siguiente → {label}"), brand_font(s * 0.82, false), MUTED, para);
        }
    }
    out
}

unsafe fn new_attr() -> *mut Object {
    let cls = Class::get("NSMutableAttributedString").expect("NSMutableAttributedString");
    let obj: *mut Object = msg_send![cls, alloc];
    let obj: *mut Object = msg_send![obj, init];
    msg_send![obj, autorelease]
}

unsafe fn append(out: *mut Object, text: &str, font: *mut Object, rgb: Rgb, para: *mut Object) {
    let (Some(dict_cls), Some(attr_cls)) = (Class::get("NSDictionary"), Class::get("NSAttributedString"))
    else {
        return;
    };
    let objects = [font, ns_color(rgb), para];
    let keys = [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName];
    let attrs: *mut Object = msg_send![
        dict_cls,
        dictionaryWithObjects: objects.as_ptr()
        forKeys: keys.as_ptr()
        count: 3usize
    ];
    let piece: *mut Object = msg_send![attr_cls, alloc];
    let piece: *mut Object = msg_send![piece, initWithString: ns_string(text) attributes: attrs];
    let _: () = msg_send![out, appendAttributedString: piece];
    let _: () = msg_send![piece, release];
}

unsafe fn paragraph(line_spacing: f64, after: f64) -> *mut Object {
    let cls = Class::get("NSMutableParagraphStyle").expect("NSMutableParagraphStyle");
    let p: *mut Object = msg_send![cls, new];
    let _: () = msg_send![p, setLineSpacing: line_spacing];
    let _: () = msg_send![p, setParagraphSpacing: after];
    msg_send![p, autorelease]
}

unsafe fn ns_color(rgb: Rgb) -> *mut Object {
    let cls = Class::get("NSColor").expect("NSColor");
    msg_send![
        cls,
        colorWithSRGBRed: rgb.0 as f64 / 255.0
        green: rgb.1 as f64 / 255.0
        blue: rgb.2 as f64 / 255.0
        alpha: 1.0f64
    ]
}

/// Open Sans (brand font) if installed, otherwise the system font.
unsafe fn brand_font(size: f64, bold: bool) -> *mut Object {
    let cls = Class::get("NSFont").expect("NSFont");
    let names: &[&str] = if bold {
        &["OpenSans-SemiBold", "OpenSans-Semibold", "OpenSans-Bold"]
    } else {
        &["OpenSans-Regular", "OpenSans"]
    };
    for name in names {
        let f: *mut Object = msg_send![cls, fontWithName: ns_string(name) size: size];
        if !f.is_null() {
            return f;
        }
    }
    let weight = if bold { 0.3f64 } else { 0.0f64 };
    msg_send![cls, systemFontOfSize: size weight: weight]
}

unsafe fn mono_font(size: f64, weight: f64) -> *mut Object {
    let cls = Class::get("NSFont").expect("NSFont");
    msg_send![cls, monospacedSystemFontOfSize: size weight: weight]
}

unsafe fn ns_string(s: &str) -> *mut Object {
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

/// (frame, visibleFrame) of every screen; the first one is the main screen.
unsafe fn screen_frames() -> Vec<(CGRect, CGRect)> {
    let Some(cls) = Class::get("NSScreen") else {
        return Vec::new();
    };
    let arr: *mut Object = msg_send![cls, screens];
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
