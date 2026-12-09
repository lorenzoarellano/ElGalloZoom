//! "Censura" settings tab: turns the live secret censor on/off, shows the Screen
//! Recording permission, and edits the look, scan speed and custom patterns.

use crate::censor::{self, Cmd};
use crate::config::{AppConfig, CensorConfig, CensorStyle};
use crate::ui_keycast::section;
use eframe::egui::{self, Color32};
use std::time::{Duration, Instant};

const TEAL: Color32 = Color32::from_rgb(23, 190, 187);
const MUTED: Color32 = Color32::from_rgb(136, 136, 136);
const OK: Color32 = Color32::from_rgb(80, 210, 120);
const BAD: Color32 = Color32::from_rgb(220, 90, 90);

/// Harmless fake keys to paste into a terminal or editor to see the censor work.
const TEST_TEXT: &str = "OPENAI_API_KEY=sk-proj-FAKE1234abcd5678EFGH9012ijkl3456\n\
GITHUB_TOKEN=ghp_FAKE1234567890abcdefghijABCDEFGH12\n\
AWS_ACCESS_KEY_ID=AKIAFAKEFAKEFAKE1234\n\
STRIPE=sk_live_FAKE51HabcDEFghiJKLmno";

/// UI-only state.
pub struct CensorUi {
    new_entry: String,
    access: bool,
    access_checked: Option<Instant>,
    copied_at: Option<Instant>,
}

impl Default for CensorUi {
    fn default() -> Self {
        Self { new_entry: String::new(), access: false, access_checked: None, copied_at: None }
    }
}

