//! Secret detection on recognised text. Pure Rust, no regex dependency, no I/O:
//! the OCR layer feeds it lines of text and gets back the character ranges to hide.
//!
//! Ranges are in `char` indices (end exclusive); `utf16_range` converts them to the
//! UTF-16 offsets Vision uses for `boundingBoxForRange`.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Anthropic,
    OpenAi,
    GitHub,
    Aws,
    Stripe,
    Google,
    Jwt,
    /// Value of `API_KEY=`, `"password": "..."`, ...
    Assignment,
    /// `Authorization: Bearer <token>`
    Bearer,
    /// User supplied word or pattern.
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

pub struct Detector {
    builtin: bool,
    /// Lower-cased custom patterns (`*` = any run of non-space characters).
    custom: Vec<Vec<char>>,
}

impl Detector {
    pub fn new(builtin: bool, custom: &[String]) -> Self {
        let custom = custom
            .iter()
            .map(|p| p.trim().chars().map(lc).collect::<Vec<char>>())
            // A pattern needs at least two real characters, or "*" would hide everything.
            .filter(|p| p.iter().filter(|c| **c != '*').count() >= 2)
            .collect();
        Self { builtin, custom }
    }

    /// Everything to hide in `text`, sorted and with overlaps merged.
    pub fn find(&self, text: &str) -> Vec<Hit> {
        let chars: Vec<char> = text.chars().collect();
        let mut hits = Vec::new();
        if self.builtin {
            find_prefixed(&chars, &mut hits);
            find_assignments(&chars, &mut hits);
            find_bearer(&chars, &mut hits);
        }
        for pat in &self.custom {
            find_custom(&chars, pat, &mut hits);
        }
        merge(hits)
    }
}

/// Char range -> UTF-16 `(location, length)`, as `NSRange` wants.
pub fn utf16_range(chars: &[char], start: usize, end: usize) -> (usize, usize) {
    let len = |s: &[char]| s.iter().map(|c| c.len_utf16()).sum::<usize>();
    let end = end.min(chars.len());
    let start = start.min(end);
    (len(&chars[..start]), len(&chars[start..end]))
}

fn lc(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn merge(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.sort_by_key(|h| (h.start, std::cmp::Reverse(h.end)));
    let mut out: Vec<Hit> = Vec::with_capacity(hits.len());
    for h in hits {
        match out.last_mut() {
            Some(last) if h.start <= last.end => last.end = last.end.max(h.end),
            _ => out.push(h),
        }
    }
    out
}

// ------------------------------------------------------------------ helpers

fn starts_with(c: &[char], i: usize, s: &str) -> bool {
    let mut k = i;
    for ch in s.chars() {
        if c.get(k) != Some(&ch) {
            return false;
        }
        k += 1;
    }
    true
}

fn starts_with_ci(c: &[char], i: usize, s: &str) -> bool {
    let mut k = i;
    for ch in s.chars() {
        if c.get(k).map(|x| lc(*x)) != Some(lc(ch)) {
            return false;
        }
        k += 1;
    }
    true
}

/// Length of the run starting at `i` whose characters satisfy `f`.
fn run(c: &[char], i: usize, f: impl Fn(char) -> bool) -> usize {
    c[i.min(c.len())..].iter().take_while(|x| f(**x)).count()
}

fn is_b64url(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'
}

/// A secret must start at a word boundary: "task-..." must not look like "sk-...".
fn boundary(c: &[char], i: usize) -> bool {
    i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '_' || c[i - 1] == '-')
}

// ------------------------------------------------------------------ prefixed keys

fn find_prefixed(c: &[char], out: &mut Vec<Hit>) {
    let mut i = 0;
    while i < c.len() {
        if boundary(c, i) {
            if let Some((len, kind)) = prefixed_at(c, i) {
                out.push(Hit { start: i, end: i + len, kind });
                i += len;
                continue;
            }
        }
        i += 1;
    }
}

