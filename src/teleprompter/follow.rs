//! Voice follow: finds where you are in the script from what the speech recognizer
//! heard. Pure logic (no audio), so it is tested here.
//!
//! The recognizer sends its whole running hypothesis again and again ("uno", "uno dos",
//! "uno dos tres"…). We look only at its last few words and search for them near the
//! current position, so a misheard word, a skipped line or an ad-lib doesn't derail it,
//! and a common word ("de", "la") can't make it jump far.

/// How many of the latest heard words are matched.
const TAIL: usize = 6;
/// Search window around the current position, in words.
const BACK: usize = 12;
const AHEAD: usize = 40;

/// Lowercase, no accents or punctuation; inner spaces kept (commands are one token).
pub fn normalize(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'á' | 'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            c => c,
        };
        if c.is_alphanumeric() {
            out.push(c);
        } else if c.is_whitespace() && !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out
}

/// Heard text → normalized words; numbers the recognizer writes as digits ("20")
/// become words ("veinte") because scripts spell them out.
pub fn tokenize_heard(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let w = normalize(raw);
        if w.is_empty() {
            continue;
        }
        let digits: String = w.chars().filter(|c| !c.is_whitespace()).collect();
        match digits.parse::<u32>() {
            Ok(n) if digits.chars().all(|c| c.is_ascii_digit()) && n < 1000 => {
                out.extend(number_es(n).split_whitespace().map(str::to_string))
            }
            _ => out.push(w),
        }
    }
    out
}

/// Spanish words for 0..=999 ("veintiuno", "treinta y cinco", "ciento dos").
pub fn number_es(n: u32) -> String {
    const UNITS: [&str; 30] = [
        "cero", "uno", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho", "nueve", "diez", "once", "doce",
        "trece", "catorce", "quince", "dieciseis", "diecisiete", "dieciocho", "diecinueve", "veinte", "veintiuno",
        "veintidos", "veintitres", "veinticuatro", "veinticinco", "veintiseis", "veintisiete", "veintiocho",
        "veintinueve",
    ];
    const TENS: [&str; 10] =
        ["", "", "", "treinta", "cuarenta", "cincuenta", "sesenta", "setenta", "ochenta", "noventa"];
    const HUNDREDS: [&str; 10] = [
        "", "ciento", "doscientos", "trescientos", "cuatrocientos", "quinientos", "seiscientos", "setecientos",
        "ochocientos", "novecientos",
    ];
    match n {
        0..=29 => UNITS[n as usize].to_string(),
        30..=99 if n % 10 == 0 => TENS[(n / 10) as usize].to_string(),
        30..=99 => format!("{} y {}", TENS[(n / 10) as usize], UNITS[(n % 10) as usize]),
        100 => "cien".to_string(),
        101..=999 if n % 100 == 0 => HUNDREDS[(n / 100) as usize].to_string(),
        101..=999 => format!("{} {}", HUNDREDS[(n / 100) as usize], number_es(n % 100)),
        _ => n.to_string(),
    }
}

