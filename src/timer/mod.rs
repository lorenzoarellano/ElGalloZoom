//! On-screen stopwatch for timing agents (and anything else) on video.
//! Unlike the teleprompter, OBS captures it.
//!
//! ⌃⌥S start/pause · ⌃⌥R reset (twice if over a minute) · ⌃⌥L lap · ⌃⌥T show/hide.
//! The run (elapsed time, laps, visibility) is saved to timer_state.json on every
//! change, so a crash or restart never loses the measurement.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[cfg(target_os = "macos")]
mod mac;

use crate::config::{AppConfig, SharedState, TimerConfig, TimerFormat};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    StartPause,
    Reset,
    Lap,
    Toggle,
    /// Config changed: redraw if visible.
    Refresh,
    /// App launch: restore a saved run (and the panel if it was visible).
    Restore,
}

/// The measurement itself. Wall-clock based so it survives restarts.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Run {
    /// Time accumulated in finished running segments.
    pub accumulated_ms: u64,
    /// Unix ms when the current running segment started (None = paused/stopped).
    pub running_since: Option<u64>,
    /// Total elapsed ms at each lap mark.
    pub laps: Vec<u64>,
    pub visible: bool,
}

impl Run {
    pub fn running(&self) -> bool {
        self.running_since.is_some()
    }

    pub fn elapsed_at(&self, now_ms: u64) -> u64 {
        self.accumulated_ms + self.running_since.map_or(0, |t| now_ms.saturating_sub(t))
    }

    pub fn elapsed(&self) -> u64 {
        self.elapsed_at(now_ms())
    }

    pub fn start_pause_at(&mut self, now_ms: u64) {
        match self.running_since.take() {
            Some(t) => self.accumulated_ms += now_ms.saturating_sub(t),
            None => self.running_since = Some(now_ms),
        }
    }

    pub fn lap_at(&mut self, now_ms: u64) {
        let e = self.elapsed_at(now_ms);
        if e > 0 && self.laps.last() != Some(&e) {
            self.laps.push(e);
        }
    }

    pub fn reset(&mut self) {
        self.accumulated_ms = 0;
        self.running_since = None;
        self.laps.clear();
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);
static CONFIG: Mutex<Option<TimerConfig>> = Mutex::new(None);
static SHARED: OnceLock<Arc<Mutex<SharedState>>> = OnceLock::new();

/// Gives the stopwatch access to the app state (to save a dragged position)
/// and restores the last run.
pub fn init(state: Arc<Mutex<SharedState>>) {
    if let Ok(st) = state.lock() {
        set_config(&st.config.timer);
    }
    let _ = SHARED.set(state);
    command(Cmd::Restore);
}

pub fn set_config(cfg: &TimerConfig) {
    if let Ok(mut c) = CONFIG.lock() {
        *c = Some(cfg.clone());
    }
}

pub(crate) fn current_config() -> TimerConfig {
    CONFIG.lock().ok().and_then(|c| c.clone()).unwrap_or_default()
}

/// Applies `f` to the saved config (used when the panel is dragged to a new spot).
pub(crate) fn update_config(f: impl FnOnce(&mut TimerConfig)) {
    if let Some(shared) = SHARED.get() {
        if let Ok(mut st) = shared.lock() {
            f(&mut st.config.timer);
            st.config.save();
            set_config(&st.config.timer);
        }
    }
}

/// A copy of the current run, for the settings UI.
pub fn snapshot() -> Run {
    RUN.lock().ok().and_then(|r| r.clone()).unwrap_or_default()
}

pub(crate) fn with_run<T>(f: impl FnOnce(&mut Run) -> T) -> T {
    let mut guard = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let run = guard.get_or_insert_with(load_run);
    f(run)
}

fn state_path() -> Option<PathBuf> {
    AppConfig::config_path().and_then(|p| p.parent().map(|d| d.join("timer_state.json")))
}

fn load_run() -> Run {
    state_path()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_run(run: &Run) {
    if let (Some(p), Ok(json)) = (state_path(), serde_json::to_string_pretty(run)) {
        if let Some(dir) = p.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(p, json);
    }
}

#[cfg(target_os = "macos")]
pub use mac::command;

#[cfg(not(target_os = "macos"))]
pub fn command(_cmd: Cmd) {}

pub fn format_ms(ms: u64, f: TimerFormat) -> String {
    let total_s = ms / 1000;
    let (h, m, s) = (total_s / 3600, (total_s / 60) % 60, total_s % 60);
    let tenths = (ms / 100) % 10;
    match f {
        TimerFormat::MinSec => format!("{:02}:{:02}", total_s / 60, s),
        TimerFormat::HourMinSec => format!("{h:02}:{m:02}:{s:02}"),
        TimerFormat::Tenths if h > 0 => format!("{h}:{m:02}:{s:02}.{tenths}"),
        TimerFormat::Tenths => format!("{m:02}:{s:02}.{tenths}"),
    }
}

/// Plain-text summary for the video description / clipboard.
pub fn results_text(label: &str, run: &Run) -> String {
    let fmt = TimerFormat::HourMinSec;
    let name = if label.trim().is_empty() { "Cronómetro" } else { label.trim() };
    let mut out = format!("⏱ {name}: tiempo total {}", format_ms(run.elapsed(), fmt));
    let mut prev = 0;
    for (i, lap) in run.laps.iter().enumerate() {
        out.push_str(&format!(
            "\nVuelta {}: {} (+{})",
            i + 1,
            format_ms(*lap, fmt),
            format_ms(lap.saturating_sub(prev), fmt)
        ));
        prev = *lap;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let ms = 3_725_400; // 1h 2m 5.4s
        assert_eq!(format_ms(ms, TimerFormat::MinSec), "62:05");
        assert_eq!(format_ms(ms, TimerFormat::HourMinSec), "01:02:05");
        assert_eq!(format_ms(ms, TimerFormat::Tenths), "1:02:05.4");
        assert_eq!(format_ms(65_900, TimerFormat::Tenths), "01:05.9");
        assert_eq!(format_ms(0, TimerFormat::HourMinSec), "00:00:00");
    }

    #[test]
    fn start_pause_accumulates() {
        let mut r = Run::default();
        r.start_pause_at(1_000);
        assert!(r.running());
        assert_eq!(r.elapsed_at(4_000), 3_000);
        r.start_pause_at(4_000); // pause
        assert_eq!(r.elapsed_at(99_000), 3_000);
        r.start_pause_at(10_000); // resume
        assert_eq!(r.elapsed_at(12_500), 5_500);
    }

    #[test]
    fn laps_and_reset() {
        let mut r = Run::default();
        r.lap_at(500); // nothing measured yet
        assert!(r.laps.is_empty());
        r.start_pause_at(0);
        r.lap_at(2_000);
        r.lap_at(2_000); // duplicate ignored
        r.lap_at(5_000);
        assert_eq!(r.laps, vec![2_000, 5_000]);
        r.reset();
        assert_eq!(r, Run { visible: false, ..Run::default() });
    }

    #[test]
    fn results_lists_laps_with_deltas() {
        let r = Run { accumulated_ms: 90_000, laps: vec![30_000, 75_000], ..Run::default() };
        assert_eq!(
            results_text("Codex", &r),
            "⏱ Codex: tiempo total 00:01:30\nVuelta 1: 00:00:30 (+00:00:30)\nVuelta 2: 00:01:15 (+00:00:45)"
        );
    }
}