/// `(length, kind)` of a known key format starting exactly at `i`.
fn prefixed_at(c: &[char], i: usize) -> Option<(usize, Kind)> {
    let tail = |prefix: &str, f: fn(char) -> bool, min: usize| -> Option<usize> {
        let p = prefix.chars().count();
        let n = run(c, i + p, f);
        (n >= min).then_some(p + n)
    };
    let alnum = |ch: char| ch.is_ascii_alphanumeric();

    match c.get(i)? {
        's' | 'S' if starts_with(c, i, "sk-ant-") => {
            tail("sk-ant-", is_b64url, 20).map(|l| (l, Kind::Anthropic))
        }
        's' if starts_with(c, i, "sk-proj-") => {
            tail("sk-proj-", is_b64url, 20).map(|l| (l, Kind::OpenAi))
        }
        's' if starts_with(c, i, "sk-") => {
            // Legacy and service-account keys. Require digits *and* letters so that
            // long kebab-case words ("sk-learn-compatible-estimators") stay visible.
            let n = run(c, i + 3, is_b64url);
            let body = &c[i + 3..i + 3 + n];
            let mixed = body.iter().any(|x| x.is_ascii_digit())
                && body.iter().any(|x| x.is_ascii_alphabetic());
            (n >= 20 && mixed).then_some((3 + n, Kind::OpenAi))
        }
        's' if starts_with(c, i, "sk_live_") => tail("sk_live_", alnum, 16).map(|l| (l, Kind::Stripe)),
        'p' if starts_with(c, i, "pk_live_") => tail("pk_live_", alnum, 16).map(|l| (l, Kind::Stripe)),
        'r' if starts_with(c, i, "rk_live_") => tail("rk_live_", alnum, 16).map(|l| (l, Kind::Stripe)),
        'g' if starts_with(c, i, "github_pat_") => {
            tail("github_pat_", |ch| ch.is_ascii_alphanumeric() || ch == '_', 22)
                .map(|l| (l, Kind::GitHub))
        }
        'g' if ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"].iter().any(|p| starts_with(c, i, p)) => {
            tail("ghp_", alnum, 30).map(|l| (l, Kind::GitHub))
        }
        'A' if starts_with(c, i, "AKIA") || starts_with(c, i, "ASIA") => {
            let n = run(c, i + 4, |ch| ch.is_ascii_uppercase() || ch.is_ascii_digit());
            // Exactly 16 after the prefix, and nothing alphanumeric glued behind.
            (n == 16 && !c.get(i + 20).map_or(false, |x| x.is_alphanumeric()))
                .then_some((20, Kind::Aws))
        }
        'A' if starts_with(c, i, "AIza") => tail("AIza", is_b64url, 35).map(|l| (l, Kind::Google)),
        'e' if starts_with(c, i, "eyJ") => jwt_len(c, i).map(|l| (l, Kind::Jwt)),
        _ => None,
    }
}

/// `eyJ<header>.<payload>.<signature>` (base64url segments).
fn jwt_len(c: &[char], i: usize) -> Option<usize> {
    let seg1 = run(c, i, is_b64url);
    if seg1 < 10 || c.get(i + seg1) != Some(&'.') {
        return None;
    }
    let p2 = i + seg1 + 1;
    let seg2 = run(c, p2, is_b64url);
    if seg2 < 10 || c.get(p2 + seg2) != Some(&'.') {
        return None;
    }
    let p3 = p2 + seg2 + 1;
    let seg3 = run(c, p3, is_b64url);
    (seg3 >= 5).then_some(seg1 + 1 + seg2 + 1 + seg3)
}

// ------------------------------------------------------------------ assignments

const KEY_WORDS: [&str; 6] = ["api_key", "api-key", "apikey", "secret", "token", "password"];
const KEY_WORDS_EXTRA: [&str; 2] = ["passwd", "passphrase"];

fn find_assignments(c: &[char], out: &mut Vec<Hit>) {
    let ident = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '-';
    let mut i = 0;
    while i < c.len() {
        if !ident(c[i]) || (i > 0 && ident(c[i - 1])) {
            i += 1;
            continue;
        }
        let n = run(c, i, ident);
        let name = &c[i..i + n];
        let next = i + n;
        i = next.max(i + 1);
        if !is_secret_name(name) {
            continue;
        }
        if let Some((s, e)) = assigned_value(c, next, name) {
            out.push(Hit { start: s, end: e, kind: Kind::Assignment });
        }
    }
}

