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

/// Reading-line look in the teleprompter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineStyle {
    /// Translucent band over the current line.
    Band,
    Solid,
    Dotted,
    Dashed,
    /// ▶ ◀ at the edges, nothing over the text.
    Arrows,
    /// Only the fade.
    None,
}

impl LineStyle {
    pub const ALL: [LineStyle; 6] = [
        LineStyle::Band,
        LineStyle::Solid,
        LineStyle::Dotted,
        LineStyle::Dashed,
        LineStyle::Arrows,
        LineStyle::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LineStyle::Band => "Banda translúcida",
            LineStyle::Solid => "Línea continua",
            LineStyle::Dotted => "Línea punteada",
            LineStyle::Dashed => "Línea de guiones",
            LineStyle::Arrows => "Flechas ▶ ◀",
            LineStyle::None => "Ninguna (solo desvanecido)",
        }
    }
}

/// How the teleprompter advances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrollMode {
    /// Constant speed in words per minute.
    Speed,
    /// Follows your voice (on-device speech recognition).
    Voice,
}

/// Languages offered for voice follow (on-device recognition must support them).
pub const VOICE_LOCALES: [(&str, &str); 6] = [
    ("es-MX", "Español (México)"),
    ("es-US", "Español (Estados Unidos)"),
    ("es-ES", "Español (España)"),
    ("es-419", "Español (Latinoamérica)"),
    ("en-US", "English (US)"),
    ("pt-BR", "Português (Brasil)"),
];

/// Which blocks of the script the teleprompter shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TpFilter {
    All,
    Cam,
    Screen,
    Shorts,
}

impl TpFilter {
    pub const ALL: [TpFilter; 4] = [TpFilter::All, TpFilter::Cam, TpFilter::Screen, TpFilter::Shorts];

    pub fn label(self) -> &'static str {
        match self {
            TpFilter::All => "Todo",
            TpFilter::Cam => "🎥 Cámara",
            TpFilter::Screen => "🖥 Pantalla",
            TpFilter::Shorts => "Shorts",
        }
    }
}

/// Teleprompter colors as "#RRGGBB" (used directly by the panel's CSS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TpPalette {
    pub bg: String,
    pub text: String,
    pub emphasis: String,
    pub pause: String,
    pub cam: String,
    pub screen: String,
    pub cue: String,
    pub code_bg: String,
    pub code_text: String,
    pub line: String,
}

impl Default for TpPalette {
    fn default() -> Self {
        Self::lectura()
    }
}

impl TpPalette {
    fn from(c: [&str; 10]) -> Self {
        let s = |i: usize| c[i].to_string();
        Self {
            bg: s(0),
            text: s(1),
            emphasis: s(2),
            pause: s(3),
            cam: s(4),
            screen: s(5),
            cue: s(6),
            code_bg: s(7),
            code_text: s(8),
            line: s(9),
        }
    }

    /// Default: warm off-white on very dark grey (no pure white on pure black, which
    /// causes halation), one accent per meaning, each also marked by a shape or icon.
    pub fn lectura() -> Self {
        Self::from([
            "#141414", "#EDE6D6", "#FFD866", "#F5A623", "#7BD88F", "#7AB8FF", "#FF7A6B", "#0B0B0B",
            "#B9F6CA", "#17BEBB",
        ])
    }

    pub fn clasico() -> Self {
        Self::from([
            "#000000", "#FFFFFF", "#FFE45C", "#FFB300", "#66BB6A", "#64B5F6", "#EF5350", "#111111",
            "#E0E0E0", "#FFFFFF",
        ])
    }

    pub fn alto_contraste() -> Self {
        Self::from([
            "#000000", "#FFFFFF", "#FFFF00", "#FF9F00", "#00FF7F", "#00D0FF", "#FF4D4D", "#000000",
            "#00FF7F", "#FFFF00",
        ])
    }

    pub fn presets() -> [(&'static str, TpPalette); 3] {
        [
            ("Lectura", Self::lectura()),
            ("Clásico blanco/negro", Self::clasico()),
            ("Alto contraste", Self::alto_contraste()),
        ]
    }
}

/// Private teleprompter (visible to you, excluded from screen recordings).
/// Replaces the old step notes: the `notes` key of older configs is read into it, keeping
/// enabled / file / opacity; sizes start from teleprompter defaults (different scale).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TeleprompterConfig {
    pub enabled: bool,
    /// Markdown script; empty = the default file next to config.json.
    pub file: String,
    /// Most recent first.
    pub recent: Vec<String>,

    /// Speed (words per minute) or voice follow.
    pub scroll_mode: ScrollMode,
    /// Microphone for voice follow (AVCaptureDevice uniqueID); empty = system default.
    pub mic: String,
    /// Recognition language, e.g. "es-MX".
    pub voice_locale: String,

    /// Auto-scroll speed in spoken words per minute.
    pub wpm: f32, // 60 .. 300
    /// 3-2-1 before scrolling starts.
    pub countdown: bool,

    pub font_px: f32, // 18 .. 110
    /// Empty = Atkinson Hyperlegible (bundled).
    pub font_family: String,
    pub line_height: f32, // 1.0 .. 2.4
    /// Maximum line length in characters.
    pub text_chars: f32, // 20 .. 80
    pub center_text: bool,

    pub line_style: LineStyle,
    /// Reading line height as a fraction of the panel (0.15 .. 0.7).
    pub line_pos: f32,
    pub line_thickness: f32, // 1 .. 10 px
    /// Opacity of the text away from the reading line (1.0 = no fade).
    pub dim: f32, // 0.15 .. 1.0

    pub colors: TpPalette,

