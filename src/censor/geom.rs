//! Coordinate mapping and temporal smoothing for the censor, kept free of any OS call
//! so it can be unit tested.
//!
//! Three spaces are involved:
//! - **Vision**: normalised 0..1 over the captured image, origin *bottom-left*.
//! - **CG global**: points, origin *top-left* of the primary display (what
//!   `CGDisplayBounds` and ScreenCaptureKit use).
//! - **Cocoa**: points, origin *bottom-left* of the primary display (what `NSWindow`
//!   and `NSScreen.frame` use). Secondary displays above/left of the primary get
//!   negative coordinates in both.
//!
//! Because Vision output is normalised, Retina / HiDPI scale never enters the maths:
//! a 2x capture and a 1x capture of the same display give the same point rectangles.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }

    pub fn area(&self) -> f64 {
        self.w.max(0.0) * self.h.max(0.0)
    }

    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// Intersection over union, 0 when disjoint.
    pub fn iou(&self, o: &Rect) -> f64 {
        let inter = self.intersect(o).map_or(0.0, |r| r.area());
        let union = self.area() + o.area() - inter;
        if union > 0.0 { inter / union } else { 0.0 }
    }

    /// Grown by `m` points on every side (the safety margin).
    pub fn inflate(&self, m: f64) -> Rect {
        Rect::new(self.x - m, self.y - m, self.w + 2.0 * m, self.h + 2.0 * m)
    }
}

/// Vision normalised rect -> CG global points, for the display whose CG bounds are `display`.
pub fn vision_to_cg(norm: Rect, display: Rect) -> Rect {
    Rect::new(
        display.x + norm.x * display.w,
        // Flip Y: Vision counts up from the bottom, CG counts down from the top.
        display.y + (1.0 - norm.y - norm.h) * display.h,
        norm.w * display.w,
        norm.h * display.h,
    )
}

/// CG global (top-left origin) -> Cocoa (bottom-left origin). `primary_height` is the
/// height in points of the primary display, whose top-left is the CG origin.
pub fn cg_to_cocoa(r: Rect, primary_height: f64) -> Rect {
    Rect::new(r.x, primary_height - (r.y + r.h), r.w, r.h)
}

/// The Cocoa frame of a display given its CG bounds.
pub fn display_cocoa_frame(display_cg: Rect, primary_height: f64) -> Rect {
    cg_to_cocoa(display_cg, primary_height)
}

/// Vision normalised rect -> Cocoa screen points, ready for an overlay window.
pub fn vision_to_cocoa(norm: Rect, display_cg: Rect, primary_height: f64) -> Rect {
    cg_to_cocoa(vision_to_cg(norm, display_cg), primary_height)
}

/// Adds the safety margin and keeps the box inside `bounds`. None if nothing is left.
pub fn pad_and_clamp(r: Rect, margin: f64, bounds: Rect) -> Option<Rect> {
    r.inflate(margin).intersect(&bounds)
}

/// Keeps a box for a few extra passes after OCR stops reporting it. Vision sometimes
/// misses a line for one frame; without this the secret would flash visible.
#[derive(Default)]
pub struct Tracker {
    held: Vec<(Rect, u8)>,
}

impl Tracker {
    /// Passes a box survives without being seen again, for the given scan interval.
    pub fn grace_for(interval_ms: u32) -> u8 {
        if interval_ms <= 300 { 2 } else { 1 }
    }

    /// Fresh detections plus any recently seen box that is still missing.
    pub fn update(&mut self, fresh: &[Rect], grace: u8) -> Vec<Rect> {
        let mut out: Vec<(Rect, u8)> = fresh.iter().map(|r| (*r, 0)).collect();
        for (r, missed) in &self.held {
            let seen_again = fresh.iter().any(|f| f.iou(r) > 0.3 || contains(f, r));
            if !seen_again && *missed < grace {
                out.push((*r, missed + 1));
            }
        }
        self.held = out.clone();
        out.into_iter().map(|(r, _)| r).collect()
    }
}

