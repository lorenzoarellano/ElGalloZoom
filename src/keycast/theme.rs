//! The six keycast themes, as plain data so every platform renders the same look.
//! All of them follow The Capibara design system: dark only, near-black fills,
//! color only as gradient borders, glows and small accents.

use crate::config::{KeycastAccent, KeycastTheme};

pub type Rgb = (u8, u8, u8);

pub const TEAL: Rgb = (23, 190, 187);
pub const TEAL_BASE: Rgb = (14, 124, 123);
pub const MINT: Rgb = (212, 244, 221);
pub const PLUM: Rgb = (75, 29, 63);
pub const CRIMSON: Rgb = (214, 34, 70);
pub const BLACK: Rgb = (0, 0, 0);
pub const TEXT: Rgb = (240, 240, 240);
pub const BODY: Rgb = (224, 224, 224);
pub const MUTED: Rgb = (136, 136, 136);
pub const BORDER: Rgb = (34, 34, 34);

#[derive(Clone, Copy)]
pub struct Glow {
    pub color: Rgb,
    pub opacity: f32,
    pub radius: f64,
    pub offset_y: f64,
}

pub struct ThemeSpec {
    pub name: &'static str,
    pub blurb: &'static str,
    /// Draw the glass pill behind the keys (false = Keycap: loose keys only).
    pub pill: bool,
    pub fill: Rgb,
    pub border: &'static [Rgb],
    pub border_locs: &'static [f64],
    pub border_opacity: f32,
    pub border_width: f64,
    /// Conic gradient (rainbow ring) instead of a linear diagonal.
    pub border_conic: bool,
    pub border_rotates: bool,
    pub sheen: f32,
    pub glow: Option<Glow>,
    pub glow2: Option<Glow>,
    pub chip_fill: (Rgb, f64),
    pub chip_border: Option<(Rgb, f64)>,
    pub text: Rgb,
    pub typed_text: Rgb,
    pub counter: Rgb,
    pub mono_keys: bool,
    /// Physical-key look: gradient keycaps with a darker base.
    pub keycap: bool,
    /// Small underline under ⌃ ⌥ ⇧ ⌘.
    pub modifier_mark: Option<Rgb>,
}

const DIAGONAL: &[Rgb] = &[TEAL, PLUM, MINT];
const DIAGONAL_LOCS: &[f64] = &[0.0, 0.6, 1.0];

static CAPIBARA_GLASS: ThemeSpec = ThemeSpec {
    name: "Capibara Glass",
    blurb: "Vidrio oscuro, borde teal → plum → mint",
    pill: true,
    fill: (10, 10, 10),
    border: DIAGONAL,
    border_locs: DIAGONAL_LOCS,
    border_opacity: 0.6,
    border_width: 1.0,
    border_conic: false,
    border_rotates: false,
    sheen: 0.5,
    glow: Some(Glow { color: TEAL, opacity: 0.28, radius: 10.0, offset_y: 4.0 }),
    glow2: None,
    chip_fill: (TEXT, 0.10),
    chip_border: None,
    text: TEXT,
    typed_text: BODY,
    counter: TEAL,
    mono_keys: false,
    keycap: false,
    modifier_mark: None,
};

static LAGUNA: ThemeSpec = ThemeSpec {
    name: "Laguna",
    blurb: "Más teal: glow fuerte y teclas tintadas",
    pill: true,
    fill: (6, 18, 18),
    border: &[TEAL, MINT, TEAL],
    border_locs: &[0.0, 0.5, 1.0],
    border_opacity: 0.85,
    border_width: 1.0,
    border_conic: false,
    border_rotates: false,
    sheen: 0.4,
    glow: Some(Glow { color: TEAL, opacity: 0.55, radius: 16.0, offset_y: 2.0 }),
    glow2: Some(Glow { color: MINT, opacity: 0.12, radius: 28.0, offset_y: 0.0 }),
    chip_fill: (TEAL, 0.14),
    chip_border: Some((TEAL, 0.35)),
    text: TEXT,
    typed_text: MINT,
    counter: MINT,
    mono_keys: false,
    keycap: false,
    modifier_mark: None,
};

static AURORA: ThemeSpec = ThemeSpec {
    name: "Aurora",
    blurb: "Borde arcoíris girando, glow teal + crimson",
    pill: true,
    fill: (10, 10, 10),
    border: &[TEAL_BASE, TEAL, MINT, CRIMSON, PLUM, TEAL_BASE],
    border_locs: &[0.0, 0.2, 0.45, 0.65, 0.85, 1.0],
    border_opacity: 0.95,
    border_width: 1.5,
    border_conic: true,
    border_rotates: true,
    sheen: 0.45,
    glow: Some(Glow { color: TEAL, opacity: 0.35, radius: 14.0, offset_y: 2.0 }),
    glow2: Some(Glow { color: CRIMSON, opacity: 0.20, radius: 26.0, offset_y: -2.0 }),
    chip_fill: (TEXT, 0.09),
    chip_border: None,
    text: TEXT,
    typed_text: BODY,
    counter: MINT,
    mono_keys: false,
    keycap: false,
    modifier_mark: None,
};

