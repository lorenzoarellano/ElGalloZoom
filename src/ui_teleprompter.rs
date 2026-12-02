//! "Teleprompter" settings tab: script file, rules for your AI, reading, reading line,
//! colors, helpers and panel. Every change applies live to the panel.

use crate::config::{AppConfig, LineStyle, ScrollMode, TeleprompterConfig, TpFilter, TpPalette, VOICE_LOCALES};
use crate::teleprompter::{self, script, Cmd, MicInfo, WPM_RANGE};
use eframe::egui::{self, Color32};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

const TEAL: Color32 = Color32::from_rgb(23, 190, 187);
const MUTED: Color32 = Color32::from_rgb(136, 136, 136);
const BUNDLED_FONT: &str = "Atkinson Hyperlegible (incluida)";

/// UI-only state: editor buffer, cached script stats, font list.
#[derive(Default)]
pub struct TeleprompterUi {
    buffer: String,
    loaded: Option<PathBuf>,
    mtime: Option<SystemTime>,
    dirty: bool,
    error: Option<String>,
    /// (words, estimated seconds at the cached wpm, blocks, wpm)
    stats: Option<(u32, f32, usize, f32)>,
    fonts: Option<Vec<String>>,
    show_rules: bool,
    copied_at: Option<Instant>,
    /// Connected microphones, refreshed every couple of seconds (plug in / unplug).
    mics: Vec<MicInfo>,
    mics_at: Option<Instant>,
}

impl TeleprompterUi {
    /// Loads the file when it is a different one, or changed on disk and we have no edits.
    fn sync(&mut self, path: &PathBuf, wpm: f32) {
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let other_file = self.loaded.as_ref() != Some(path);
        if other_file || (!self.dirty && mtime != self.mtime) {
            match std::fs::read_to_string(path) {
                Ok(text) => {
                    self.buffer = text;
                    self.error = None;
                }
                Err(e) => {
                    self.buffer.clear();
                    self.error = Some(format!("No se pudo leer el archivo: {e}"));
                }
            }
            self.loaded = Some(path.clone());
            self.mtime = mtime;
            self.dirty = false;
            self.stats = None;
        }
        if self.stats.map_or(true, |s| s.3 != wpm) {
            let s = script::parse(&self.buffer);
            self.stats = Some((s.total_words(), s.estimate_secs(wpm), s.blocks.len(), wpm));
        }
    }

    fn save(&mut self, path: &PathBuf) {
        match std::fs::write(path, &self.buffer) {
            Ok(()) => {
                self.dirty = false;
                self.error = None;
                self.stats = None;
                self.mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                teleprompter::command(Cmd::Refresh);
            }
            Err(e) => self.error = Some(format!("No se pudo guardar: {e}")),
        }
    }
}

