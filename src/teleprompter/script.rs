//! Teleprompter script format: Markdown with a few marks (see `rules.md`).
//!
//! ```text
//! ## 🎥 Hook · 0:00–0:20 #short   ← block: 🎥 camera / 🖥 screen, time range, Short tag
//! Mismo modelo. **Mismo prompt.**  ← spoken line, **emphasis**
//! Uno terminó rápido. // El otro…  ← inline pause
//! //                              ← pause line (1 s; `// 2s` for longer)
//! > [OBS: Cámara completa] Mira    ← cue (hideable)
//! ```bash                          ← command with a Copy button
//! - [ ] Abrir OBS                  ← checklist item
//! - Punto                          ← bullet
//! ```
//!
//! Every `#`..`###` heading or `---` line starts a block, so the old step notes load as-is.

use serde::Serialize;

/// Seconds a bare `//` pause lasts.
pub const DEFAULT_PAUSE_SECS: f32 = 1.0;

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Cam,
    Screen,
    Other,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Inline {
    Text { v: String },
    Em { v: String },
    Code { v: String },
    Pause,
}

/// One script line as written (a teleprompter keeps the author's line breaks).
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Line {
    pub spans: Vec<Inline>,
    /// Spoken words, for the words-per-minute speed.
    pub words: u32,
    /// Seconds of inline `//` pauses.
    pub pause: f32,
    /// Index of this line's first spoken word in the whole script (for voice follow).
    pub w0: u32,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Item {
    P { lines: Vec<Line> },
    Bullet { line: Line },
    Pause { secs: f32 },
    Cue { label: String, body: Vec<Inline> },
    Code { lang: String, text: String },
    Check { key: String, text: Vec<Inline>, checked: bool },
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Block {
    pub kind: Kind,
    pub short: bool,
    pub title: String,
    /// (start, end) in seconds, from a trailing `0:00–0:20` in the title.
    pub range: Option<(u32, u32)>,
    pub items: Vec<Item>,
}

#[derive(Serialize, Debug, Clone, PartialEq, Default)]
pub struct Script {
    pub blocks: Vec<Block>,
}

/// Seconds to say `words` at `wpm`, plus pauses.
pub fn secs_for(words: u32, pause: f32, wpm: f32) -> f32 {
    words as f32 * 60.0 / wpm.max(1.0) + pause
}

impl Block {
    /// Spoken words and pause seconds (cues, commands and checklists aren't read aloud).
    pub fn spoken(&self) -> (u32, f32) {
        let mut words = 0;
        let mut pause = 0.0;
        for item in &self.items {
            match item {
                Item::P { lines } => {
                    for l in lines {
                        words += l.words;
                        pause += l.pause;
                    }
                }
                Item::Bullet { line } => {
                    words += line.words;
                    pause += line.pause;
                }
                Item::Pause { secs } => pause += secs,
                _ => {}
            }
        }
        (words, pause)
    }

    pub fn estimate_secs(&self, wpm: f32) -> f32 {
        let (w, p) = self.spoken();
        secs_for(w, p, wpm)
    }
}

impl Script {
    pub fn total_words(&self) -> u32 {
        self.blocks.iter().map(|b| b.spoken().0).sum()
    }

    /// Estimated reading time of the whole script at `wpm`.
    pub fn estimate_secs(&self, wpm: f32) -> f32 {
        self.blocks.iter().map(|b| b.estimate_secs(wpm)).sum()
    }

    /// Spoken lines in reading order.
    fn lines_mut(&mut self) -> impl Iterator<Item = &mut Line> {
        self.blocks.iter_mut().flat_map(|b| {
            b.items.iter_mut().flat_map(|it| -> Box<dyn Iterator<Item = &mut Line>> {
                match it {
                    Item::P { lines } => Box::new(lines.iter_mut()),
                    Item::Bullet { line } => Box::new(std::iter::once(line)),
                    _ => Box::new(std::iter::empty()),
                }
            })
        })
    }

    fn number_words(&mut self) {
        let mut n = 0;
        for line in self.lines_mut() {
            line.w0 = n;
            n += line.words;
        }
    }

    /// The spoken words, normalized, one per counted word (index = `Line::w0` + offset).
    pub fn spoken_tokens(&self) -> Vec<String> {
        let mut out = Vec::new();
        for b in &self.blocks {
            for it in &b.items {
                let lines: Vec<&Line> = match it {
                    Item::P { lines } => lines.iter().collect(),
                    Item::Bullet { line } => vec![line],
                    _ => Vec::new(),
                };
                for l in lines {
                    for s in &l.spans {
                        match s {
                            Inline::Text { v } | Inline::Em { v } => out.extend(
                                v.split_whitespace()
                                    .filter(|w| w.chars().any(|c| c.is_alphanumeric()))
                                    .map(super::follow::normalize),
                            ),
                            Inline::Code { v } => out.push(super::follow::normalize(v)),
                            Inline::Pause => {}
                        }
                    }
                }
            }
        }
        out
    }

    /// Distinctive words (names, long words) that help the speech recognizer.
    pub fn hint_words(&self, max: usize) -> Vec<String> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for b in &self.blocks {
            for it in &b.items {
                let lines: Vec<&Line> = match it {
                    Item::P { lines } => lines.iter().collect(),
                    Item::Bullet { line } => vec![line],
                    _ => Vec::new(),
                };
                for s in lines.iter().flat_map(|l| &l.spans) {
                    let (Inline::Text { v } | Inline::Em { v }) = s else { continue };
                    for raw in v.split_whitespace() {
                        let w = raw.trim_matches(|c: char| !c.is_alphanumeric());
                        let n = w.chars().count();
                        let name = n >= 3 && w.chars().next().map_or(false, char::is_uppercase);
                        if (n >= 7 || name) && seen.insert(w.to_lowercase()) {
                            out.push(w.to_string());
                            if out.len() >= max {
                                return out;
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Sets checklist items from saved state (key → checked).
    pub fn apply_checks(&mut self, saved: &std::collections::BTreeMap<String, bool>) {
        for b in &mut self.blocks {
            for item in &mut b.items {
                if let Item::Check { key, checked, .. } = item {
                    if let Some(v) = saved.get(key) {
                        *checked = *v;
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ parsing

pub fn parse(text: &str) -> Script {
    let mut blocks: Vec<Block> = Vec::new();
    let mut cur = new_block(String::new());
    let mut para: Vec<Line> = Vec::new();
    let mut cue: Option<String> = None;

    fn flush_para(cur: &mut Block, para: &mut Vec<Line>) {
        if !para.is_empty() {
            cur.items.push(Item::P { lines: std::mem::take(para) });
        }
    }
    fn flush_cue(cur: &mut Block, cue: &mut Option<String>) {
        if let Some(raw) = cue.take() {
            cur.items.push(parse_cue(&raw));
        }
    }
    fn push_block(blocks: &mut Vec<Block>, b: Block) {
        if !b.title.is_empty() || !b.items.is_empty() {
            blocks.push(b);
        }
    }

    let mut lines = text.lines();
    while let Some(raw) = lines.next() {
        let line = raw.trim_end();
        let t = line.trim_start();

        if let Some(rest) = t.strip_prefix('>') {
            flush_para(&mut cur, &mut para);
            let rest = rest.trim();
            match &mut cue {
                Some(c) => {
                    if !rest.is_empty() {
                        c.push(' ');
                        c.push_str(rest);
                    }
                }
                None => cue = Some(rest.to_string()),
            }
            continue;
        }
        flush_cue(&mut cur, &mut cue);

        if t.is_empty() {
            flush_para(&mut cur, &mut para);
        } else if t == "---" || t == "***" {
            flush_para(&mut cur, &mut para);
            push_block(&mut blocks, std::mem::replace(&mut cur, new_block(String::new())));
        } else if let Some(h) = heading(t) {
            flush_para(&mut cur, &mut para);
            push_block(&mut blocks, std::mem::replace(&mut cur, new_block(h.to_string())));
        } else if let Some(lang) = t.strip_prefix("```") {
            flush_para(&mut cur, &mut para);
            let mut body: Vec<&str> = Vec::new();
            for l in lines.by_ref() {
                if l.trim_start().starts_with("```") {
                    break;
                }
                body.push(l);
            }
            cur.items.push(Item::Code { lang: lang.trim().to_string(), text: body.join("\n") });
        } else if let Some(secs) = pause_line(t) {
            flush_para(&mut cur, &mut para);
            cur.items.push(Item::Pause { secs });
        } else if let Some((checked, rest)) = checkbox(t) {
            flush_para(&mut cur, &mut para);
            let key = format!("{}::{}", cur.title, rest.trim());
            cur.items.push(Item::Check { key, text: parse_inline(rest).0, checked });
        } else if let Some(rest) = bullet(t) {
            flush_para(&mut cur, &mut para);
            cur.items.push(Item::Bullet { line: make_line(rest) });
        } else {
            para.push(make_line(t));
        }
    }
    flush_cue(&mut cur, &mut cue);
    flush_para(&mut cur, &mut para);
    push_block(&mut blocks, cur);
    let mut script = Script { blocks };
    script.number_words();
    script
}

fn heading(t: &str) -> Option<&str> {
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if (1..=3).contains(&hashes) && t[hashes..].starts_with(' ') {
        Some(t[hashes..].trim())
    } else {
        None
    }
}

/// `//`, `// 2s`, `// 1.5 s`.
fn pause_line(t: &str) -> Option<f32> {
    let rest = t.strip_prefix("//")?.trim();
    if rest.is_empty() {
        return Some(DEFAULT_PAUSE_SECS);
    }
    let num = rest.trim_end_matches(|c: char| c == 's' || c == 'S' || c.is_whitespace());
    num.replace(',', ".").parse::<f32>().ok().filter(|s| *s > 0.0 && *s <= 30.0)
}

fn checkbox(t: &str) -> Option<(bool, &str)> {
    let rest = t.strip_prefix("- ").or_else(|| t.strip_prefix("* "))?;
    if let Some(r) = rest.strip_prefix("[ ] ") {
        Some((false, r))
    } else if let Some(r) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
        Some((true, r))
    } else {
        None
    }
}

fn bullet(t: &str) -> Option<&str> {
    t.strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("• "))
}

/// `[OBS: Cámara completa] resto` → label + body.
fn parse_cue(raw: &str) -> Item {
    let raw = raw.trim();
    if let Some(inner) = raw.strip_prefix('[') {
        if let Some(end) = inner.find(']') {
            let label = inner[..end].trim().to_string();
            let body = parse_inline(inner[end + 1..].trim()).0;
            return Item::Cue { label, body };
        }
    }
    Item::Cue { label: String::new(), body: parse_inline(raw).0 }
}

fn new_block(raw_title: String) -> Block {
    let (kind, rest) = take_kind(&raw_title);
    let (short, rest) = take_short(&rest);
    let (range, title) = take_range(&rest);
    Block { kind, short, title, range, items: Vec::new() }
}

fn take_kind(title: &str) -> (Kind, String) {
    let t = title.trim();
    const CAM: [&str; 6] = ["🎥", "📹", "🎬", "[cam]", "[cámara]", "[camara]"];
    const SCREEN: [&str; 5] = ["🖥\u{FE0F}", "🖥", "💻", "[pantalla]", "[screen]"];
    let lower = t.to_lowercase();
    for m in CAM {
        if lower.starts_with(m) {
            return (Kind::Cam, t[m.len()..].trim().to_string());
        }
    }
    for m in SCREEN {
        if lower.starts_with(m) {
            return (Kind::Screen, t[m.len()..].trim().to_string());
        }
    }
    (Kind::Other, t.to_string())
}

fn take_short(title: &str) -> (bool, String) {
    let mut short = false;
    let words: Vec<&str> = title
        .split_whitespace()
        .filter(|w| {
            let is = w.eq_ignore_ascii_case("#short") || w.eq_ignore_ascii_case("#shorts");
            short |= is;
            !is
        })
        .collect();
    (short, words.join(" "))
}

/// Trailing `0:00–0:20` (also `-` or `—`) → seconds; the rest is the title.
fn take_range(title: &str) -> (Option<(u32, u32)>, String) {
    let t = title.trim_end();
    for (i, c) in t.char_indices() {
        if !c.is_ascii_digit() || (i > 0 && t[..i].ends_with(|p: char| p.is_ascii_digit() || p == ':')) {
            continue;
        }
        let mut p = Parser { s: &t[i..] };
        let parsed = (|| {
            let a = p.time()?;
            p.spaces();
            p.dash()?;
            p.spaces();
            let b = p.time()?;
            p.spaces();
            p.s.is_empty().then_some((a, b))
        })();
        if let Some((a, b)) = parsed {
            let head = t[..i].trim_end().trim_end_matches(|c: char| "·•|-–—:(".contains(c)).trim_end();
            return (Some((a, b.max(a))), head.to_string());
        }
    }
    (None, t.to_string())
}

struct Parser<'a> {
    s: &'a str,
}

impl Parser<'_> {
    fn digits(&mut self) -> Option<u32> {
        let n = self.s.chars().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 || n > 3 {
            return None;
        }
        let v = self.s[..n].parse().ok();
        self.s = &self.s[n..];
        v
    }
    fn time(&mut self) -> Option<u32> {
        let m = self.digits()?;
        self.s = self.s.strip_prefix(':')?;
        let start = self.s;
        let sec = self.digits()?;
        (start.len() - self.s.len() == 2 && sec < 60).then_some(m * 60 + sec)
    }
    fn spaces(&mut self) {
        self.s = self.s.trim_start();
    }
    fn dash(&mut self) -> Option<()> {
        let c = self.s.chars().next()?;
        "-–—".contains(c).then(|| self.s = &self.s[c.len_utf8()..])
    }
}

fn make_line(text: &str) -> Line {
    let (spans, pauses) = parse_inline(text);
    let words = spans
        .iter()
        .map(|s| match s {
            Inline::Text { v } | Inline::Em { v } => count_words(v),
            Inline::Code { .. } => 1,
            Inline::Pause => 0,
        })
        .sum();
    Line { spans, words, pause: pauses as f32 * DEFAULT_PAUSE_SECS, w0: 0 }
}

fn count_words(s: &str) -> u32 {
    s.split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_alphanumeric()))
        .count() as u32
}

/// `**emphasis**`, `` `code` `` and ` // ` pauses (only between spaces, so URLs are safe).
/// Returns the spans and the number of pauses. Unclosed markers stay as text.
pub fn parse_inline(text: &str) -> (Vec<Inline>, u32) {
    let mut out: Vec<Inline> = Vec::new();
    let mut buf = String::new();
    let mut pauses = 0;
    let bytes = text.as_bytes();
    let mut i = 0;

    fn flush(out: &mut Vec<Inline>, buf: &mut String) {
        if !buf.is_empty() {
            out.push(Inline::Text { v: std::mem::take(buf) });
        }
    }

    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with("**") {
            if let Some(end) = rest[2..].find("**") {
                let inner = &rest[2..2 + end];
                if !inner.trim().is_empty() {
                    flush(&mut out, &mut buf);
                    out.push(Inline::Em { v: inner.to_string() });
                    i += 2 + end + 2;
                    continue;
                }
            }
        } else if rest.starts_with('`') {
            if let Some(end) = rest[1..].find('`') {
                flush(&mut out, &mut buf);
                out.push(Inline::Code { v: rest[1..1 + end].to_string() });
                i += 1 + end + 1;
                continue;
            }
        } else if rest.starts_with("//") {
            let before_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
            let after_ok = rest.len() == 2 || rest.as_bytes()[2].is_ascii_whitespace();
            if before_ok && after_ok {
                let trimmed = buf.trim_end().len();
                buf.truncate(trimmed);
                flush(&mut out, &mut buf);
                out.push(Inline::Pause);
                pauses += 1;
                i += 2;
                while i < text.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < text.len() {
                    buf.push(' ');
                }
                continue;
            }
        }
        let ch = rest.chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut out, &mut buf);
    (out, pauses)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(v: &str) -> Inline {
        Inline::Text { v: v.into() }
    }

    #[test]
    fn blocks_kind_short_and_range() {
        let s = parse(
            "## 🎥 Hook · 0:00–0:20\nHola\n\n## 🖥️ Demo #short 1:05 - 2:10\nMira\n## [pantalla] Cierre\n",
        );
        assert_eq!(s.blocks.len(), 3);
        let b = &s.blocks[0];
        assert_eq!((b.kind, b.short, b.title.as_str(), b.range), (Kind::Cam, false, "Hook", Some((0, 20))));
        let b = &s.blocks[1];
        assert_eq!((b.kind, b.short, b.title.as_str(), b.range), (Kind::Screen, true, "Demo", Some((65, 130))));
        assert_eq!((s.blocks[2].kind, s.blocks[2].title.as_str()), (Kind::Screen, "Cierre"));
    }

    #[test]
    fn title_without_range_keeps_numbers() {
        let s = parse("# Paso 1 · Crear el proyecto\n# Versión 2:30 de la app\n");
        assert_eq!(s.blocks[0].title, "Paso 1 · Crear el proyecto");
        assert_eq!(s.blocks[0].range, None);
        assert_eq!(s.blocks[1].title, "Versión 2:30 de la app");
        assert_eq!(s.blocks[1].range, None);
    }

    #[test]
    fn old_step_notes_still_load() {
        let s = parse("intro\n\n# A\n- one\n\n---\nloose\n## B\nx\n#hashtag\n");
        assert_eq!(s.blocks.len(), 4);
        assert_eq!(s.blocks[1].title, "A");
        assert!(matches!(&s.blocks[1].items[0], Item::Bullet { .. }));
        assert_eq!(s.blocks[2].title, "");
        // "#hashtag" (no space) is text, not a heading.
        assert_eq!(s.blocks[3].items.len(), 1);
    }

    #[test]
    fn lines_keep_breaks_and_paragraphs_split_on_blank() {
        let s = parse("## A\nUno dos.\nTres.\n\nCuatro.\n");
        let items = &s.blocks[0].items;
        assert_eq!(items.len(), 2);
        let Item::P { lines } = &items[0] else { panic!() };
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].words, 2);
    }

    #[test]
    fn inline_marks() {
        let (spans, pauses) = parse_inline("Mismo **prompt** con `cargo run` // y listo //");
        assert_eq!(pauses, 2);
        assert_eq!(
            spans,
            vec![
                text("Mismo "),
                Inline::Em { v: "prompt".into() },
                text(" con "),
                Inline::Code { v: "cargo run".into() },
                Inline::Pause,
                text(" y listo"),
                Inline::Pause,
            ]
        );
        // URLs and unclosed markers are left alone.
        let (spans, pauses) = parse_inline("ve a https://x.com y **ojo");
        assert_eq!(pauses, 0);
        assert_eq!(spans, vec![text("ve a https://x.com y **ojo")]);
    }

    #[test]
    fn pauses_cues_code_and_checks() {
        let s = parse(
            "## A\n//\n// 2.5s\n> [OBS: Cámara completa]\n> mira a cámara\n```bash\ncargo build\ncargo run\n```\n- [ ] Abrir OBS\n- [x] Micro\n",
        );
        let items = &s.blocks[0].items;
        assert_eq!(items[0], Item::Pause { secs: 1.0 });
        assert_eq!(items[1], Item::Pause { secs: 2.5 });
        assert_eq!(
            items[2],
            Item::Cue { label: "OBS: Cámara completa".into(), body: vec![text("mira a cámara")] }
        );
        assert_eq!(items[3], Item::Code { lang: "bash".into(), text: "cargo build\ncargo run".into() });
        assert!(matches!(&items[4], Item::Check { key, checked: false, .. } if key == "A::Abrir OBS"));
        assert!(matches!(&items[5], Item::Check { checked: true, .. }));
    }

    #[test]
    fn saved_checks_override_markdown() {
        let mut s = parse("## A\n- [ ] Abrir OBS\n");
        let mut saved = std::collections::BTreeMap::new();
        saved.insert("A::Abrir OBS".to_string(), true);
        s.apply_checks(&saved);
        assert!(matches!(&s.blocks[0].items[0], Item::Check { checked: true, .. }));
    }

    #[test]
    fn words_per_minute_estimates() {
        assert_eq!(secs_for(150, 0.0, 150.0), 60.0);
        assert_eq!(secs_for(75, 2.0, 150.0), 32.0);
        // 6 spoken words + one inline pause + a 2 s pause line; cues and code don't count.
        let s = parse("## A\nUno dos tres. // Cuatro\n// 2s\n> [OBS] no se lee\n```\nls\n```\n- cinco seis\n");
        assert_eq!(s.total_words(), 6);
        assert_eq!(s.blocks[0].spoken(), (6, 3.0));
        assert!((s.estimate_secs(60.0) - 9.0).abs() < 1e-4);
    }

    #[test]
    fn word_numbering_matches_tokens() {
        let s = parse("## A\nUno dos.\n> [OBS] no\n- tres `cargo run`\n## B\n¿Cuatro, cinco?\n");
        let tokens = s.spoken_tokens();
        assert_eq!(tokens, vec!["uno", "dos", "tres", "cargo run", "cuatro", "cinco"]);
        assert_eq!(tokens.len() as u32, s.total_words());
        let Item::Bullet { line } = &s.blocks[0].items[2] else { panic!() };
        assert_eq!(line.w0, 2);
        let Item::P { lines } = &s.blocks[1].items[0] else { panic!() };
        assert_eq!(lines[0].w0, 4);
    }

    #[test]
    fn hint_words_pick_names_and_long_words() {
        let s = parse("## A\nHoy probamos Codex contra Gentle Shell.\nUn agente rapidísimo y otro no.\n");
        assert_eq!(s.hint_words(10), vec!["Hoy", "probamos", "Codex", "Gentle", "Shell", "rapidísimo"]);
        assert_eq!(s.hint_words(2).len(), 2);
    }

    #[test]
    fn sample_and_rules_example_parse() {
        let s = parse(super::super::SAMPLE_SCRIPT);
        assert!(s.blocks.len() >= 4);
        assert!(s.blocks.iter().any(|b| b.kind == Kind::Cam));
        assert!(s.blocks.iter().any(|b| b.kind == Kind::Screen));
        assert!(s.blocks.iter().any(|b| b.short));
        assert!(s.total_words() > 50);
    }
}