/// Same word, allowing plural/gender endings and one typo in longer words.
fn similar(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (la, lb) = (a.chars().count(), b.chars().count());
    if la >= 4 && lb >= 4 && la.abs_diff(lb) <= 3 && (a.starts_with(b) || b.starts_with(a)) {
        return true;
    }
    la >= 5 && lb >= 5 && la.abs_diff(lb) <= 1 && edit_distance(a, b) <= 1
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Tracks the next word to read.
#[derive(Debug, Clone, Default)]
pub struct Follower {
    words: Vec<String>,
    pos: usize,
}

impl Follower {
    pub fn new(words: Vec<String>) -> Self {
        Self { words, pos: 0 }
    }

    /// Index of the next word to read.
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// You scrolled by hand or started from somewhere else.
    pub fn set_pos(&mut self, pos: usize) {
        self.pos = pos.min(self.words.len());
    }

    pub fn set_words(&mut self, words: Vec<String>) {
        self.words = words;
        self.pos = self.pos.min(self.words.len());
    }

    /// Feeds the recognizer's current hypothesis. Returns the new position when it moved.
    pub fn hear(&mut self, hypothesis: &str) -> Option<usize> {
        let heard = tokenize_heard(hypothesis);
        let tail = &heard[heard.len().saturating_sub(TAIL)..];
        if tail.is_empty() || self.words.is_empty() {
            return None;
        }
        let last = tail.last().unwrap();
        let lo = self.pos.saturating_sub(BACK);
        let hi = (self.pos + AHEAD).min(self.words.len());

        // (score, distance, end)
        let mut best: Option<(usize, usize, usize)> = None;
        for end in lo..hi {
            if !similar(last, &self.words[end]) {
                continue;
            }
            let score = self.score(tail, end);
            let next = end + 1;
            let needed = if next < self.pos {
                // Going back (re-reading) needs a clear match: 3–4 words.
                tail.len().clamp(3, 4)
            } else if next <= self.pos + 3 {
                // Right where we are: one or two words are enough.
                tail.len().min(2)
            } else {
                // Jumping ahead (skipped a line): at least three words.
                3
            };
            if score < needed {
                continue;
            }
            let dist = next.abs_diff(self.pos);
            let better = match best {
                None => true,
                Some((s, d, _)) => score > s || (score == s && dist < d),
            };
            if better {
                best = Some((score, dist, end));
            }
        }
        let (_, _, end) = best?;
        let next = end + 1;
        if next == self.pos {
            return None;
        }
        self.pos = next;
        Some(next)
    }

    /// Longest common subsequence between `tail` and the script words that end at `end`
    /// (a little longer than the tail, to allow skipped words).
    fn score(&self, tail: &[String], end: usize) -> usize {
        let start = (end + 1).saturating_sub(tail.len() + 2);
        let window = &self.words[start..=end];
        let mut dp = vec![vec![0usize; window.len() + 1]; tail.len() + 1];
        for i in 1..=tail.len() {
            for j in 1..=window.len() {
                dp[i][j] = if similar(&tail[i - 1], &window[j - 1]) {
                    dp[i - 1][j - 1] + 1
                } else {
                    dp[i - 1][j].max(dp[i][j - 1])
                };
            }
        }
        dp[tail.len()][window.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn follower(text: &str) -> Follower {
        Follower::new(text.split_whitespace().map(normalize).collect())
    }

    #[test]
    fn normalizes_accents_and_punctuation() {
        assert_eq!(normalize("¿Más"), "mas");
        assert_eq!(normalize("Canción,"), "cancion");
        assert_eq!(normalize("cargo  run"), "cargo run");
        assert_eq!(normalize("—"), "");
    }

    #[test]
    fn digits_become_spanish_words() {
        assert_eq!(number_es(20), "veinte");
        assert_eq!(number_es(21), "veintiuno");
        assert_eq!(number_es(35), "treinta y cinco");
        assert_eq!(number_es(100), "cien");
        assert_eq!(number_es(102), "ciento dos");
        assert_eq!(tokenize_heard("En 20 minutos."), vec!["en", "veinte", "minutos"]);
    }

    #[test]
    fn advances_as_you_read() {
        let mut f = follower("mismo modelo mismo prompt dos agentes distintos uno termino rapido");
        assert_eq!(f.hear("Mismo"), Some(1));
        assert_eq!(f.hear("Mismo modelo"), Some(2));
        // "mismo" appears twice: the nearer one wins.
        assert_eq!(f.hear("Mismo modelo mismo"), Some(3));
        assert_eq!(f.hear("Mismo modelo mismo prompt dos agentes"), Some(6));
        // Same hypothesis again: no movement.
        assert_eq!(f.hear("Mismo modelo mismo prompt dos agentes"), None);
    }

    #[test]
    fn tolerates_misheard_and_inflected_words() {
        let mut f = follower("uno termino en veinte minutos el otro tardo el triple");
        f.set_pos(1);
        assert_eq!(f.hear("terminó en 20 minuto"), Some(5));
        assert_eq!(f.hear("terminó en 20 minuto el otro tardó"), Some(8));
    }

    #[test]
    fn skipping_a_line_needs_a_clear_match() {
        let mut f = follower(
            "hola a todos hoy vamos a ver algo nuevo primero instalamos rust despues creamos el proyecto con cargo",
        );
        // A lone common word far ahead does not jump.
        assert_eq!(f.hear("el"), None);
        // Three words of a later sentence do.
        assert_eq!(f.hear("creamos el proyecto"), Some(16));
    }

    #[test]
    fn re_reading_goes_back() {
        let mut f = follower("primero instalamos rust despues creamos el proyecto con cargo y lo corremos");
        f.set_pos(10);
        assert_eq!(f.hear("despues creamos el proyecto"), Some(7));
    }

    #[test]
    fn ignores_ad_libs() {
        let mut f = follower("bienvenidos al canal hoy probamos dos agentes");
        f.set_pos(3);
        assert_eq!(f.hear("bueno pues este"), None);
        assert_eq!(f.pos(), 3);
        assert_eq!(f.hear("bueno pues este hoy probamos"), Some(5));
    }
}
