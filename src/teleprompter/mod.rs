//! Private teleprompter: a floating panel you read while recording, excluded from
//! screen capture (`NSWindow.sharingType = None`) and that never takes keyboard focus.
//!
//! Scripts are Markdown with a few marks (`script.rs`, `rules.md`). The panel is a
//! WKWebView inside a non-activating NSPanel (`mac.rs`, `panel.html`).
//!
//! Hotkeys (swallowed, never reach the focused app or the keycast):
//! ⌃⌥Space play/pause · ⌃⌥↑/↓ speed · ⌃⌥→/← block · ⌃⌥C copy next command ·
//! ⌃⌥H cues · ⌃⌥N show/hide.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[cfg(target_os = "macos")]
mod mac;
pub mod follow;
pub mod script;
#[cfg(target_os = "macos")]
mod voice;

use crate::config::{AppConfig, SharedState, TeleprompterConfig};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const RULES: &str = include_str!("rules.md");
pub const SAMPLE_SCRIPT: &str = include_str!("sample.md");

/// Speed change per ⌃⌥↑ / ⌃⌥↓ press.
pub const WPM_STEP: f32 = 10.0;
pub const WPM_RANGE: (f32, f32) = (60.0, 300.0);
const MAX_RECENT: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Toggle,
    PlayPause,
    Faster,
    Slower,
    NextBlock,
    PrevBlock,
    CopyCommand,
    ToggleCues,
    /// Back to the default spot (top centre of the main screen).
    ResetPosition,
    /// Config or file changed: reload and redraw if visible.
    Refresh,
}

/// The rules text for another AI, with the sample as a full example.
pub fn rules_text() -> String {
    format!("{RULES}\n## Ejemplo completo\n\n````markdown\n{SAMPLE_SCRIPT}````\n")
}

// ------------------------------------------------------------------ shared state

static CONFIG: Mutex<Option<TeleprompterConfig>> = Mutex::new(None);
static SHARED: OnceLock<Arc<Mutex<SharedState>>> = OnceLock::new();
static EGUI_CTX: OnceLock<eframe::egui::Context> = OnceLock::new();
static OPEN_TAB: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<Status> =
    Mutex::new(Status { visible: false, playing: false, listening: false, block: 0, blocks: 0 });
static VOICE_NOTE: Mutex<String> = Mutex::new(String::new());

/// What the settings UI shows about the panel.
#[derive(Clone, Copy, Debug, Default)]
pub struct Status {
    pub visible: bool,
    pub playing: bool,
    /// Voice mode: the microphone is on.
    pub listening: bool,
    pub block: usize,
    pub blocks: usize,
}

pub fn init(state: Arc<Mutex<SharedState>>) {
    if let Ok(st) = state.lock() {
        set_config(&st.config.teleprompter);
    }
    let _ = SHARED.set(state);
}

/// Lets the panel's ⚙ button open the settings window.
pub fn set_egui_ctx(ctx: &eframe::egui::Context) {
    let _ = EGUI_CTX.set(ctx.clone());
}

pub fn set_config(cfg: &TeleprompterConfig) {
    if let Ok(mut c) = CONFIG.lock() {
        *c = Some(cfg.clone());
    }
}

pub(crate) fn current_config() -> TeleprompterConfig {
    CONFIG.lock().ok().and_then(|c| c.clone()).unwrap_or_default()
}

/// Applies `f` to the saved config (changes made from the panel or the hotkeys).
pub(crate) fn update_config(f: impl FnOnce(&mut TeleprompterConfig)) {
    match SHARED.get() {
        Some(shared) => {
            if let Ok(mut st) = shared.lock() {
                f(&mut st.config.teleprompter);
                st.config.save();
                set_config(&st.config.teleprompter);
            }
        }
        None => {
            let mut cfg = current_config();
            f(&mut cfg);
            set_config(&cfg);
        }
    }
    if let Some(ctx) = EGUI_CTX.get() {
        ctx.request_repaint();
    }
}

pub fn status() -> Status {
    STATUS.lock().map(|s| *s).unwrap_or_default()
}

pub(crate) fn publish_status(f: impl FnOnce(&mut Status)) {
    if let Ok(mut s) = STATUS.lock() {
        f(&mut s);
    }
    if let Some(ctx) = EGUI_CTX.get() {
        ctx.request_repaint();
    }
}

/// Last voice message ("Escuchando: …", missing permission…), for the settings UI.
pub fn voice_note() -> String {
    VOICE_NOTE.lock().map(|n| n.clone()).unwrap_or_default()
}

pub(crate) fn set_voice_note(note: &str) {
    if let Ok(mut n) = VOICE_NOTE.lock() {
        *n = note.to_string();
    }
    if let Some(ctx) = EGUI_CTX.get() {
        ctx.request_repaint();
    }
}

