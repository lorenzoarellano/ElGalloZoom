use crate::config::SharedState;
use crate::overlay::SpotlightOverlay;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

static MAG_INITIALIZED: AtomicBool = AtomicBool::new(false);

pub fn ensure_mag_initialized() {
    if !MAG_INITIALIZED.swap(true, Ordering::SeqCst) {
        platform_mag::init();
    }
}

pub fn cleanup_magnification() {
    if MAG_INITIALIZED.swap(false, Ordering::SeqCst) {
        platform_mag::cleanup(true);
    } else {
        platform_mag::cleanup(false);
    }
}

#[cfg(target_os = "macos")]
pub fn set_mac_spotlight(cx: f32, cy: f32, opacity: f32, radius: f32) {
    platform_mag::set_spotlight(cx, cy, opacity, radius);
}

pub fn spawn_zoom_thread(state: Arc<Mutex<SharedState>>) {
    thread::spawn(move || {
        ensure_mag_initialized();
        let mut overlay = SpotlightOverlay::new();
        let mut last_applied_zoom: f32 = 1.0;

        loop {
            let (
                should_quit,
                target_zoom,
                mut current_zoom,
                smoothness,
                max_zoom,
                spotlight_enabled,
                spotlight_opacity,
                spotlight_radius,
                zoom_enabled,
            ) = {
                match state.lock() {
                    Ok(st) => (
                        st.should_quit,
                        st.target_zoom,
                        st.current_zoom,
                        st.config.smoothness,
                        st.config.max_zoom,
                        st.config.spotlight_enabled,
                        st.config.spotlight_opacity,
                        st.config.spotlight_radius,
                        st.zoom_enabled,
                    ),
                    Err(_) => break,
                }
            };

            if should_quit {
                overlay.hide();
                cleanup_magnification();
                break;
            }

            let effective_target = if zoom_enabled {
                target_zoom.clamp(1.0, max_zoom)
            } else {
                1.0
            };

            // Linear interpolation (lerp) at ~120 FPS (8ms tick)
            let diff = effective_target - current_zoom;
            if diff.abs() > 0.0008 {
                current_zoom += diff * smoothness.clamp(0.02, 0.85);
            } else {
                current_zoom = effective_target;
            }

            if let Ok(mut st) = state.lock() {
                st.current_zoom = current_zoom;
            }

            let (cx, cy) = platform_mag::get_cursor_pos();

            if current_zoom > 1.001 {
                platform_mag::apply_transform(current_zoom, cx, cy);
                last_applied_zoom = current_zoom;
            } else if last_applied_zoom > 1.001 {
                platform_mag::apply_transform(1.0, 0.0, 0.0);
                last_applied_zoom = 1.0;
            }

            // Update Spotlight / Vignette overlay when zoom > 1.01
            if spotlight_enabled && current_zoom > 1.01 {
                let zoom_progress = ((current_zoom - 1.0) / 0.75).clamp(0.0, 1.0);
                let effective_opacity = (spotlight_opacity * zoom_progress).clamp(0.0, 0.85);
                overlay.update(cx as i32, cy as i32, effective_opacity, spotlight_radius);
            } else {
                overlay.hide();
            }

            thread::sleep(Duration::from_millis(8));
        }
    });
}

// ============================================================================
// WINDOWS ADAPTER (Win32 Magnification API)
// ============================================================================
#[cfg(target_os = "windows")]
mod platform_mag {
    use windows::core::{s, w};
    use windows::Win32::Foundation::{BOOL, POINT, TRUE};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::UI::Magnification::{
        MagInitialize, MagSetFullscreenTransform, MagUninitialize,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    type MagSetFullscreenUseBitmapSmoothingFn = unsafe extern "system" fn(BOOL) -> BOOL;

    unsafe fn enable_fullscreen_bitmap_smoothing() {
        if let Ok(hmod) = LoadLibraryW(w!("Magnification.dll")) {
            if let Some(proc) = GetProcAddress(hmod, s!("MagSetFullscreenUseBitmapSmoothing")) {
                let func: MagSetFullscreenUseBitmapSmoothingFn = std::mem::transmute(proc);
                let _ = func(TRUE);
            }
        }
    }

    pub fn init() {
        unsafe {
            let _ = MagInitialize();
            enable_fullscreen_bitmap_smoothing();
        }
    }

    pub fn cleanup(was_initialized: bool) {
        unsafe {
            if !was_initialized {
                let _ = MagInitialize();
            }
            let _ = MagSetFullscreenTransform(1.0, 0, 0);
            let _ = MagUninitialize();
        }
    }

    pub fn get_cursor_pos() -> (f32, f32) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        (pt.x as f32, pt.y as f32)
    }

