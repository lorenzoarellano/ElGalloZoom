//! Keycast: shows pressed shortcuts on screen while recording tutorials.
//!
//! - `theme`: the six predefined looks as plain data (shared by every platform).
//! - `mac`: AppKit / Core Animation renderer.
//!
//! The style (theme, size, position, animations) lives in `AppConfig::keycast_style`;
//! the settings UI pushes it here with `set_style` whenever it changes.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

pub mod theme;

#[cfg(target_os = "macos")]
mod mac;

use crate::config::{KeycastMode, KeycastStyle};
use std::sync::Mutex;

static STYLE: Mutex<Option<KeycastStyle>> = Mutex::new(None);

pub fn set_style(style: &KeycastStyle) {
    if let Ok(mut s) = STYLE.lock() {
        *s = Some(style.clone());
    }
}

pub(crate) fn current_style() -> KeycastStyle {
    STYLE
        .lock()
        .ok()
        .and_then(|s| s.clone())
        .unwrap_or_default()
}

/// A connected screen, as offered in the settings UI.
#[derive(Clone, Debug)]
pub struct ScreenInfo {
    pub key: String,
    pub width: f64,
    pub height: f64,
    pub is_main: bool,
}

#[cfg(target_os = "macos")]
pub use mac::{connected_screens, preview, submit};

#[cfg(not(target_os = "macos"))]
pub fn submit(_keycode: u16, _flags: u64, _mode: KeycastMode) {}

#[cfg(not(target_os = "macos"))]
pub fn preview(_screen_key: Option<String>, _replay: bool) {}

#[cfg(not(target_os = "macos"))]
pub fn connected_screens() -> Vec<ScreenInfo> {
    Vec::new()
}