/// A microphone for the settings list.
#[derive(Debug, Clone, PartialEq)]
pub struct MicInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[cfg(target_os = "macos")]
pub fn list_mics() -> Vec<MicInfo> {
    voice::list_mics()
        .into_iter()
        .map(|m| MicInfo { id: m.id, name: m.name, is_default: m.is_default })
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub fn list_mics() -> Vec<MicInfo> {
    Vec::new()
}

/// True once after the panel asked to open the Teleprompter settings tab.
pub fn take_tab_request() -> bool {
    OPEN_TAB.swap(false, Ordering::Relaxed)
}

pub(crate) fn open_settings() {
    OPEN_TAB.store(true, Ordering::Relaxed);
    if let (Some(shared), Some(ctx)) = (SHARED.get(), EGUI_CTX.get()) {
        crate::ui::show_settings_window(shared, ctx);
    }
}

/// Switches to another script file and remembers it in the recent list.
pub fn open_file(path: &Path) {
    let p = path.to_string_lossy().into_owned();
    update_config(|c| {
        c.file = p.clone();
        push_recent(&mut c.recent, &p);
    });
    command(Cmd::Refresh);
}

fn push_recent(recent: &mut Vec<String>, p: &str) {
    recent.retain(|r| r != p);
    recent.insert(0, p.to_string());
    recent.truncate(MAX_RECENT);
}

pub fn is_script_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("md" | "markdown" | "txt")
    )
}

#[cfg(target_os = "macos")]
pub use mac::{command, pick_and_open, system_font_families};

#[cfg(not(target_os = "macos"))]
pub fn command(_cmd: Cmd) {}
#[cfg(not(target_os = "macos"))]
pub fn pick_and_open() {}
#[cfg(not(target_os = "macos"))]
pub fn system_font_families() -> Vec<String> {
    Vec::new()
}

// ------------------------------------------------------------------ files

fn config_dir() -> Option<PathBuf> {
    AppConfig::config_path().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

/// The script in use. Empty config = your old `notes.md` if it exists, otherwise
/// `guion.md`, created with a sample on first use.
pub fn resolve_path(cfg: &TeleprompterConfig) -> PathBuf {
    let custom = cfg.file.trim();
    if !custom.is_empty() {
        if let Some(rest) = custom.strip_prefix("~/") {
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home).join(rest);
            }
        }
        return PathBuf::from(custom);
    }
    let dir = config_dir().unwrap_or_else(|| PathBuf::from("."));
    let old_notes = dir.join("notes.md");
    if old_notes.exists() {
        return old_notes;
    }
    let path = dir.join("guion.md");
    if !path.exists() {
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(&path, SAMPLE_SCRIPT);
    }
    path
}

/// Where you were in a script, and its ticked checklist items.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub(crate) struct FileState {
    /// Index of the line element at the reading line, and how far through it.
    pub anchor: usize,
    pub frac: f64,
    pub checks: BTreeMap<String, bool>,
}

/// Panel position and per-script state (teleprompter_state.json).
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub(crate) struct SavedState {
    pub x: Option<f64>,
    pub top: Option<f64>,
    pub files: BTreeMap<String, FileState>,
}

/// The old notes panel's saved position (notes_state.json).
#[derive(Deserialize, Default)]
#[serde(default)]
struct OldNotesState {
    x: Option<f64>,
    top: Option<f64>,
}

impl SavedState {
    fn path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("teleprompter_state.json"))
    }

    pub fn load() -> Self {
        let dir = config_dir();
        Self::load_from(
            Self::path().and_then(|p| fs::read_to_string(p).ok()).as_deref(),
            dir.and_then(|d| fs::read_to_string(d.join("notes_state.json")).ok()).as_deref(),
        )
    }

    /// New state if present, else the old notes panel position.
    fn load_from(current: Option<&str>, old_notes: Option<&str>) -> Self {
        if let Some(s) = current.and_then(|s| serde_json::from_str(s).ok()) {
            return s;
        }
        let old: OldNotesState = old_notes.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        SavedState { x: old.x, top: old.top, files: BTreeMap::new() }
    }

    pub fn save(&self) {
        if let (Some(p), Ok(json)) = (Self::path(), serde_json::to_string_pretty(self)) {
            if let Some(dir) = p.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::write(p, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_notes_position_migrates() {
        let old = r#"{"file":"/x/notes.md","step":3,"x":120.5,"top":900.0}"#;
        let s = SavedState::load_from(None, Some(old));
        assert_eq!((s.x, s.top), (Some(120.5), Some(900.0)));
        assert!(s.files.is_empty());
        // Once the teleprompter saved its own state, the old file is ignored.
        let cur = r#"{"x":5.0,"top":6.0,"files":{"/a.md":{"anchor":4,"frac":0.5,"checks":{"A::x":true}}}}"#;
        let s = SavedState::load_from(Some(cur), Some(old));
        assert_eq!((s.x, s.top), (Some(5.0), Some(6.0)));
        assert_eq!(s.files["/a.md"].anchor, 4);
        assert_eq!(s.files["/a.md"].checks["A::x"], true);
    }

    #[test]
    fn recent_list_dedupes_and_caps() {
        let mut r = Vec::new();
        for i in 0..10 {
            push_recent(&mut r, &format!("/{i}.md"));
        }
        push_recent(&mut r, "/5.md");
        assert_eq!(r.len(), MAX_RECENT);
        assert_eq!(r[0], "/5.md");
        assert_eq!(r.iter().filter(|p| *p == "/5.md").count(), 1);
    }

    #[test]
    fn rules_include_the_example() {
        let r = rules_text();
        assert!(r.contains("## 🎥 Título"));
        assert!(r.contains("````markdown"));
        assert!(r.contains("cargo build --release"));
    }

    #[test]
    fn script_extensions() {
        assert!(is_script_file(Path::new("/a/guion.MD")));
        assert!(is_script_file(Path::new("b.markdown")));
        assert!(!is_script_file(Path::new("c.html")));
    }
}