fn contains(outer: &Rect, inner: &Rect) -> bool {
    inner.intersect(outer).map_or(false, |i| i.area() >= inner.area() * 0.9)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Rect, b: Rect) {
        let d = |x: f64, y: f64| (x - y).abs() < 1e-9;
        assert!(d(a.x, b.x) && d(a.y, b.y) && d(a.w, b.w) && d(a.h, b.h), "{a:?} != {b:?}");
    }

    const PRIMARY: Rect = Rect::new(0.0, 0.0, 1440.0, 900.0);

    #[test]
    fn vision_bottom_left_origin_flips_to_top_left() {
        // A box in the bottom-left corner of the image is in the bottom-left of the
        // screen: large y in top-left coordinates.
        let r = vision_to_cg(Rect::new(0.0, 0.0, 0.1, 0.1), PRIMARY);
        close(r, Rect::new(0.0, 810.0, 144.0, 90.0));
        // Top-right corner of the image -> top-right of the screen, y near 0.
        let r = vision_to_cg(Rect::new(0.9, 0.9, 0.1, 0.1), PRIMARY);
        close(r, Rect::new(1296.0, 0.0, 144.0, 90.0));
    }

    #[test]
    fn whole_image_maps_to_whole_display() {
        close(vision_to_cg(Rect::new(0.0, 0.0, 1.0, 1.0), PRIMARY), PRIMARY);
    }

    #[test]
    fn cocoa_is_bottom_left_of_primary() {
        // Same two boxes straight to Cocoa: bottom-left box has y == 0.
        close(
            vision_to_cocoa(Rect::new(0.0, 0.0, 0.1, 0.1), PRIMARY, 900.0),
            Rect::new(0.0, 0.0, 144.0, 90.0),
        );
        close(
            vision_to_cocoa(Rect::new(0.9, 0.9, 0.1, 0.1), PRIMARY, 900.0),
            Rect::new(1296.0, 810.0, 144.0, 90.0),
        );
        // Vision and Cocoa agree on "up", so in this space the mapping is the identity
        // scaled to the display, with only the display offset applied.
        let n = Rect::new(0.25, 0.4, 0.3, 0.05);
        close(vision_to_cocoa(n, PRIMARY, 900.0), Rect::new(360.0, 360.0, 432.0, 45.0));
    }

    #[test]
    fn secondary_display_right_of_and_taller_than_primary() {
        // 1920x1080 monitor to the right, top-aligned with the primary in CG space.
        let ext = Rect::new(1440.0, 0.0, 1920.0, 1080.0);
        let frame = display_cocoa_frame(ext, 900.0);
        close(frame, Rect::new(1440.0, -180.0, 1920.0, 1080.0)); // sticks out below
        let r = vision_to_cocoa(Rect::new(0.0, 0.0, 0.1, 0.1), ext, 900.0);
        close(r, Rect::new(1440.0, -180.0, 192.0, 108.0)); // its bottom-left corner
        let top = vision_to_cocoa(Rect::new(0.0, 0.9, 0.1, 0.1), ext, 900.0);
        close(top, Rect::new(1440.0, 792.0, 192.0, 108.0));
        assert!((top.y + top.h - 900.0).abs() < 1e-9, "top edge must align with the primary's top");
    }

    #[test]
    fn secondary_display_above_primary_has_positive_cocoa_y() {
        // Monitor above the primary: CG y is negative, Cocoa y is above 900.
        let above = Rect::new(0.0, -1080.0, 1920.0, 1080.0);
        let frame = display_cocoa_frame(above, 900.0);
        close(frame, Rect::new(0.0, 900.0, 1920.0, 1080.0));
        let r = vision_to_cocoa(Rect::new(0.0, 0.0, 0.5, 0.5), above, 900.0);
        close(r, Rect::new(0.0, 900.0, 960.0, 540.0));
    }

    #[test]
    fn retina_scale_does_not_matter() {
        // The same on-screen box measured in a 1x and in a 2x capture (pixels, origin
        // bottom-left) normalises to the same Vision rect, so it maps to the same points.
        let norm_in = |scale: f64| {
            let (iw, ih) = (1440.0 * scale, 900.0 * scale);
            let px = Rect::new(177.12 * scale, 410.4 * scale, 288.0 * scale, 27.0 * scale);
            Rect::new(px.x / iw, px.y / ih, px.w / iw, px.h / ih)
        };
        let a = vision_to_cocoa(norm_in(1.0), PRIMARY, 900.0);
        let b = vision_to_cocoa(norm_in(2.0), PRIMARY, 900.0);
        close(a, b);
        close(a, Rect::new(177.12, 410.4, 288.0, 27.0));
    }

    #[test]
    fn padding_and_clamping() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        close(pad_and_clamp(Rect::new(10.0, 10.0, 20.0, 10.0), 4.0, bounds).unwrap(), Rect::new(6.0, 6.0, 28.0, 18.0));
        // Spilling over the edge is cut, not moved.
        close(pad_and_clamp(Rect::new(0.0, 90.0, 20.0, 10.0), 4.0, bounds).unwrap(), Rect::new(0.0, 86.0, 24.0, 14.0));
        assert!(pad_and_clamp(Rect::new(500.0, 500.0, 10.0, 10.0), 4.0, bounds).is_none());
    }

    #[test]
    fn iou_basics() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!((a.iou(&a) - 1.0).abs() < 1e-9);
        assert_eq!(a.iou(&Rect::new(20.0, 20.0, 5.0, 5.0)), 0.0);
        assert!((a.iou(&Rect::new(5.0, 0.0, 10.0, 10.0)) - 1.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn tracker_bridges_a_missed_frame_then_lets_go() {
        let mut t = Tracker::default();
        let a = Rect::new(10.0, 10.0, 100.0, 20.0);
        assert_eq!(t.update(&[a], 2), vec![a]);
        // OCR misses it twice: still covered.
        assert_eq!(t.update(&[], 2), vec![a]);
        assert_eq!(t.update(&[], 2), vec![a]);
        // Third miss: gone (the secret really left the screen).
        assert!(t.update(&[], 2).is_empty());
    }

    #[test]
    fn tracker_does_not_duplicate_a_moved_or_reseen_box() {
        let mut t = Tracker::default();
        let a = Rect::new(10.0, 10.0, 100.0, 20.0);
        t.update(&[a], 2);
        let jitter = Rect::new(11.0, 10.0, 100.0, 20.0);
        assert_eq!(t.update(&[jitter], 2), vec![jitter]);
        // A box that really moved far away is not "seen again": old one lingers briefly.
        let far = Rect::new(300.0, 300.0, 100.0, 20.0);
        assert_eq!(t.update(&[far], 2), vec![far, jitter]);
    }

    #[test]
    fn grace_depends_on_interval() {
        assert_eq!(Tracker::grace_for(150), 2);
        assert_eq!(Tracker::grace_for(250), 2);
        assert_eq!(Tracker::grace_for(1000), 1);
    }
}