/// Returns true when the config changed (caller saves it).
pub fn teleprompter_panel(ui: &mut egui::Ui, cfg: &mut AppConfig, tui: &mut TeleprompterUi) -> bool {
    let mut changed = false;
    let mut open_path: Option<PathBuf> = None;
    let t = &mut cfg.teleprompter;

    changed |= ui.checkbox(&mut t.enabled, "Activar teleprompter").changed();
    ui.label(
        egui::RichText::new("Tú lo ves en pantalla; OBS y las grabaciones no lo capturan. Nunca le quita el foco a la app que estás usando.")
            .small()
            .color(MUTED),
    );

    ui.add_enabled_ui(t.enabled, |ui| {
        // ---------------------------------------------------------- control
        section(ui, "Control");
        let st = teleprompter::status();
        ui.horizontal(|ui| {
            let label = if st.visible { "Ocultar" } else { "Mostrar" };
            if ui.button(label).on_hover_text("⌃⌥N").clicked() {
                teleprompter::command(Cmd::Toggle);
            }
            if ui.button("⏮").on_hover_text("Bloque anterior (⌃⌥←)").clicked() {
                teleprompter::command(Cmd::PrevBlock);
            }
            let play = match (st.playing, t.scroll_mode) {
                (true, ScrollMode::Voice) => "⏸ Apagar micrófono",
                (false, ScrollMode::Voice) => "🎙 Escuchar",
                (true, _) => "⏸ Pausa",
                (false, _) => "▶ Play",
            };
            if ui.button(play).on_hover_text("⌃⌥Espacio").clicked() {
                teleprompter::command(Cmd::PlayPause);
            }
            if ui.button("⏭").on_hover_text("Bloque siguiente (⌃⌥→)").clicked() {
                teleprompter::command(Cmd::NextBlock);
            }
            if st.visible && st.blocks > 0 {
                ui.label(
                    egui::RichText::new(format!("Bloque {} / {}", st.block + 1, st.blocks))
                        .monospace()
                        .color(TEAL),
                );
            }
        });
        ui.label(
            egui::RichText::new(
                "⌃⌥Espacio play/pausa · ⌃⌥↑↓ velocidad · ⌃⌥→← bloque · ⌃⌥C copiar comando · ⌃⌥H indicaciones · ⌃⌥N mostrar/ocultar.\nPasa el mouse por el panel para ver su barra; arrástralo desde la barra o desde los tiempos de abajo.",
            )
            .small()
            .color(MUTED),
        );

        // ---------------------------------------------------------- script
        section(ui, "Guion");
        let path = teleprompter::resolve_path(t);
        tui.sync(&path, t.wpm);
        ui.horizontal(|ui| {
            if ui.button("📂 Abrir…").clicked() {
                teleprompter::pick_and_open();
            }
            if ui.small_button("Abrir en mi editor").clicked() {
                let _ = std::process::Command::new("open").arg(&path).spawn();
            }
            if ui.small_button("Mostrar en Finder").clicked() {
                let _ = std::process::Command::new("open").arg("-R").arg(&path).spawn();
            }
        });
        ui.label(egui::RichText::new(path.to_string_lossy()).small().color(MUTED));
        if let Some((words, secs, blocks, _)) = tui.stats {
            ui.label(
                egui::RichText::new(format!(
                    "{blocks} bloques · {words} palabras · duración estimada {} a {} ppm",
                    fmt_secs(secs),
                    t.wpm.round()
                ))
                .small()
                .color(TEAL),
            );
        }
        let recent: Vec<String> = t.recent.iter().filter(|r| Path::new(r) != path).take(6).cloned().collect();
        if !recent.is_empty() {
            ui.label(egui::RichText::new("Recientes:").small());
            for r in recent {
                let name = Path::new(&r).file_name().map_or(r.clone(), |n| n.to_string_lossy().into_owned());
                if ui.small_button(name).on_hover_text(&r).clicked() {
                    open_path = Some(PathBuf::from(r));
                }
            }
        }
        ui.label(
            egui::RichText::new("También puedes arrastrar un .md sobre el panel. Si el archivo cambia, el panel se actualiza solo sin perder tu lugar.")
                .small()
                .color(MUTED),
        );

        // ---------------------------------------------------------- rules
        section(ui, "Reglas para tu IA");
        ui.horizontal(|ui| {
            if ui.button("Ver reglas").clicked() {
                tui.show_rules = true;
            }
            if ui.button("📋 Copiar reglas para IA").clicked() {
                ui.ctx().copy_text(teleprompter::rules_text());
                tui.copied_at = Some(Instant::now());
            }
            if tui.copied_at.map_or(false, |at| at.elapsed().as_secs_f32() < 2.0) {
                ui.label(egui::RichText::new("✓ Copiadas").color(TEAL));
                ui.ctx().request_repaint();
            }
        });
        ui.label(
            egui::RichText::new("Pégalas en la IA que te escribe los guiones: incluyen el formato, buenas prácticas y un ejemplo completo.")
                .small()
                .color(MUTED),
        );

        // ---------------------------------------------------------- editor
        egui::CollapsingHeader::new(egui::RichText::new("EDITOR RÁPIDO").small().strong().color(TEAL))
            .id_salt("tp_editor")
            .show(ui, |ui| {
                let edit = ui.add(
                    egui::TextEdit::multiline(&mut tui.buffer)
                        .code_editor()
                        .desired_rows(12)
                        .desired_width(f32::INFINITY),
                );
                if edit.changed() {
                    tui.dirty = true;
                }
                if tui.dirty && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
                    tui.save(&path);
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(tui.dirty, egui::Button::new("Guardar (⌘S)")).clicked() {
                        tui.save(&path);
                    }
                    if ui.add_enabled(tui.dirty, egui::Button::new("Descartar cambios")).clicked() {
                        tui.loaded = None;
                        tui.dirty = false;
                    }
                    if tui.dirty {
                        ui.label(egui::RichText::new("● sin guardar").small().color(TEAL));
                    }
                });
            });
        if let Some(err) = &tui.error {
            ui.colored_label(Color32::from_rgb(214, 34, 70), err);
        }

        // ---------------------------------------------------------- advance mode
        section(ui, "Modo de avance");
        ui.horizontal(|ui| {
            changed |= ui
                .radio_value(&mut t.scroll_mode, ScrollMode::Speed, "⏩ Velocidad fija")
                .on_hover_text("Avanza solo a las palabras por minuto que elijas.")
                .changed();
            changed |= ui
                .radio_value(&mut t.scroll_mode, ScrollMode::Voice, "🎙 Sigue mi voz")
                .on_hover_text("Escucha lo que dices y avanza contigo; se detiene cuando te callas.")
                .changed();
        });
        if t.scroll_mode == ScrollMode::Voice {
            if tui.mics_at.map_or(true, |at| at.elapsed().as_secs() >= 2) {
                tui.mics = teleprompter::list_mics();
                tui.mics_at = Some(Instant::now());
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
            }
            egui::Grid::new("tp_voice").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                ui.label("Micrófono:");
                let default_name = tui
                    .mics
                    .iter()
                    .find(|m| m.is_default)
                    .map_or("ninguno".to_string(), |m| m.name.clone());
                let selected = if t.mic.is_empty() {
                    format!("Predeterminado del sistema ({default_name})")
                } else {
                    match tui.mics.iter().find(|m| m.id == t.mic) {
                        Some(m) => m.name.clone(),
                        None => "⚠ desconectado (usaré el predeterminado)".to_string(),
                    }
                };
                egui::ComboBox::from_id_salt("tp_mic").selected_text(selected).width(260.0).show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut t.mic, String::new(), format!("Predeterminado del sistema ({default_name})"))
                        .changed();
                    for m in &tui.mics {
                        let label = if m.is_default { format!("{} ★", m.name) } else { m.name.clone() };
                        changed |= ui.selectable_value(&mut t.mic, m.id.clone(), label).changed();
                    }
                });
                ui.end_row();

                ui.label("Idioma:");
                let current = VOICE_LOCALES
                    .iter()
                    .find(|(id, _)| *id == t.voice_locale)
                    .map_or(t.voice_locale.clone(), |(_, name)| name.to_string());
                egui::ComboBox::from_id_salt("tp_locale").selected_text(current).width(260.0).show_ui(ui, |ui| {
                    for (id, name) in VOICE_LOCALES {
                        changed |= ui.selectable_value(&mut t.voice_locale, id.to_string(), name).changed();
                    }
                });
                ui.end_row();
            });
            ui.label(
                egui::RichText::new(format!(
                    "{} micrófono(s) detectado(s): integrados, USB, Bluetooth, iPhone y virtuales. La lista se actualiza sola al conectar o desconectar.",
                    tui.mics.len()
                ))
                .small()
                .color(MUTED),
            );
            let note = teleprompter::voice_note();
            if !note.is_empty() {
                let color = if teleprompter::status().listening { TEAL } else { Color32::from_rgb(245, 166, 35) };
                ui.label(egui::RichText::new(format!("🎙 {note}")).small().color(color));
            }
            ui.label(
                egui::RichText::new("Pulsa ▶ (o ⌃⌥Espacio) para encender el micrófono. La primera vez macOS te pedirá permiso de Micrófono y de Reconocimiento de voz. El reconocimiento se hace en tu Mac, sin internet.")
                    .small()
                    .color(MUTED),
            );
        }

        // ---------------------------------------------------------- reading
        section(ui, "Lectura");
        egui::Grid::new("tp_reading").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Velocidad:");
            changed |= ui
                .add(egui::Slider::new(&mut t.wpm, WPM_RANGE.0..=WPM_RANGE.1).suffix(" ppm").step_by(5.0))
                .on_hover_text("Palabras por minuto. Hablando natural en español: 140–160.")
                .changed();
            ui.end_row();

            ui.label("Tamaño de letra:");
            changed |= ui.add(egui::Slider::new(&mut t.font_px, 18.0..=110.0).suffix(" px").step_by(1.0)).changed();
            ui.end_row();

            ui.label("Fuente:");
            let fonts = tui.fonts.get_or_insert_with(teleprompter::system_font_families);
            let current = if t.font_family.is_empty() { BUNDLED_FONT.to_string() } else { t.font_family.clone() };
            egui::ComboBox::from_id_salt("tp_font").selected_text(current).width(220.0).show_ui(ui, |ui| {
                changed |= ui.selectable_value(&mut t.font_family, String::new(), BUNDLED_FONT).changed();
                for f in fonts.iter() {
                    changed |= ui.selectable_value(&mut t.font_family, f.clone(), f).changed();
                }
            });
            ui.end_row();

            ui.label("Interlineado:");
            changed |= ui.add(egui::Slider::new(&mut t.line_height, 1.0..=2.4).step_by(0.05)).changed();
            ui.end_row();

            ui.label("Ancho de línea:");
            changed |= ui
                .add(egui::Slider::new(&mut t.text_chars, 20.0..=80.0).suffix(" caracteres").step_by(1.0))
                .on_hover_text("Líneas cortas (35–45) mueven menos los ojos y se nota menos en cámara.")
                .changed();
            ui.end_row();
        });
        changed |= ui.checkbox(&mut t.center_text, "Centrar el texto").changed();
        changed |= ui.checkbox(&mut t.countdown, "Cuenta regresiva 3-2-1 al dar play").changed();

        // ---------------------------------------------------------- reading line
        section(ui, "Línea de lectura");
        egui::Grid::new("tp_line").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Estilo:");
            egui::ComboBox::from_id_salt("tp_line_style").selected_text(t.line_style.label()).show_ui(ui, |ui| {
                for s in LineStyle::ALL {
                    changed |= ui.selectable_value(&mut t.line_style, s, s.label()).changed();
                }
            });
            ui.end_row();

            ui.label("Color:");
            changed |= hex_color(ui, &mut t.colors.line);
            ui.end_row();

            ui.label("Grosor:");
            changed |= ui.add(egui::Slider::new(&mut t.line_thickness, 1.0..=10.0).suffix(" px").step_by(1.0)).changed();
            ui.end_row();

            ui.label("Posición:");
            let mut pct = (t.line_pos * 100.0).round();
            if ui
                .add(egui::Slider::new(&mut pct, 15.0..=70.0).suffix(" % desde arriba"))
                .on_hover_text("Más arriba = tu mirada queda más cerca de la cámara.")
                .changed()
            {
                t.line_pos = pct / 100.0;
                changed = true;
            }
            ui.end_row();

            ui.label("Texto fuera de la línea:");
            let mut pct = (t.dim * 100.0).round();
            if ui
                .add(egui::Slider::new(&mut pct, 15.0..=100.0).suffix(" % de opacidad"))
                .on_hover_text("Más bajo = el resto del texto se desvanece más y la línea actual resalta.")
                .changed()
            {
                t.dim = pct / 100.0;
                changed = true;
            }
            ui.end_row();
        });

        // ---------------------------------------------------------- colors
        section(ui, "Colores");
        ui.horizontal_wrapped(|ui| {
            ui.label("Tema:");
            for (name, palette) in TpPalette::presets() {
                let selected = t.colors == palette;
                if ui.selectable_label(selected, name).clicked() && !selected {
                    t.colors = palette;
                    changed = true;
                }
            }
        });
        egui::Grid::new("tp_colors").num_columns(4).spacing([12.0, 6.0]).show(ui, |ui| {
            let c = &mut t.colors;
            let rows: [(&str, &mut String, &str, &mut String); 5] = [
                ("Fondo", &mut c.bg, "Texto", &mut c.text),
                ("Énfasis", &mut c.emphasis, "Pausas ‖", &mut c.pause),
                ("🎥 Cámara", &mut c.cam, "🖥 Pantalla", &mut c.screen),
                ("Indicaciones", &mut c.cue, "Comandos", &mut c.code_text),
                ("Fondo comandos", &mut c.code_bg, "Línea de lectura", &mut c.line),
            ];
            for (a, va, b, vb) in rows {
                ui.label(a);
                changed |= hex_color(ui, va);
                ui.label(b);
                changed |= hex_color(ui, vb);
                ui.end_row();
            }
        });
        ui.label(
            egui::RichText::new("Por defecto: texto blanco cálido sobre gris muy oscuro (sin blanco puro, que deslumbra) y cada color marca una sola cosa, siempre acompañado de un icono o forma.")
                .small()
                .color(MUTED),
        );

        // ---------------------------------------------------------- helpers
        section(ui, "Ayudas");
        changed |= ui.checkbox(&mut t.show_cues, "Mostrar indicaciones de OBS y listas (⌃⌥H)").changed();
        changed |= ui.checkbox(&mut t.show_progress, "Barra de progreso").changed();
        changed |= ui.checkbox(&mut t.show_block_time, "Tiempo del bloque (avisa si te pasas)").changed();
        changed |= ui.checkbox(&mut t.show_remaining, "Tiempo restante estimado").changed();
        ui.horizontal(|ui| {
            ui.label("Mostrar:");
            for f in TpFilter::ALL {
                changed |= ui.selectable_value(&mut t.filter, f, f.label()).changed();
            }
        });

        // ---------------------------------------------------------- panel
        section(ui, "Panel");
        egui::Grid::new("tp_panel").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Opacidad del fondo:");
            let mut pct = (t.opacity * 100.0).round();
            if ui.add(egui::Slider::new(&mut pct, 30.0..=100.0).suffix("%")).changed() {
                t.opacity = pct / 100.0;
                changed = true;
            }
            ui.end_row();

            ui.label("Ancho:");
            changed |= ui.add(egui::Slider::new(&mut t.panel_w, 280.0..=1600.0).suffix(" pt").step_by(10.0)).changed();
            ui.end_row();

            ui.label("Alto:");
            changed |= ui.add(egui::Slider::new(&mut t.panel_h, 160.0..=1200.0).suffix(" pt").step_by(10.0)).changed();
            ui.end_row();
        });
        ui.horizontal(|ui| {
            if ui.button("Centrar arriba (bajo la cámara)").clicked() {
                teleprompter::command(Cmd::ResetPosition);
            }
            if ui.button("Restablecer apariencia").clicked() {
                reset_look(t);
                changed = true;
            }
        });
    });

    if tui.show_rules {
        let mut open = true;
        egui::Window::new("Reglas para tu IA")
            .open(&mut open)
            .default_size([460.0, 520.0])
            .show(ui.ctx(), |ui| {
                if ui.button("📋 Copiar").clicked() {
                    ui.ctx().copy_text(teleprompter::rules_text());
                    tui.copied_at = Some(Instant::now());
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.label(egui::RichText::new(teleprompter::rules_text()).monospace().small());
                });
            });
        tui.show_rules = open;
    }

    if let Some(p) = open_path {
        // Saved through the shared state below, then the panel reloads.
        let s = p.to_string_lossy().into_owned();
        t_open(&mut cfg.teleprompter, &s);
        changed = true;
    }

    if changed {
        teleprompter::set_config(&cfg.teleprompter);
        teleprompter::command(Cmd::Refresh);
    }
    changed
}