    pub fn apply_transform(zoom: f32, cx: f32, cy: f32) {
        let offset_x = cx * (1.0 - (1.0 / zoom));
        let offset_y = cy * (1.0 - (1.0 / zoom));
        unsafe {
            let _ = MagSetFullscreenTransform(zoom, offset_x.round() as i32, offset_y.round() as i32);
        }
    }
}

// ============================================================================
// MACOS ADAPTER (Screen capture + magnified click-through NSWindow)
//
// The private CGSSetZoomParameters API is a silent no-op on modern macOS, so we
// capture the region around the cursor and draw it scaled into a borderless
// click-through window. The capture uses "everything below the magnifier
// window", which excludes the magnifier itself and the dim overlay above it.
// Requires the Screen Recording permission.
// ============================================================================
#[cfg(target_os = "macos")]
mod platform_mag {
    use objc::runtime::{Class, Object, NO, YES};
    use objc::{msg_send, sel, sel_impl};
    use std::ffi::c_void;
    use std::ptr::null;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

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

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: *const c_void) -> *mut c_void;
        fn CGEventGetLocation(event: *const c_void) -> CGPoint;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGGetDisplaysWithPoint(
            point: CGPoint,
            max_displays: u32,
            displays: *mut u32,
            matching_count: *mut u32,
        ) -> i32;
        fn CGWindowListCreateImage(
            rect: CGRect,
            list_option: u32,
            window_id: u32,
            image_option: u32,
        ) -> *mut c_void;
        fn CGImageRelease(image: *mut c_void);
        fn CGColorCreateGenericGray(gray: f64, alpha: f64) -> *mut c_void;
        fn CGColorRelease(color: *mut c_void);
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "QuartzCore", kind = "framework")]
    extern "C" {}

    extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: unsafe extern "C" fn(*mut c_void),
        );
    }

    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_BELOW_WINDOW: u32 = 1 << 2;
    // NSStatusWindowLevel; the dim overlay sits one level above (26).
    const MAGNIFIER_WINDOW_LEVEL: isize = 25;

    static MAG_WIN: AtomicUsize = AtomicUsize::new(0);
    static MAG_WIN_ID: AtomicU32 = AtomicU32::new(0);
    static SPOT_LAYER: AtomicUsize = AtomicUsize::new(0);
    // Spotlight params shared with the main-thread frame handler (f32 bits).
    static SPOT_OPACITY: AtomicU32 = AtomicU32::new(0);
    static SPOT_RADIUS: AtomicU32 = AtomicU32::new(0);
    static SPOT_X: AtomicU32 = AtomicU32::new(0);
    static SPOT_Y: AtomicU32 = AtomicU32::new(0);

    pub fn set_spotlight(cx: f32, cy: f32, opacity: f32, radius: f32) {
        SPOT_X.store(cx.to_bits(), Ordering::Relaxed);
        SPOT_Y.store(cy.to_bits(), Ordering::Relaxed);
        SPOT_RADIUS.store(radius.to_bits(), Ordering::Relaxed);
        SPOT_OPACITY.store(opacity.to_bits(), Ordering::Relaxed);
    }

    struct FrameCmd {
        image: *mut c_void, // CGImageRef (owned) or null to hide
        bounds: CGRect,     // bounds (CG global coords) of the display being magnified
    }

    /// Bounds (CG global coords, top-left origin) of the display under the given point.
    /// Falls back to the main display.
    fn display_bounds_at(x: f64, y: f64) -> CGRect {
        unsafe {
            let mut id: u32 = 0;
            let mut count: u32 = 0;
            let err = CGGetDisplaysWithPoint(CGPoint { x, y }, 1, &mut id, &mut count);
            if err != 0 || count == 0 {
                id = CGMainDisplayID();
            }
            CGDisplayBounds(id)
        }
    }

    /// Converts a CG global rect (top-left origin of primary display) into a Cocoa
    /// screen rect (bottom-left origin of primary display).
    fn cg_to_cocoa(r: CGRect) -> CGRect {
        let primary_h = unsafe { CGDisplayBounds(CGMainDisplayID()).size.height };
        CGRect {
            origin: CGPoint { x: r.origin.x, y: primary_h - (r.origin.y + r.size.height) },
            size: r.size,
        }
    }

    fn rects_differ(a: CGRect, b: CGRect) -> bool {
        (a.origin.x - b.origin.x).abs() > 0.5
            || (a.origin.y - b.origin.y).abs() > 0.5
            || (a.size.width - b.size.width).abs() > 0.5
            || (a.size.height - b.size.height).abs() > 0.5
    }

    unsafe extern "C" fn apply_on_main_thread(ctx: *mut c_void) {
        let cmd = Box::from_raw(ctx as *mut FrameCmd);
        let mut win = MAG_WIN.load(Ordering::SeqCst) as *mut Object;

        if cmd.image.is_null() {
            if !win.is_null() {
                let _: () = msg_send![win, orderOut: std::ptr::null_mut::<Object>()];
            }
            return;
        }

        let frame = cg_to_cocoa(cmd.bounds);

        if win.is_null() {
            if let Some(win_cls) = Class::get("NSWindow") {
                let alloc: *mut Object = msg_send![win_cls, alloc];
                let w: *mut Object = msg_send![
                    alloc,
                    initWithContentRect: frame
                    styleMask: 0usize
                    backing: 2usize
                    defer: NO
                ];
                if !w.is_null() {
                    let _: () = msg_send![w, setOpaque: YES];
                    let _: () = msg_send![w, setIgnoresMouseEvents: YES];
                    let _: () = msg_send![w, setReleasedWhenClosed: NO];
                    let _: () = msg_send![w, setLevel: MAGNIFIER_WINDOW_LEVEL];
                    // CanJoinAllSpaces | Stationary | IgnoresCycle
                    let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6);
                    let _: () = msg_send![w, setCollectionBehavior: behavior];
                    let view: *mut Object = msg_send![w, contentView];
                    let _: () = msg_send![view, setWantsLayer: YES];
                    let num: isize = msg_send![w, windowNumber];
                    MAG_WIN_ID.store(num as u32, Ordering::SeqCst);
                    MAG_WIN.store(w as usize, Ordering::SeqCst);
                    win = w;
                }
            }
        }

        if !win.is_null() {
            // Follow the cursor across displays: move the window onto the active screen.
            let cur: CGRect = msg_send![win, frame];
            if rects_differ(cur, frame) {
                let _: () = msg_send![win, setFrame: frame display: NO];
            }
            let view: *mut Object = msg_send![win, contentView];
            let layer: *mut Object = msg_send![view, layer];
            let tx = Class::get("CATransaction");
            if let Some(tx) = tx {
                let _: () = msg_send![tx, begin];
                let _: () = msg_send![tx, setDisableActions: YES];
            }
            let _: () = msg_send![layer, setContents: cmd.image as *mut Object];
            update_spotlight_layer(layer, cmd.bounds);
            if let Some(tx) = tx {
                let _: () = msg_send![tx, commit];
            }
            let _: () = msg_send![win, orderFrontRegardless];
        }

        CGImageRelease(cmd.image);
    }

    /// Radial gradient (clear at the cursor, dark outside) drawn above the magnified image.
    unsafe fn update_spotlight_layer(parent: *mut Object, bounds: CGRect) {
        let opacity = f32::from_bits(SPOT_OPACITY.load(Ordering::Relaxed)) as f64;
        let mut gl = SPOT_LAYER.load(Ordering::SeqCst) as *mut Object;

        if gl.is_null() {
            if opacity <= 0.001 {
                return;
            }
            let (Some(gcls), Some(str_cls)) = (Class::get("CAGradientLayer"), Class::get("NSString"))
            else {
                return;
            };
            let alloc: *mut Object = msg_send![gcls, alloc];
            gl = msg_send![alloc, init];
            if gl.is_null() {
                return;
            }
            let radial: *mut Object =
                msg_send![str_cls, stringWithUTF8String: b"radial\0".as_ptr()];
            let _: () = msg_send![gl, setType: radial];
            let _: () = msg_send![gl, setStartPoint: CGPoint { x: 0.5, y: 0.5 }];
            let _: () = msg_send![gl, setEndPoint: CGPoint { x: 1.0, y: 1.0 }];
            let _: () = msg_send![parent, addSublayer: gl];
            SPOT_LAYER.store(gl as usize, Ordering::SeqCst);
        }

        if opacity <= 0.001 {
            let _: () = msg_send![gl, setHidden: YES];
            return;
        }

        let (sw, sh) = (bounds.size.width, bounds.size.height);
        let cx = f32::from_bits(SPOT_X.load(Ordering::Relaxed)) as f64 - bounds.origin.x;
        let cy = f32::from_bits(SPOT_Y.load(Ordering::Relaxed)) as f64 - bounds.origin.y;
        let radius = (f32::from_bits(SPOT_RADIUS.load(Ordering::Relaxed)) as f64).max(20.0);

        // Layer is a square of side 2*diag centered on the cursor (Cocoa origin is bottom-left).
        let diag = (sw * sw + sh * sh).sqrt();
        let side = diag * 2.0;
        let frame = CGRect {
            origin: CGPoint { x: cx - diag, y: (sh - cy) - diag },
            size: CGSize { width: side, height: side },
        };
        let inner = (radius / diag).min(0.45);
        let outer = ((radius * 1.8) / diag).min(0.95).max(inner + 0.01);

        let (Some(arr_cls), Some(num_cls)) = (Class::get("NSArray"), Class::get("NSNumber")) else {
            return;
        };
        let clear = CGColorCreateGenericGray(0.0, 0.0);
        let dark = CGColorCreateGenericGray(0.0, opacity.clamp(0.0, 0.85));
        let colors_v = [clear as *mut Object, clear as *mut Object, dark as *mut Object, dark as *mut Object];
        let colors: *mut Object =
            msg_send![arr_cls, arrayWithObjects: colors_v.as_ptr() count: 4usize];
        let mut nums: [*mut Object; 4] = [std::ptr::null_mut(); 4];
        for (i, v) in [0.0f64, inner, outer, 1.0].iter().enumerate() {
            nums[i] = msg_send![num_cls, numberWithDouble: *v];
        }
        let locations: *mut Object =
            msg_send![arr_cls, arrayWithObjects: nums.as_ptr() count: 4usize];

        let _: () = msg_send![gl, setHidden: NO];
        let _: () = msg_send![gl, setFrame: frame];
        let _: () = msg_send![gl, setColors: colors];
        let _: () = msg_send![gl, setLocations: locations];
        CGColorRelease(clear);
        CGColorRelease(dark);
    }

    fn dispatch_frame(image: *mut c_void, bounds: CGRect) {
        let cmd = Box::new(FrameCmd { image, bounds });
        unsafe {
            dispatch_async_f(
                &_dispatch_main_q as *const c_void,
                Box::into_raw(cmd) as *mut c_void,
                apply_on_main_thread,
            );
        }
    }

    pub fn init() {
        unsafe {
            if !CGPreflightScreenCaptureAccess() {
                eprintln!(
                    "[ELGalloZoom] Screen Recording permission missing: enable it in System Settings -> Privacy & Security -> Screen & System Audio Recording, then restart the app"
                );
                let _ = CGRequestScreenCaptureAccess();
            }
        }
    }

    pub fn cleanup(_was_initialized: bool) {
        apply_transform(1.0, 0.0, 0.0);
    }

    pub fn get_cursor_pos() -> (f32, f32) {
        unsafe {
            let ev = CGEventCreate(null());
            if ev.is_null() {
                return (0.0, 0.0);
            }
            let pt = CGEventGetLocation(ev);
            CFRelease(ev);
            (pt.x as f32, pt.y as f32)
        }
    }

    pub fn apply_transform(zoom: f32, cx: f32, cy: f32) {
        if zoom <= 1.001 {
            dispatch_frame(std::ptr::null_mut(), CGRect::default());
            return;
        }
        unsafe {
            // Magnify the display the cursor is on, not always the built-in one.
            let bounds = display_bounds_at(cx as f64, cy as f64);
            let z = zoom as f64;
            // Offset relative to that display's origin.
            let local_x = cx as f64 - bounds.origin.x;
            let local_y = cy as f64 - bounds.origin.y;
            let offset_x = local_x * (1.0 - 1.0 / z);
            let offset_y = local_y * (1.0 - 1.0 / z);
            let rect = CGRect {
                origin: CGPoint {
                    x: bounds.origin.x + offset_x,
                    y: bounds.origin.y + offset_y,
                },
                size: CGSize {
                    width: bounds.size.width / z,
                    height: bounds.size.height / z,
                },
            };
            let win_id = MAG_WIN_ID.load(Ordering::SeqCst);
            let (option, id) = if win_id != 0 {
                (K_CG_WINDOW_LIST_OPTION_ON_SCREEN_BELOW_WINDOW, win_id)
            } else {
                (K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY, 0)
            };
            let image = CGWindowListCreateImage(rect, option, id, 0);
            if !image.is_null() {
                dispatch_frame(image, bounds);
            }
        }
    }
}