fn is_secret_name(name: &[char]) -> bool {
    let lower: Vec<char> = name.iter().map(|c| lc(*c)).collect();
    let has_lower = name.iter().any(|c| c.is_lowercase());
    KEY_WORDS.iter().chain(KEY_WORDS_EXTRA.iter()).any(|kw| {
        let k: Vec<char> = kw.chars().collect();
        (0..=lower.len().saturating_sub(k.len())).any(|p| {
            if lower.len() < k.len() || lower[p..p + k.len()] != k[..] {
                return false;
            }
            // "tokenizer" / "max_tokens" are not secrets; "accessToken", "TOKEN_ID" are.
            match name.get(p + k.len()) {
                None => true,
                Some(ch) if !ch.is_alphabetic() => true,
                Some(ch) => ch.is_uppercase() && has_lower,
            }
        })
    })
}

/// `(start, end)` of the value after `name` when it reads like `= value` / `: "value"`.
fn assigned_value(c: &[char], mut p: usize, name: &[char]) -> Option<(usize, usize)> {
    if matches!(c.get(p), Some('"') | Some('\'')) {
        p += 1; // JSON: "password": "..."
    }
    p += run(c, p, |ch| ch == ' ' || ch == '\t');
    let sep = *c.get(p)?;
    if sep != '=' && sep != ':' {
        return None;
    }
    p += 1;
    if (sep == '=' && c.get(p) == Some(&'=')) || (sep == ':' && c.get(p) == Some(&':')) {
        return None; // `==` comparison, `::` path
    }
    p += run(c, p, |ch| ch == ' ' || ch == '\t');

    let quote = c.get(p).copied().filter(|q| matches!(q, '"' | '\'' | '`'));
    if quote.is_some() {
        p += 1;
    }
    let len = match quote {
        Some(q) => run(c, p, |ch| ch != q && ch != '\n'),
        None => run(c, p, |ch| !ch.is_whitespace() && !matches!(ch, '"' | '\'' | '`' | ',' | ';' | ')' | '}' | ']')),
    };
    let value = &c[p..p + len];
    value_is_secret(value, sep, name).then_some((p, p + len))
}

fn value_is_secret(v: &[char], sep: char, name: &[char]) -> bool {
    let min = if sep == ':' { 6 } else { 4 };
    if v.len() < min {
        return false;
    }
    let s: String = v.iter().collect();
    let low = s.to_lowercase();
    const WORDS: [&str; 11] = [
        "true", "false", "null", "none", "nil", "undefined", "string", "required", "optional",
        "bool", "number",
    ];
    if WORDS.contains(&low.as_str()) {
        return false;
    }
    // References, templates and obvious placeholders.
    if low.starts_with('$')
        || low.starts_with('<')
        || low.starts_with('{')
        || low.starts_with('%')
        || low.starts_with("your")
        || low.contains("process.env")
        || low.contains("environ")
        || low.contains("getenv")
        || s.contains('(')
    {
        return false;
    }
    let first = v[0];
    if v.iter().all(|c| *c == first) {
        return false; // xxxxxxxx, ********, ........
    }
    let name_low: String = name.iter().map(|c| lc(*c)).collect();
    let numeric = v.iter().all(|c| c.is_ascii_digit());
    if numeric && !name_low.contains("pass") {
        return false; // token_limit=100000
    }
    if sep == ':' && !v.iter().any(|c| !c.is_alphabetic()) {
        return false; // prose: "password: required", "token: expired"
    }
    true
}

fn find_bearer(c: &[char], out: &mut Vec<Hit>) {
    let mut i = 0;
    while i < c.len() {
        if boundary(c, i) && starts_with_ci(c, i, "bearer ") {
            let p = i + 7;
            let n = run(c, p, |ch| ch.is_ascii_alphanumeric() || "._~+/=-".contains(ch));
            if n >= 20 {
                out.push(Hit { start: p, end: p + n, kind: Kind::Bearer });
                i = p + n;
                continue;
            }
        }
        i += 1;
    }
}

