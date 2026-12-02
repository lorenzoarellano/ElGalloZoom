//! Private notes: a floating panel you can read while recording, excluded from
//! screen capture (`NSWindow.sharingType = None`; verified hidden in OBS on macOS 26).
//!
//! Notes come from a Markdown file. Each `#`/`##`/`###` heading or `---` line starts
//! a new step; ⌃⌥→ / ⌃⌥← move between steps and ⌃⌥N shows/hides the panel.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[cfg(target_os = "macos")]
mod mac;

use crate::config::{AppConfig, NotesConfig};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Toggle,
    Next,
    Prev,
    /// Config or file changed: reload and redraw if visible.
    Refresh,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub title: String,
    pub body: Vec<String>,
}

static CONFIG: Mutex<Option<NotesConfig>> = Mutex::new(None);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static STEP: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

pub fn set_config(cfg: &NotesConfig) {
    if let Ok(mut c) = CONFIG.lock() {
        *c = Some(cfg.clone());
    }
}

pub(crate) fn current_config() -> NotesConfig {
    CONFIG.lock().ok().and_then(|c| c.clone()).unwrap_or_default()
}

/// (visible, current step index, total steps) for the settings UI.
pub fn status() -> (bool, usize, usize) {
    (
        VISIBLE.load(Ordering::Relaxed),
        STEP.load(Ordering::Relaxed),
        TOTAL.load(Ordering::Relaxed),
    )
}

pub(crate) fn publish_status(visible: bool, step: usize, total: usize) {
    VISIBLE.store(visible, Ordering::Relaxed);
    STEP.store(step, Ordering::Relaxed);
    TOTAL.store(total, Ordering::Relaxed);
}

#[cfg(target_os = "macos")]
pub use mac::command;

#[cfg(not(target_os = "macos"))]
pub fn command(_cmd: Cmd) {}

fn config_dir() -> Option<PathBuf> {
    AppConfig::config_path().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

/// The notes file in use. The default one is created with a sample on first use.
pub fn resolve_path(cfg: &NotesConfig) -> PathBuf {
    let custom = cfg.file.trim();
    if !custom.is_empty() {
        if let Some(rest) = custom.strip_prefix("~/") {
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home).join(rest);
            }
        }
        return PathBuf::from(custom);
    }
    let path = config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("notes.md");
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&path, SAMPLE_NOTES);
    }
    path
}

pub const SAMPLE_NOTES: &str = "\
# Intro
- Saludo y de qué trata el video
- Mostrar el **resultado final** primero

## Paso 1 · Crear el proyecto
- `cargo new demo`
- Explicar la estructura de carpetas

## Paso 2 · Primera función
- Escribir `fn main()` en vivo
- Recordar: hacer zoom al error del compilador

## Cierre
- Pedir like y suscripción
- Adelanto del próximo video
";

/// Splits Markdown into steps: a heading (`#`..`###`) or a `---` line starts a new step.
pub fn parse_steps(text: &str) -> Vec<Step> {
    fn heading(line: &str) -> Option<&str> {
        let t = line.trim_start();
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=3).contains(&hashes) && t[hashes..].starts_with(' ') {
            Some(t[hashes..].trim())
        } else {
            None
        }
    }
    fn push(steps: &mut Vec<Step>, mut cur: Step) {
        while cur.body.last().map_or(false, |l| l.trim().is_empty()) {
            cur.body.pop();
        }
        while cur.body.first().map_or(false, |l| l.trim().is_empty()) {
            cur.body.remove(0);
        }
        if !cur.title.is_empty() || !cur.body.is_empty() {
            steps.push(cur);
        }
    }

    let mut steps = Vec::new();
    let mut cur = Step::default();
    for line in text.lines() {
        let line = line.trim_end();
        if line.trim() == "---" {
            push(&mut steps, std::mem::take(&mut cur));
        } else if let Some(h) = heading(line) {
            push(&mut steps, std::mem::take(&mut cur));
            cur.title = h.to_string();
        } else {
            cur.body.push(line.to_string());
        }
    }
    push(&mut steps, cur);
    steps
}

/// Inline Markdown pieces the panel styles: `code` and **bold**.
#[derive(Debug, PartialEq)]
pub enum Span<'a> {
    Text(&'a str),
    Bold(&'a str),
    Code(&'a str),
}

pub fn inline_spans(line: &str) -> Vec<Span<'_>> {
    let mut out = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        let code = rest.find('`');
        let bold = rest.find("**");
        let (start, marker) = match (code, bold) {
            (Some(c), Some(b)) if b < c => (b, "**"),
            (Some(c), _) => (c, "`"),
            (None, Some(b)) => (b, "**"),
            (None, None) => {
                out.push(Span::Text(rest));
                break;
            }
        };
        let after = &rest[start + marker.len()..];
        match after.find(marker) {
            Some(end) => {
                if start > 0 {
                    out.push(Span::Text(&rest[..start]));
                }
                let inner = &after[..end];
                out.push(if marker == "`" { Span::Code(inner) } else { Span::Bold(inner) });
                rest = &after[end + marker.len()..];
            }
            None => {
                out.push(Span::Text(rest));
                break;
            }
        }
    }
    out
}

/// Panel position and step, remembered across launches (notes_state.json).
#[derive(Serialize, Deserialize, Default, Clone)]
pub(crate) struct SavedState {
    pub file: String,
    pub step: usize,
    pub x: Option<f64>,
    pub top: Option<f64>,
}

impl SavedState {
    fn path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("notes_state.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let (Some(p), Ok(json)) = (Self::path(), serde_json::to_string_pretty(self)) {
            let _ = fs::write(p, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_headings_and_rules() {
        let steps = parse_steps("intro line\n\n# A\n- one\n\n---\nloose\n## B\nx\n");
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[0], Step { title: "".into(), body: vec!["intro line".into()] });
        assert_eq!(steps[1], Step { title: "A".into(), body: vec!["- one".into()] });
        assert_eq!(steps[2], Step { title: "".into(), body: vec!["loose".into()] });
        assert_eq!(steps[3], Step { title: "B".into(), body: vec!["x".into()] });
    }

    #[test]
    fn hashtag_without_space_is_text() {
        let steps = parse_steps("# T\n#hashtag\n#### too deep\n");
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].body, vec!["#hashtag", "#### too deep"]);
    }

    #[test]
    fn sample_has_four_steps() {
        assert_eq!(parse_steps(SAMPLE_NOTES).len(), 4);
    }

    #[test]
    fn inline_code_and_bold() {
        assert_eq!(
            inline_spans("run `cargo new` then **save** now"),
            vec![
                Span::Text("run "),
                Span::Code("cargo new"),
                Span::Text(" then "),
                Span::Bold("save"),
                Span::Text(" now"),
            ]
        );
        assert_eq!(inline_spans("unclosed `tick"), vec![Span::Text("unclosed `tick")]);
    }
}
