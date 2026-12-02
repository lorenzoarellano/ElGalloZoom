//! "Cronómetro" settings tab: controls, laps, results and the look/position of the
//! on-screen stopwatch (same themes and placement editor as the keycast).

use crate::config::{AppConfig, TimerFormat};
use crate::keycast;
use crate::timer::{self, format_ms, results_text, Cmd};
use crate::ui_keycast::{look_editor, placement_editor, screen_mode_editor, section};
use eframe::egui::{self, Color32};
use std::time::{Duration, Instant};

const TEAL: Color32 = Color32::from_rgb(23, 190, 187);
const MINT: Color32 = Color32::from_rgb(212, 244, 221);
const MUTED: Color32 = Color32::from_rgb(136, 136, 136);
const TEXT: Color32 = Color32::from_rgb(240, 240, 240);

/// UI-only state.
#[derive(Default)]
pub struct TimerUi {
    edit_screen: Option<String>,
    confirm_reset: bool,
    copied_at: Option<Instant>,
}

/// Returns true when the config changed (caller saves it).
pub fn timer_panel(ui: &mut egui::Ui, cfg: &mut AppConfig, tui: &mut TimerUi) -> bool {
    let mut changed = false;
    let t = &mut cfg.timer;
    let run = timer::snapshot();
    let elapsed = run.elapsed();

    // ---------------------------------------------------------- readout + controls
    ui.horizontal(|ui| {
        let (dot, state) = if run.running() {
            (TEAL, "En marcha")
        } else if elapsed > 0 {
            (MUTED, "En pausa")
        } else {
            (MUTED, "Detenido")
        };
        ui.label(egui::RichText::new("●").color(dot));
        ui.label(egui::RichText::new(state).small().color(MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(format_ms(elapsed, t.format))
                    .monospace()
                    .size(30.0)
                    .color(TEXT),
            );
        });
    });

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let start_label = if run.running() { "⏸  Pausar" } else if elapsed > 0 { "▶  Reanudar" } else { "▶  Iniciar" };
        if ui
            .button(egui::RichText::new(start_label).color(TEAL))
            .on_hover_text("⌃⌥S")
            .clicked()
        {
            timer::command(Cmd::StartPause);
            tui.confirm_reset = false;
        }
        if ui.add_enabled(elapsed > 0, egui::Button::new("⚑  Vuelta")).on_hover_text("⌃⌥L").clicked() {
            timer::command(Cmd::Lap);
        }
        if tui.confirm_reset {
            if ui.button(egui::RichText::new("Sí, reiniciar").color(MINT)).clicked() {
                // The overlay asks for a second ⌃⌥R on long runs; send both.
                timer::command(Cmd::Reset);
                timer::command(Cmd::Reset);
                tui.confirm_reset = false;
            }
            if ui.button("Cancelar").clicked() {
                tui.confirm_reset = false;
            }
        } else if ui
            .add_enabled(elapsed > 0, egui::Button::new("⟲  Reiniciar"))
            .on_hover_text("⌃⌥R")
            .clicked()
        {
            if elapsed > 60_000 {
                tui.confirm_reset = true;
            } else {
                timer::command(Cmd::Reset);
            }
        }
        let vis_label = if run.visible { "Ocultar" } else { "Mostrar" };
        if ui.button(vis_label).on_hover_text("⌃⌥T").clicked() {
            timer::command(Cmd::Toggle);
        }
    });

    if !run.laps.is_empty() {
        ui.add_space(4.0);
        let mut prev = 0;
        for (i, lap) in run.laps.iter().enumerate() {
            ui.label(
                egui::RichText::new(format!(
                    "Vuelta {:>2}   {}   (+{})",
                    i + 1,
                    format_ms(*lap, TimerFormat::HourMinSec),
                    format_ms(lap.saturating_sub(prev), TimerFormat::HourMinSec)
                ))
                .monospace()
                .color(MUTED),
            );
            prev = *lap;
        }
    }

    ui.horizontal(|ui| {
        if ui
            .add_enabled(elapsed > 0, egui::Button::new("Copiar resultados"))
            .on_hover_text("Tiempo total y vueltas, listo para la descripción del video")
            .clicked()
        {
            ui.ctx().copy_text(results_text(&t.label, &run));
            tui.copied_at = Some(Instant::now());
        }
        if tui.copied_at.map_or(false, |c| c.elapsed() < Duration::from_secs(2)) {
            ui.label(egui::RichText::new("✓ copiado").small().color(TEAL));
        }
    });

    changed |= ui
        .checkbox(&mut t.enabled, "Atajos de teclado activos")
        .changed();
    ui.label(
        egui::RichText::new("⌃⌥S iniciar / pausar · ⌃⌥L vuelta · ⌃⌥R reiniciar · ⌃⌥T mostrar / ocultar")
            .small()
            .color(MUTED),
    );

    // ---------------------------------------------------------- content
    section(ui, "Contenido");
    egui::Grid::new("tm_content").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Etiqueta:");
        changed |= ui
            .add(egui::TextEdit::singleline(&mut t.label).hint_text("ej. CODEX (opcional)").desired_width(200.0))
            .changed();
        ui.end_row();

        ui.label("Formato:");
        egui::ComboBox::from_id_salt("tm_format")
            .selected_text(t.format.label())
            .show_ui(ui, |ui| {
                for f in TimerFormat::ALL {
                    changed |= ui.selectable_value(&mut t.format, f, f.label()).changed();
                }
            });
        ui.end_row();
    });
    changed |= ui
        .checkbox(&mut t.show_last_lap, "Mostrar la última vuelta junto al tiempo")
        .changed();
    changed |= ui
        .checkbox(&mut t.keep_awake, "Evitar que la Mac y la pantalla se duerman mientras corre")
        .changed();

    // ---------------------------------------------------------- look
    section(ui, "Tema");
    let (c, _) = look_editor(ui, "tm", &mut t.theme, &mut t.accent, &mut t.bg_opacity);
    changed |= c;

    // ---------------------------------------------------------- screen + placement
    section(ui, "Pantalla");
    let screens = keycast::connected_screens();
    changed |= screen_mode_editor(
        ui,
        "tm",
        &mut t.screen_mode,
        &mut t.fixed_screen,
        &screens,
        "La del cursor al mostrarlo",
    );

    section(ui, "Posición y tamaño");
    changed |= ui
        .checkbox(&mut t.locked, "Fijar posición (deja pasar los clics)")
        .on_hover_text("Desactívalo para arrastrar el cronómetro con el mouse; la posición se guarda sola")
        .changed();
    let (c, _) = placement_editor(
        ui,
        "tm",
        &mut t.default_placement,
        &mut t.per_screen,
        &mut tui.edit_screen,
        &screens,
    );
    changed |= c;

    if changed {
        timer::set_config(&cfg.timer);
        timer::command(Cmd::Refresh);
    }
    changed
}
