use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TriggerMode {
    CtrlAltWheel,
    AltWheel,
    Mouse4Wheel,
    Mouse5Wheel,
    F24ToggleAndWheel,
}

impl TriggerMode {
    pub fn label(&self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            TriggerMode::CtrlAltWheel => "Cmd/Ctrl + Option + Mouse Wheel",
            #[cfg(not(target_os = "macos"))]
            TriggerMode::CtrlAltWheel => "Ctrl + Alt + Mouse Wheel",

            #[cfg(target_os = "macos")]
            TriggerMode::AltWheel => "Option (Alt) + Mouse Wheel",
            #[cfg(not(target_os = "macos"))]
            TriggerMode::AltWheel => "Alt + Mouse Wheel",

            TriggerMode::Mouse4Wheel => "Mouse 4 (Back / XButton1) + Wheel",
            TriggerMode::Mouse5Wheel => "Mouse 5 (Forward / XButton2) + Wheel",
            TriggerMode::F24ToggleAndWheel => "F24 Hotkey Toggle / Hold + Wheel (Logi Options+)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeycastMode {
    /// Only combos with Cmd/Ctrl, plus Esc and F-keys. Safe for passwords.
    Shortcuts,
    /// Every key, plain typing accumulated as text.
    AllKeys,
}

/// Six predefined keycast looks, all built from The Capibara design system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeycastTheme {
    CapibaraGlass,
    Laguna,
    Aurora,
    Atardecer,
    Obsidiana,
    Keycap,
}

impl KeycastTheme {
    pub const ALL: [KeycastTheme; 6] = [
        KeycastTheme::CapibaraGlass,
        KeycastTheme::Laguna,
        KeycastTheme::Aurora,
        KeycastTheme::Atardecer,
        KeycastTheme::Obsidiana,
        KeycastTheme::Keycap,
    ];
}

/// Where on the screen the keycast is anchored (3×3 grid).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeycastAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl KeycastAnchor {
    /// Grid order: row by row, top to bottom.
    pub const ALL: [KeycastAnchor; 9] = [
        KeycastAnchor::TopLeft,
        KeycastAnchor::TopCenter,
        KeycastAnchor::TopRight,
        KeycastAnchor::MiddleLeft,
        KeycastAnchor::Center,
        KeycastAnchor::MiddleRight,
        KeycastAnchor::BottomLeft,
        KeycastAnchor::BottomCenter,
        KeycastAnchor::BottomRight,
    ];

    /// 0 = left, 1 = center, 2 = right.
    pub fn col(self) -> u8 {
        Self::ALL.iter().position(|a| *a == self).unwrap_or(7) as u8 % 3
    }

    /// 0 = top, 1 = middle, 2 = bottom.
    pub fn row(self) -> u8 {
        Self::ALL.iter().position(|a| *a == self).unwrap_or(7) as u8 / 3
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeycastEntrance {
    FadeRise,
    Scale,
    Slide,
    Fade,
}

impl KeycastEntrance {
    pub const ALL: [KeycastEntrance; 4] = [
        KeycastEntrance::FadeRise,
        KeycastEntrance::Scale,
        KeycastEntrance::Slide,
        KeycastEntrance::Fade,
    ];

    pub fn label(self) -> &'static str {
        match self {
            KeycastEntrance::FadeRise => "Fade + subida",
            KeycastEntrance::Scale => "Escala",
            KeycastEntrance::Slide => "Deslizar desde el borde",
            KeycastEntrance::Fade => "Solo fade",
        }
    }
}

/// Optional accent override (glow, counter, modifier marks). Brand colors only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeycastAccent {
    Theme,
    Teal,
    Mint,
    Crimson,
}

impl KeycastAccent {
    pub const ALL: [KeycastAccent; 4] = [
        KeycastAccent::Theme,
        KeycastAccent::Teal,
        KeycastAccent::Mint,
        KeycastAccent::Crimson,
    ];