/// Returns true when the config changed (caller saves it).
pub fn censor_panel(ui: &mut egui::Ui, cfg: &mut AppConfig, cui: &mut CensorUi) -> bool {
    let mut changed = false;
    let c = &mut cfg.censor;
    let status = censor::status();

    // The permission check is cheap but not free: refresh it about once a second.
    if cui.access_checked.map_or(true, |t| t.elapsed() > Duration::from_secs(1)) {
        cui.access = censor::screen_access_granted();
        cui.access_checked = Some(Instant::now());
    }

    // ---------------------------------------------------------- on / off
    ui.horizontal(|ui| {
        changed |= ui
            .checkbox(&mut c.active, "Censurar secretos en pantalla")
            .on_hover_text("⌃⌥X en cualquier momento")
            .changed();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (dot, text) = if c.active && status.running && status.error.is_none() {
                (OK, format!("Vigilando · {} oculto(s) · {} ms", status.boxes, status.last_ms))
            } else if c.active {
                (BAD, "Sin vigilar".to_string())
            } else {
                (MUTED, "Apagado".to_string())
            };
            ui.label(egui::RichText::new(text).small().color(MUTED));
            ui.label(egui::RichText::new("●").color(dot));
        });
    });
    if c.active {
        if let Some(e) = &status.error {
            ui.label(egui::RichText::new(format!("⚠ {e}")).small().color(BAD));
        }
    }
    changed |= ui
        .checkbox(&mut c.hotkey_enabled, "Atajo global ⌃⌥X activo")
        .on_hover_text("Activa / desactiva la censura al instante, también desde el menú de la barra")
        .changed();
    ui.label(
        egui::RichText::new(
            "100% local: la pantalla se lee con Apple Vision en este Mac; nada sale a internet.",
        )
        .small()
        .color(MUTED),
    );

    // ---------------------------------------------------------- permission
    section(ui, "Permiso de Grabación de pantalla");
    ui.horizontal(|ui| {
        if cui.access {
            ui.label(egui::RichText::new("● Concedido").color(OK));
        } else {
            ui.label(egui::RichText::new("● Falta el permiso").color(BAD));
            if ui.button(egui::RichText::new("Solicitar permiso").color(TEAL)).clicked() {
                censor::request_screen_access();
                cui.access_checked = None;
            }
            if ui.button("Abrir Configuración del Sistema").clicked() {
                censor::open_screen_recording_settings();
            }
        }
    });
    if !cui.access {
        ui.label(
            egui::RichText::new(
                "Actívalo para ELGalloZoom (o para la Terminal si lo ejecutas con cargo run) en \
                 Privacidad y seguridad → Grabación de pantalla y audio del sistema. \
                 macOS puede pedir reiniciar la app.",
            )
            .small()
            .color(MUTED),
        );
    }

    // ---------------------------------------------------------- look
    section(ui, "Estilo");
    egui::Grid::new("cs_look").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Tapar con:");
        egui::ComboBox::from_id_salt("cs_style")
            .selected_text(c.style.label())
            .show_ui(ui, |ui| {
                for s in CensorStyle::ALL {
                    changed |= ui.selectable_value(&mut c.style, s, s.label()).changed();
                }
            });
        ui.end_row();

        ui.label("Margen:");
        changed |= ui
            .add(egui::Slider::new(&mut c.padding, 0.0..=16.0).suffix(" pt").step_by(1.0))
            .on_hover_text("Espacio extra alrededor de cada secreto")
            .changed();
        ui.end_row();
    });
    ui.add_enabled_ui(c.style == CensorStyle::Solid, |ui| {
        changed |= ui.checkbox(&mut c.show_label, "Escribir «OCULTO» en las cajas").changed();
    });
    if c.style == CensorStyle::Blur {
        ui.label(
            egui::RichText::new("El difuminado se oscurece mucho a propósito: nunca deja leer el secreto.")
                .small()
                .color(MUTED),
        );
    }

    // ---------------------------------------------------------- speed
    section(ui, "Rendimiento");
    let mut ms = c.interval_ms;
    egui::Grid::new("cs_perf").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Revisar cada:");
        if ui
            .add(
                egui::Slider::new(&mut ms, CensorConfig::INTERVAL_RANGE)
                    .suffix(" ms")
                    .step_by(50.0),
            )
            .on_hover_text("Menos ms = reacciona antes, pero usa más CPU")
            .changed()
        {
            c.interval_ms = ms;
            changed = true;
        }
        ui.end_row();
    });
    changed |= ui
        .checkbox(&mut c.accurate, "Reconocimiento preciso (más lento, mejor con letra pequeña)")
        .changed();

    // ---------------------------------------------------------- patterns
    section(ui, "Qué se oculta");
    changed |= ui
        .checkbox(&mut c.builtin, "Claves y tokens conocidos")
        .changed();
    ui.label(
        egui::RichText::new(
            "Anthropic, OpenAI, GitHub, AWS, Stripe, Google, JWT y valores de API_KEY= / SECRET= / \
             TOKEN= / PASSWORD= (.env, JSON, YAML).",
        )
        .small()
        .color(MUTED),
    );

    ui.add_space(6.0);
    ui.label("Palabras o patrones propios:");
    ui.label(
        egui::RichText::new("Sin distinguir mayúsculas. «*» vale por cualquier texto, ej. *@miempresa.com")
            .small()
            .color(MUTED),
    );
    ui.horizontal(|ui| {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut cui.new_entry)
                .hint_text("correo, dominio, nombre de cliente…")
                .desired_width(280.0),
        );
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let entry = cui.new_entry.trim().to_string();
        let can_add = entry.chars().filter(|ch| *ch != '*').count() >= 2 && !c.custom.contains(&entry);
        if (ui.add_enabled(can_add, egui::Button::new("Añadir")).clicked() || enter) && can_add {
            c.custom.push(entry);
            cui.new_entry.clear();
            changed = true;
        }
    });
    let mut remove = None;
    for (i, pat) in c.custom.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.small_button("✕").on_hover_text("Quitar").clicked() {
                remove = Some(i);
            }
            ui.label(egui::RichText::new(pat).monospace());
        });
    }
    if let Some(i) = remove {
        c.custom.remove(i);
        changed = true;
    }

    // ---------------------------------------------------------- test
    section(ui, "Probar");
    ui.horizontal(|ui| {
        if ui.button("Copiar claves falsas de prueba").clicked() {
            ui.ctx().copy_text(TEST_TEXT.to_string());
            cui.copied_at = Some(Instant::now());
        }
        if cui.copied_at.map_or(false, |t| t.elapsed() < Duration::from_secs(2)) {
            ui.label(egui::RichText::new("✓ copiado").small().color(TEAL));
        }
    });
    ui.label(
        egui::RichText::new("Pégalas en la Terminal o un editor con la censura activa: deben taparse.")
            .small()
            .color(MUTED),
    );

    if changed {
        censor::set_config(&cfg.censor);
        censor::command(Cmd::Refresh);
    }
    changed
}