static ATARDECER: ThemeSpec = ThemeSpec {
    name: "Atardecer",
    blurb: "Degradado CTA teal → plum → crimson",
    pill: true,
    fill: (12, 8, 10),
    border: &[TEAL_BASE, PLUM, CRIMSON],
    border_locs: &[0.0, 0.6, 1.0],
    border_opacity: 0.9,
    border_width: 1.0,
    border_conic: false,
    border_rotates: false,
    sheen: 0.35,
    glow: Some(Glow { color: CRIMSON, opacity: 0.30, radius: 14.0, offset_y: 3.0 }),
    glow2: Some(Glow { color: PLUM, opacity: 0.45, radius: 24.0, offset_y: 0.0 }),
    chip_fill: (TEXT, 0.08),
    chip_border: None,
    text: TEXT,
    typed_text: BODY,
    counter: MINT,
    mono_keys: false,
    keycap: false,
    modifier_mark: None,
};

static OBSIDIANA: ThemeSpec = ThemeSpec {
    name: "Obsidiana",
    blurb: "Minimal y discreto, sin glow, mono",
    pill: true,
    fill: (21, 21, 21),
    border: &[BORDER, BORDER],
    border_locs: &[0.0, 1.0],
    border_opacity: 1.0,
    border_width: 1.0,
    border_conic: false,
    border_rotates: false,
    sheen: 0.0,
    glow: Some(Glow { color: BLACK, opacity: 0.45, radius: 16.0, offset_y: 8.0 }),
    glow2: None,
    chip_fill: (TEXT, 0.04),
    chip_border: None,
    text: BODY,
    typed_text: BODY,
    counter: MUTED,
    mono_keys: true,
    keycap: false,
    modifier_mark: None,
};

static KEYCAP: ThemeSpec = ThemeSpec {
    name: "Keycap",
    blurb: "Teclas físicas sueltas, modificadores en teal",
    pill: false,
    fill: (21, 21, 21),
    border: &[BORDER, BORDER],
    border_locs: &[0.0, 1.0],
    border_opacity: 1.0,
    border_width: 1.0,
    border_conic: false,
    border_rotates: false,
    sheen: 0.0,
    glow: Some(Glow { color: BLACK, opacity: 0.5, radius: 10.0, offset_y: 6.0 }),
    glow2: None,
    chip_fill: (TEXT, 1.0),
    chip_border: Some((BORDER, 1.0)),
    text: TEXT,
    typed_text: BODY,
    counter: TEAL,
    mono_keys: false,
    keycap: true,
    modifier_mark: Some(TEAL),
};

pub fn spec(theme: KeycastTheme) -> &'static ThemeSpec {
    match theme {
        KeycastTheme::CapibaraGlass => &CAPIBARA_GLASS,
        KeycastTheme::Laguna => &LAGUNA,
        KeycastTheme::Aurora => &AURORA,
        KeycastTheme::Atardecer => &ATARDECER,
        KeycastTheme::Obsidiana => &OBSIDIANA,
        KeycastTheme::Keycap => &KEYCAP,
    }
}

pub fn accent_rgb(accent: KeycastAccent) -> Option<Rgb> {
    match accent {
        KeycastAccent::Theme => None,
        KeycastAccent::Teal => Some(TEAL),
        KeycastAccent::Mint => Some(MINT),
        KeycastAccent::Crimson => Some(CRIMSON),
    }
}

/// Theme glow with the accent override applied (a black shadow becomes a soft colored glow).
pub fn resolved_glow(spec: &ThemeSpec, accent: KeycastAccent) -> Option<Glow> {
    let g = spec.glow?;
    Some(match accent_rgb(accent) {
        Some(c) => Glow { color: c, opacity: g.opacity.clamp(0.3, 0.6), ..g },
        None => g,
    })
}

pub fn resolved_counter(spec: &ThemeSpec, accent: KeycastAccent) -> Rgb {
    accent_rgb(accent).unwrap_or(spec.counter)
}

pub fn resolved_mark(spec: &ThemeSpec, accent: KeycastAccent) -> Option<Rgb> {
    spec.modifier_mark.map(|m| accent_rgb(accent).unwrap_or(m))
}