    pub fn label(self) -> &'static str {
        match self {
            KeycastAccent::Theme => "Del tema",
            KeycastAccent::Teal => "Teal",
            KeycastAccent::Mint => "Mint",
            KeycastAccent::Crimson => "Crimson",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeycastScreenMode {
    /// Show on the screen under the mouse cursor.
    FollowCursor,
    /// Always show on `KeycastStyle::fixed_screen` (falls back to the cursor's screen).
    Fixed,
}

/// Position and size on one screen. Offsets are % of the screen's usable area,
/// so the same values look the same on a laptop, a 4K or an ultrawide.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeycastPlacement {
    pub anchor: KeycastAnchor,
    pub offset_x: f32, // % of width, + = right
    pub offset_y: f32, // % of height, + = up
    pub scale: f32,    // 0.6 .. 2.0
}

impl Default for KeycastPlacement {
    fn default() -> Self {
        Self {
            anchor: KeycastAnchor::BottomCenter,
            offset_x: 0.0,
            offset_y: 3.0,
            scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KeycastStyle {
    pub theme: KeycastTheme,
    pub accent: KeycastAccent,
    pub bg_opacity: f32, // 0.4 .. 1.0
    pub entrance: KeycastEntrance,
    pub stagger: bool,
    pub glow_breathing: bool,
    pub counter_pulse: bool,
    pub reduce_motion: bool,
    pub hold_secs: f32, // 0.8 .. 4.0
    pub screen_mode: KeycastScreenMode,
    pub fixed_screen: String,
    pub default_placement: KeycastPlacement,
    /// Per-screen overrides, keyed by the screen's name.
    pub per_screen: BTreeMap<String, KeycastPlacement>,
}

impl Default for KeycastStyle {
    fn default() -> Self {
        Self {
            theme: KeycastTheme::CapibaraGlass,
            accent: KeycastAccent::Theme,
            bg_opacity: 0.85,
            entrance: KeycastEntrance::FadeRise,
            stagger: true,
            glow_breathing: true,
            counter_pulse: true,
            reduce_motion: false,
            hold_secs: 1.6,
            screen_mode: KeycastScreenMode::FollowCursor,
            fixed_screen: String::new(),
            default_placement: KeycastPlacement::default(),
            per_screen: BTreeMap::new(),
        }
    }
}

impl KeycastStyle {
    pub fn placement_for(&self, screen_key: &str) -> KeycastPlacement {
        self.per_screen
            .get(screen_key)
            .copied()
            .unwrap_or(self.default_placement)
    }
}

/// Private notes panel (visible to you, excluded from screen recordings).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesConfig {
    pub enabled: bool,
    /// Markdown file; empty = notes.md next to config.json.
    pub file: String,
    pub font_size: f32, // 12 .. 32
    pub width: f32,     // 260 .. 720 points
    pub opacity: f32,   // 0.5 .. 1.0
    pub show_next: bool,
}

impl Default for NotesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            file: String::new(),
            font_size: 16.0,
            width: 380.0,
            opacity: 0.92,
            show_next: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimerFormat {
    /// 12:34 (minutes keep counting past 59)
    MinSec,
    /// 00:12:34
    HourMinSec,
    /// 12:34.5
    Tenths,
}

impl TimerFormat {
    pub const ALL: [TimerFormat; 3] = [TimerFormat::MinSec, TimerFormat::HourMinSec, TimerFormat::Tenths];

    pub fn label(self) -> &'static str {
        match self {
            TimerFormat::MinSec => "MM:SS",
            TimerFormat::HourMinSec => "HH:MM:SS",
            TimerFormat::Tenths => "MM:SS.d (décimas)",
        }
    }
}

/// On-screen stopwatch (captured by OBS, unlike the notes).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TimerConfig {
    /// Global hotkeys ⌃⌥S / ⌃⌥R / ⌃⌥L / ⌃⌥T.
    pub enabled: bool,
    pub label: String,
    pub format: TimerFormat,
    pub theme: KeycastTheme,
    pub accent: KeycastAccent,
    pub bg_opacity: f32,
    pub screen_mode: KeycastScreenMode,
    pub fixed_screen: String,
    pub default_placement: KeycastPlacement,
    pub per_screen: BTreeMap<String, KeycastPlacement>,
    /// Click-through: can't be dragged, never steals a click.
    pub locked: bool,
    /// Keep the display and Mac awake while the stopwatch runs.
    pub keep_awake: bool,
    pub show_last_lap: bool,
}

impl Default for TimerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            label: String::new(),
            format: TimerFormat::HourMinSec,
            theme: KeycastTheme::CapibaraGlass,
            accent: KeycastAccent::Theme,
            bg_opacity: 0.85,
            screen_mode: KeycastScreenMode::FollowCursor,
            fixed_screen: String::new(),
            default_placement: KeycastPlacement {
                anchor: KeycastAnchor::TopRight,
                offset_x: 0.0,
                offset_y: 0.0,
                scale: 1.0,
            },
            per_screen: BTreeMap::new(),
            locked: false,
            keep_awake: true,
            show_last_lap: true,
        }
    }
}

impl TimerConfig {
    pub fn placement_for(&self, screen_key: &str) -> KeycastPlacement {
        self.per_screen
            .get(screen_key)
            .copied()
            .unwrap_or(self.default_placement)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub zoom_step: f32,
    pub max_zoom: f32,
    pub smoothness: f32,
    pub spotlight_enabled: bool,
    pub spotlight_opacity: f32, // 0.0 to 0.85
    pub spotlight_radius: f32,  // pixels in screen space (e.g. 120.0 to 600.0)
    pub trigger_mode: TriggerMode,
    pub keycast_enabled: bool,
    pub keycast_mode: KeycastMode,
    pub keycast_style: KeycastStyle,
    pub notes: NotesConfig,
    pub timer: TimerConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            zoom_step: 0.35,
            max_zoom: 5.0,
            smoothness: 0.18,
            spotlight_enabled: true,
            spotlight_opacity: 0.55,
            spotlight_radius: 220.0,
            trigger_mode: TriggerMode::CtrlAltWheel,
            keycast_enabled: true,
            keycast_mode: KeycastMode::Shortcuts,
            keycast_style: KeycastStyle::default(),
            notes: NotesConfig::default(),
            timer: TimerConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> Option<PathBuf> {
        // Windows: %APPDATA%/SmoothZoom/config.json
        // macOS: ~/Library/Application Support/SmoothZoom/config.json
        ProjectDirs::from("", "", "SmoothZoom").map(|dirs| dirs.config_dir().join("config.json"))
    }

    pub fn load() -> Self {
        if let Some(path) = Self::config_path() {
            if let Ok(data) = fs::read_to_string(&path) {
                if let Ok(cfg) = serde_json::from_str::<AppConfig>(&data) {
                    return cfg;
                }
            }
        }
        let default_cfg = Self::default();
        default_cfg.save();
        default_cfg
    }

    pub fn save(&self) {
        if let Some(path) = Self::config_path() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(self) {
                let _ = fs::write(path, json);
            }
        }
    }
}

pub struct SharedState {
    pub config: AppConfig,
    pub target_zoom: f32,
    pub current_zoom: f32,
    pub zoom_enabled: bool,
    pub f24_toggled: bool,
    pub show_settings: bool,
    pub should_quit: bool,
}

impl SharedState {
    pub fn new(config: AppConfig) -> Self {
        Self {
            config,
            target_zoom: 1.0,
            current_zoom: 1.0,
            zoom_enabled: true,
            f24_toggled: false,
            show_settings: false,
            should_quit: false,
        }
    }
}
