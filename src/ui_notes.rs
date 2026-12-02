//! "Notas" settings tab: edit the Markdown notes, step through them and style the panel.

use crate::config::AppConfig;
use crate::notes::{self, Cmd};
use eframe::egui::{self, Color32};
use std::path::PathBuf;
use std::time::SystemTime;

const TEAL: Color32 = Color32::from_rgb(23, 190, 187);
const MUTED: Color32 = Color32::from_rgb(136, 136, 136);

/// UI-only state: the editor buffer for the notes file.
#[derive(Default)]
pub struct NotesUi {
    buffer: String,
    loaded: Option<PathBuf>,
    mtime: Option<SystemTime>,
    dirty: bool,
    error: Option<String>,
}

impl NotesUi {
    /// Loads the file when it is a different one, or changed on disk and we have no edits.
    fn sync(&mut self, path: &PathBuf) {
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
        }
    }

    fn save(&mut self, path: &PathBuf) {
        match std::fs::write(path, &self.buffer) {
            Ok(()) => {
                self.dirty = false;
                self.error = None;
                self.mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                notes::command(Cmd::Refresh);
            }
            Err(e) => self.error = Some(format!("No se pudo guardar: {e}")),
        }
    }
}

/// Returns true when the config changed (caller saves it).
pub fn notes_panel(ui: &mut egui::Ui, cfg: &mut AppConfig, nui: &mut NotesUi) -> bool {
    let mut changed = false;
    let n = &mut cfg.notes;

    changed |= ui
        .checkbox(&mut n.enabled, "Activar notas privadas")
        .changed();
    ui.label(
        egui::RichText::new("Tú las ves en pantalla; OBS y las grabaciones no las capturan.")
            .small()
            .color(MUTED),
    );

    ui.add_enabled_ui(n.enabled, |ui| {
        // ---------------------------------------------------------- controls
        section(ui, "Control");
        let (visible, idx, total) = notes::status();
        ui.horizontal(|ui| {
            if ui.button("◀").on_hover_text("Paso anterior (⌃⌥←)").clicked() {
                notes::command(Cmd::Prev);
            }
            let label = if visible { "Ocultar panel" } else { "Mostrar panel" };
            if ui.button(label).on_hover_text("⌃⌥N").clicked() {
                notes::command(Cmd::Toggle);
            }
            if ui.button("▶").on_hover_text("Paso siguiente (⌃⌥→)").clicked() {
                notes::command(Cmd::Next);
            }
            if total > 0 {
                ui.label(
                    egui::RichText::new(format!("Paso {} / {}", idx + 1, total))
                        .monospace()
                        .color(TEAL),
                );
            }
        });
        ui.label(
            egui::RichText::new("Atajos: ⌃⌥→ siguiente · ⌃⌥← anterior · ⌃⌥N mostrar / ocultar. Arrastra el panel para moverlo.")
                .small()
                .color(MUTED),
        );

        // ---------------------------------------------------------- file
        section(ui, "Archivo");
        ui.horizontal(|ui| {
            ui.label("Ruta:");
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut n.file)
                        .hint_text("vacío = notes.md de EGZ (o ~/videos/ep12.md)")
                        .desired_width(f32::INFINITY),
                )
                .changed();
        });
        let path = notes::resolve_path(n);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(path.to_string_lossy()).small().color(MUTED));
        });
        ui.horizontal(|ui| {
            if ui.small_button("Abrir en mi editor").clicked() {
                let _ = std::process::Command::new("open").arg(&path).spawn();
            }
            if ui.small_button("Mostrar en Finder").clicked() {
                let _ = std::process::Command::new("open").arg("-R").arg(&path).spawn();
            }
        });

        // ---------------------------------------------------------- editor
        section(ui, "Editor");
        nui.sync(&path);
        let edit = ui.add(
            egui::TextEdit::multiline(&mut nui.buffer)
                .code_editor()
                .desired_rows(12)
                .desired_width(f32::INFINITY),
        );
        if edit.changed() {
            nui.dirty = true;
        }
        if nui.dirty && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            nui.save(&path);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(nui.dirty, egui::Button::new("Guardar (⌘S)"))
                .clicked()
            {
                nui.save(&path);
            }
            if ui
                .add_enabled(nui.dirty, egui::Button::new("Descartar cambios"))
                .clicked()
            {
                nui.loaded = None;
                nui.dirty = false;
            }
            if nui.dirty {
                ui.label(egui::RichText::new("● sin guardar").small().color(TEAL));
            }
        });
        if let Some(err) = &nui.error {
            ui.colored_label(Color32::from_rgb(214, 34, 70), err);
        }
        ui.label(
            egui::RichText::new("Cada # o ## (o una línea ---) empieza un paso. Usa - para viñetas, `código` y **negrita**.")
                .small()
                .color(MUTED),
        );

        // ---------------------------------------------------------- look
        section(ui, "Apariencia");
        egui::Grid::new("notes_look").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Tamaño de letra:");
            changed |= ui
                .add(egui::Slider::new(&mut n.font_size, 12.0..=32.0).suffix(" pt").step_by(1.0))
                .changed();
            ui.end_row();

            ui.label("Ancho del panel:");
            changed |= ui
                .add(egui::Slider::new(&mut n.width, 260.0..=720.0).suffix(" pt").step_by(10.0))
                .changed();
            ui.end_row();

            ui.label("Opacidad del fondo:");
            let mut pct = (n.opacity * 100.0).round();
            if ui.add(egui::Slider::new(&mut pct, 50.0..=100.0).suffix("%")).changed() {
                n.opacity = pct / 100.0;
                changed = true;
            }
            ui.end_row();
        });
        changed |= ui
            .checkbox(&mut n.show_next, "Mostrar el siguiente paso al final")
            .changed();
    });

    if changed {
        notes::set_config(&cfg.notes);
        notes::command(Cmd::Refresh);
    }
    changed
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(title.to_uppercase()).small().strong().color(TEAL));
    ui.add_space(2.0);
}