// ------------------------------------------------------------------ custom patterns

fn find_custom(c: &[char], pat: &[char], out: &mut Vec<Hit>) {
    for i in 0..c.len() {
        if let Some(end) = glob_at(pat, c, i) {
            if end > i {
                out.push(Hit { start: i, end, kind: Kind::Custom });
            }
        }
    }
}

/// Case-insensitive match of `pat` anchored at `text[i]`; `*` takes any run of
/// non-space characters (longest first). Returns the end of the match.
fn glob_at(pat: &[char], text: &[char], i: usize) -> Option<usize> {
    match pat.split_first() {
        None => Some(i),
        Some(('*', rest)) => {
            let max = run(text, i, |ch| !ch.is_whitespace());
            (0..=max).rev().find_map(|n| glob_at(rest, text, i + n))
        }
        Some((p, rest)) => {
            (text.get(i).map(|t| lc(*t)) == Some(*p)).then(|| glob_at(rest, text, i + 1))?
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn det() -> Detector {
        Detector::new(true, &[])
    }

    /// The hidden substrings of `text`.
    fn hidden(d: &Detector, text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        d.find(text).iter().map(|h| chars[h.start..h.end].iter().collect()).collect()
    }

    fn one(text: &str) -> Vec<String> {
        hidden(&det(), text)
    }

    #[test]
    fn anthropic_and_openai_keys() {
        let ant = "sk-ant-api03-Zk3FakeFakeFakeFakeFake_abcdEFGH-1234567890";
        assert_eq!(one(&format!("key {ant} end")), vec![ant]);
        let proj = "sk-proj-AbCd1234EfGh5678IjKl9012MnOp3456";
        assert_eq!(one(proj), vec![proj]);
        let legacy = "sk-Ab12Cd34Ef56Gh78Ij90Kl12Mn34Op56Qr78St90Uv12";
        assert_eq!(one(&format!("\"{legacy}\"")), vec![legacy]);
    }

    #[test]
    fn github_tokens() {
        let ghp = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
        assert_eq!(one(&format!("token: {ghp}")), vec![ghp]);
        let pat = "github_pat_11ABCDEFG0abcdefghijkl_MNOPQRSTUVWXYZ0123456789abcdef";
        assert_eq!(one(pat), vec![pat]);
        assert_eq!(one("gho_1234567890abcdefghijABCDEFGHIJ123456").len(), 1);
    }

    #[test]
    fn aws_stripe_google() {
        assert_eq!(one("aws AKIAIOSFODNN7EXAMPLE ok"), vec!["AKIAIOSFODNN7EXAMPLE"]);
        assert_eq!(one("ASIAABCDEFGHIJKLMNOP"), vec!["ASIAABCDEFGHIJKLMNOP"]);
        assert_eq!(one("sk_live_51HabcDEFghiJKLmnoPQR"), vec!["sk_live_51HabcDEFghiJKLmnoPQR"]);
        assert_eq!(one("pk_live_51HabcDEFghiJKLmnoPQR"), vec!["pk_live_51HabcDEFghiJKLmnoPQR"]);
        let g = "AIzaSyA-1234567890abcdefghijklmnopqrstuv";
        assert_eq!(one(g), vec![g]);
    }

    #[test]
    fn jwt() {
        let t = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        assert_eq!(one(&format!("Cookie: session={t};")), vec![t]);
        // Header alone or a dotted word is not a token.
        assert!(one("eyJhbGciOiJIUzI1NiJ9").is_empty());
        assert!(one("eyJhbGciOiJIUzI1NiJ9.short").is_empty());
    }

    #[test]
    fn env_assignments_hide_only_the_value() {
        assert_eq!(one("API_KEY=abcd1234efgh"), vec!["abcd1234efgh"]);
        assert_eq!(one("export SECRET=\"hunter2hunter2\""), vec!["hunter2hunter2"]);
        assert_eq!(one("DB_PASSWORD = s3cr3t!"), vec!["s3cr3t!"]);
        assert_eq!(one("GITHUB_TOKEN=abc123def456"), vec!["abc123def456"]);
        assert_eq!(one(r#"{"password": "p4ssw0rd-long"}"#), vec!["p4ssw0rd-long"]);
        assert_eq!(one("accessToken: 9f8e7d6c5b"), vec!["9f8e7d6c5b"]);
        assert_eq!(one("PASSWORD=1234"), vec!["1234"]);
    }

    #[test]
    fn assignment_wrapping_a_known_key_is_one_hit() {
        let k = "sk-proj-AbCd1234EfGh5678IjKl9012MnOp3456";
        let text = format!("OPENAI_API_KEY={k}");
        assert_eq!(one(&text), vec![k]);
    }

    #[test]
    fn bearer_header() {
        assert_eq!(
            one("Authorization: Bearer abcDEF123456ghiJKL789012mno"),
            vec!["abcDEF123456ghiJKL789012mno"]
        );
        assert!(one("Bearer short").is_empty());
    }

    #[test]
    fn plain_text_is_left_alone() {
        for t in [
            "The quick brown fox jumps over the lazy dog",
            "task-force-planning-document-version-2",
            "sk-learn-compatible-estimators-list",
            "sk-short",
            "AKIA is a prefix", // too short
            "AKIAIOSFODNN7EXAMPLEXTRA", // glued tail: not a 20-char key id
            "https://example.com/path?x=1",
            "max_tokens=4096",
            "tokenizer=bert-base-uncased",
            "token_limit = 100000",
            "password: required",
            "TOKEN=true",
            "PASSWORD=${DB_PASSWORD}",
            "API_KEY=<your-key-here>",
            "API_KEY=your_api_key_here",
            "SECRET=********",
            "token = self.get_token()",
            "if token == other_token {",
            "const key = process.env.API_KEY",
            "eyJ",
            "ghp_short",
            "sk_live_mode",
            "AIzaShort",
        ] {
            assert!(one(t).is_empty(), "false positive on {t:?}: {:?}", one(t));
        }
    }

    #[test]
    fn requires_a_word_boundary() {
        assert!(one("flask-ant-api03-Zk3FakeFakeFakeFakeFake_abcd").is_empty());
        assert!(one("xAKIAIOSFODNN7EXAMPLE").is_empty());
    }

    #[test]
    fn custom_words_and_patterns() {
        let d = Detector::new(false, &["MiEmpresa".into(), "*@acme.io".into(), " ".into(), "*".into(), "x".into()]);
        assert_eq!(hidden(&d, "visita miempresa.com hoy"), vec!["miempresa"]);
        assert_eq!(hidden(&d, "mail ana.perez@ACME.io ya"), vec!["ana.perez@ACME.io"]);
        // Degenerate patterns are ignored instead of hiding the whole screen.
        assert!(hidden(&d, "nothing to see x here").is_empty());
        // Built-ins off: known keys pass through.
        assert!(hidden(&d, "AKIAIOSFODNN7EXAMPLE").is_empty());
    }

    #[test]
    fn custom_and_builtin_overlaps_merge() {
        let d = Detector::new(true, &["AKIAIOSF".into()]);
        let h = d.find("id AKIAIOSFODNN7EXAMPLE");
        assert_eq!(h.len(), 1);
        assert_eq!((h[0].start, h[0].end), (3, 23));
    }

    #[test]
    fn several_secrets_on_one_line() {
        let text = "a=AKIAIOSFODNN7EXAMPLE b=ghp_1234567890abcdefghijABCDEFGHIJ123456";
        assert_eq!(one(text).len(), 2);
    }

    #[test]
    fn utf16_offsets_follow_non_bmp_characters() {
        // "🔑" is one char but two UTF-16 units; "é" is one of each.
        let chars: Vec<char> = "🔑 é AKIAIOSFODNN7EXAMPLE".chars().collect();
        let text: String = chars.iter().collect();
        let h = det().find(&text);
        assert_eq!(h.len(), 1);
        let (loc, len) = utf16_range(&chars, h[0].start, h[0].end);
        assert_eq!((h[0].start, h[0].end), (4, 24));
        assert_eq!((loc, len), (5, 20)); // 🔑 counts 2 units
    }
}
