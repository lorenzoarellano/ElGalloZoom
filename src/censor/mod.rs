//! Live secret censor for recordings and streams, 100% local.
//!
//! - `detect`: finds API keys / tokens / `.env` values (and the user's own patterns)
//!   in recognised text. Pure Rust.
//! - `geom`: Vision (bottom-left, normalised) -> screen coordinates, plus a small
//!   tracker that bridges missed OCR frames. Pure Rust.
//! - `mac`: click-through overlay windows (AppKit / Core Animation).
//! - `ocr`: background thread: ScreenCaptureKit capture that leaves the overlay out,
//!   then Apple Vision `VNRecognizeTextRequest`. Never touches the zoom or UI threads.
//!
//! ⌃⌥X toggles it. The overlay sits in a window that the OCR capture excludes, so OCR
//! always reads what is *under* the boxes (no flicker), while OBS records the boxes.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

pub mod detect;
pub mod geom;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod ocr;

use crate::config::{CensorConfig, SharedState};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// Flip `censor.active` (hotkey, tray).
    Toggle,
    /// Config changed or app launch: start / stop / restyle to match it.
    Refresh,
}

/// Boxes to draw on one display, already in Cocoa screen points.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DisplayBoxes {
    pub display: u32,
    /// The display's Cocoa frame (the overlay window covers exactly this).
    pub frame: geom::Rect,
    pub boxes: Vec<geom::Rect>,
}

/// What the settings tab shows about the worker.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub running: bool,
    /// Duration of the last full pass over all displays.
    pub last_ms: u32,
    /// Secrets currently hidden.
    pub boxes: usize,
    pub error: Option<String>,
}

static CONFIG: Mutex<Option<CensorConfig>> = Mutex::new(None);
static STATUS: Mutex<Status> = Mutex::new(Status { running: false, last_ms: 0, boxes: 0, error: None });
static SHARED: OnceLock<Arc<Mutex<SharedState>>> = OnceLock::new();

/// Gives the censor access to the app state (the hotkey saves `active`) and resumes it
/// if it was on when the app last closed.
pub fn init(state: Arc<Mutex<SharedState>>) {
    if let Ok(st) = state.lock() {
        set_config(&st.config.censor);
    }
    let _ = SHARED.set(state);
    command(Cmd::Refresh);
}

pub fn set_config(cfg: &CensorConfig) {
    if let Ok(mut c) = CONFIG.lock() {
        *c = Some(cfg.clone());
    }
}

pub(crate) fn current_config() -> CensorConfig {
    CONFIG.lock().ok().and_then(|c| c.clone()).unwrap_or_default()
}

pub fn status() -> Status {
    STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

pub(crate) fn update_status(f: impl FnOnce(&mut Status)) {
    if let Ok(mut s) = STATUS.lock() {
        f(&mut s);
    }
}

/// Flips `active`, persists it and applies it.
pub(crate) fn toggle() {
    if let Some(shared) = SHARED.get() {
        if let Ok(mut st) = shared.lock() {
            st.config.censor.active = !st.config.censor.active;
            st.config.save();
            set_config(&st.config.censor);
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::{command, shutdown};

#[cfg(not(target_os = "macos"))]
pub fn command(_cmd: Cmd) {}

#[cfg(not(target_os = "macos"))]
pub fn shutdown() {}

/// Screen Recording permission (needed to read the screen for OCR).
#[cfg(target_os = "macos")]
pub use ocr::{open_screen_recording_settings, request_screen_access, screen_access_granted};

#[cfg(not(target_os = "macos"))]
pub fn screen_access_granted() -> bool {
    false
}
#[cfg(not(target_os = "macos"))]
pub fn request_screen_access() -> bool {
    false
}
#[cfg(not(target_os = "macos"))]
pub fn open_screen_recording_settings() {}