/// Switches script (the caller holds the config lock, so no `update_config` here).
fn t_open(t: &mut TeleprompterConfig, path: &str) {
    t.file = path.to_string();
    t.recent.retain(|r| r != path);
    t.recent.insert(0, path.to_string());
    t.recent.truncate(8);
}

/// Look back to defaults; keeps the file, recent list, speed and panel size.
fn reset_look(t: &mut TeleprompterConfig) {
    let d = TeleprompterConfig::default();
    t.font_px = d.font_px;
    t.font_family = d.font_family;
    t.line_height = d.line_height;
    t.text_chars = d.text_chars;
    t.center_text = d.center_text;
    t.line_style = d.line_style;
    t.line_pos = d.line_pos;
    t.line_thickness = d.line_thickness;
    t.dim = d.dim;
    t.colors = d.colors;
    t.opacity = d.opacity;
}

fn fmt_secs(s: f32) -> String {
    let s = s.round() as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Color button bound to a "#RRGGBB" string.
fn hex_color(ui: &mut egui::Ui, hex: &mut String) -> bool {
    let mut rgb = parse_hex(hex).unwrap_or([255, 255, 255]);
    let changed = ui.color_edit_button_srgb(&mut rgb).changed();
    if changed {
        *hex = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
    }
    changed
}

fn parse_hex(hex: &str) -> Option<[u8; 3]> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(title.to_uppercase()).small().strong().color(TEAL));
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        assert_eq!(parse_hex("#17BEBB"), Some([0x17, 0xBE, 0xBB]));
        assert_eq!(parse_hex("ede6d6"), Some([0xED, 0xE6, 0xD6]));
        assert_eq!(parse_hex("#fff"), None);
    }
}