    /// OBS / camera cues and checklists (⌃⌥H).
    pub show_cues: bool,
    pub show_progress: bool,
    pub show_block_time: bool,
    pub show_remaining: bool,
    pub filter: TpFilter,

    /// Background opacity of the panel.
    pub opacity: f32, // 0.3 .. 1.0
    pub panel_w: f32,
    pub panel_h: f32,
}

impl Default for TeleprompterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            file: String::new(),
            recent: Vec::new(),
            scroll_mode: ScrollMode::Speed,
            mic: String::new(),
            voice_locale: "es-MX".to_string(),
            wpm: 150.0,
            countdown: true,
            font_px: 34.0,
            font_family: String::new(),
            line_height: 1.45,
            text_chars: 40.0,
            center_text: false,
            line_style: LineStyle::Band,
            line_pos: 0.33,
            line_thickness: 3.0,
            dim: 0.35,
            colors: TpPalette::default(),
            show_cues: true,
            show_progress: true,
            show_block_time: true,
            show_remaining: true,
            filter: TpFilter::All,
            opacity: 0.92,
            panel_w: 680.0,
            panel_h: 380.0,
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

/// On-screen stopwatch (captured by OBS, unlike the teleprompter).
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

/// How a detected secret is hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CensorStyle {
    /// Opaque black box, optionally labelled "OCULTO".
    Solid,
    /// Live blur of what is underneath plus a dark Capibara tint.
    Blur,
}

impl CensorStyle {
    pub const ALL: [CensorStyle; 2] = [CensorStyle::Solid, CensorStyle::Blur];

    pub fn label(self) -> &'static str {
        match self {
            CensorStyle::Solid => "Caja negra sólida",
            CensorStyle::Blur => "Difuminado oscuro (Capibara)",
        }
    }
}

/// Live secret censor: OCR (Apple Vision, on-device) finds API keys on screen and a
/// click-through overlay hides them. Nothing leaves the machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CensorConfig {
    /// Censoring is running right now (toggled by the hotkey, tray or settings).
    pub active: bool,
    /// Global hotkey ⌃⌥X toggles `active`.
    pub hotkey_enabled: bool,
    /// Time between OCR passes, 150 ..= 1000 ms.
    pub interval_ms: u32,
    pub style: CensorStyle,
    /// Write "OCULTO" on solid boxes that are large enough.
    pub show_label: bool,
    /// Safety margin around each secret, in points.
    pub padding: f32, // 0 .. 16
    /// Vision "accurate" recognition (slower, better on tiny text).
    pub accurate: bool,
    /// Built-in patterns (Anthropic, OpenAI, GitHub, AWS, Stripe, Google, JWT, .env).
    pub builtin: bool,
    /// Extra words / patterns (`*` matches any run of characters), case-insensitive.
    pub custom: Vec<String>,
}

impl Default for CensorConfig {
    fn default() -> Self {
        Self {
            active: false,
            hotkey_enabled: true,
            interval_ms: 250,
            style: CensorStyle::Solid,
            show_label: true,
            padding: 4.0,
            accurate: false,
            builtin: true,
            custom: Vec::new(),
        }
    }
}

impl CensorConfig {
    pub const INTERVAL_RANGE: std::ops::RangeInclusive<u32> = 150..=1000;

    pub fn interval(&self) -> u32 {
        self.interval_ms.clamp(*Self::INTERVAL_RANGE.start(), *Self::INTERVAL_RANGE.end())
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
    #[serde(alias = "notes")]
    pub teleprompter: TeleprompterConfig,
    pub timer: TimerConfig,
    pub censor: CensorConfig,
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
            teleprompter: TeleprompterConfig::default(),
            timer: TimerConfig::default(),
            censor: CensorConfig::default(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_notes_settings_migrate_to_teleprompter() {
        let old = r#"{
            "zoom_step": 0.5,
            "notes": {
                "enabled": false,
                "file": "~/videos/ep12.md",
                "font_size": 16.0,
                "width": 380.0,
                "opacity": 0.7,
                "show_next": true
            }
        }"#;
        let cfg: AppConfig = serde_json::from_str(old).expect("old config still loads");
        let tp = &cfg.teleprompter;
        assert!(!tp.enabled);
        assert_eq!(tp.file, "~/videos/ep12.md");
        assert_eq!(tp.opacity, 0.7);
        // The other zoom settings survive too.
        assert_eq!(cfg.zoom_step, 0.5);
        // Note sizes used another scale: teleprompter defaults apply.
        let d = TeleprompterConfig::default();
        assert_eq!(tp.font_px, d.font_px);
        assert_eq!(tp.panel_w, d.panel_w);
        assert_eq!(tp.colors, TpPalette::lectura());
    }

    #[test]
    fn new_config_round_trips() {
        let mut cfg = AppConfig::default();
        cfg.teleprompter.line_style = LineStyle::Arrows;
        cfg.teleprompter.filter = TpFilter::Shorts;
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"teleprompter\""));
        assert!(json.contains("\"arrows\""));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.teleprompter.line_style, LineStyle::Arrows);
        assert_eq!(back.teleprompter.filter, TpFilter::Shorts);
    }

    #[test]
    fn config_without_censor_loads_with_defaults() {
        let cfg: AppConfig = serde_json::from_str(r#"{"zoom_step": 0.4}"#).unwrap();
        assert!(!cfg.censor.active);
        assert_eq!(cfg.censor.interval(), 250);
        let partial: AppConfig =
            serde_json::from_str(r#"{"censor": {"style": "blur", "interval_ms": 5}}"#).unwrap();
        assert_eq!(partial.censor.style, CensorStyle::Blur);
        assert_eq!(partial.censor.interval(), 150); // clamped
        assert!(partial.censor.hotkey_enabled);
    }
}
