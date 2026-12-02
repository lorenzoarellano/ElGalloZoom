//! "Teclas en pantalla" settings tab: theme, size, position per screen and motion.
//! Every change is saved, pushed to the renderer and previewed live on screen.

use crate::config::{
    AppConfig, KeycastAccent, KeycastAnchor, KeycastEntrance, KeycastMode, KeycastPlacement,
    KeycastScreenMode, KeycastTheme,
};
use crate::keycast::{self, theme};
use eframe::egui::{self, Color32, Rounding, Sense, Stroke, Vec2};
use std::collections::BTreeMap;

const TEAL: Color32 = Color32::from_rgb(23, 190, 187);
const SURFACE: Color32 = Color32::from_rgb(21, 21, 21);
const BORDER: Color32 = Color32::from_rgb(34, 34, 34);
const MUTED: Color32 = Color32::from_rgb(136, 136, 136);

const SIZE_PRESETS: [(&str, f32); 4] = [("S", 0.75), ("M", 1.0), ("L", 1.35), ("XL", 1.75)];

/// UI-only state (not saved).
#[derive(Default)]
pub struct KeycastUi {
    /// Screen whose position/size is being edited; None = defaults for all screens.
    edit_screen: Option<String>,
}

/// Returns true when the config changed (caller saves it).
pub fn keycast_panel(ui: &mut egui::Ui, cfg: &mut AppConfig, kui: &mut KeycastUi) -> bool {
    let mut changed = false;
    let mut replay = false;

    changed |= ui
        .checkbox(&mut cfg.keycast_enabled, "Mostrar teclas en pantalla (Keycast)")
        .changed();

    ui.add_enabled_ui(cfg.keycast_enabled, |ui| {
        ui.horizontal(|ui| {
            changed |= ui
                .radio_value(&mut cfg.keycast_mode, KeycastMode::Shortcuts, "Solo atajos (⌘ / ⌃, Esc, F1–F12)")
                .changed();
            changed |= ui
                .radio_value(&mut cfg.keycast_mode, KeycastMode::AllKeys, "Todas las teclas")
                .on_hover_text(
                    "Muestra también lo que escribes. Cuidado con contraseñas en apps que no usan Secure Input (ej. sudo en Terminal sin 'Secure Keyboard Entry').",
                )
                .changed();
        });

        // ---------------------------------------------------------- theme
        section(ui, "Tema");
        let style = &mut cfg.keycast_style;
        let (c, theme_changed) =
            look_editor(ui, "kc", &mut style.theme, &mut style.accent, &mut style.bg_opacity);
        changed |= c;
        replay |= theme_changed;

        // ---------------------------------------------------------- screens
        section(ui, "Pantalla");
        let screens = keycast::connected_screens();
        changed |= screen_mode_editor(
            ui,
            "kc",
            &mut style.screen_mode,
            &mut style.fixed_screen,
            &screens,
            "Donde esté el cursor",
        );

        // ---------------------------------------------------------- placement
        section(ui, "Posición y tamaño");
        let (c, switched) = placement_editor(
            ui,
            "kc",
            &mut style.default_placement,
            &mut style.per_screen,
            &mut kui.edit_screen,
            &screens,
        );
        changed |= c;
        replay |= switched;

        // ---------------------------------------------------------- motion
        section(ui, "Animación");
        egui::Grid::new("kc_motion").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Entrada:");
            ui.add_enabled_ui(!style.reduce_motion, |ui| {
                egui::ComboBox::from_id_salt("kc_entrance")
                    .selected_text(style.entrance.label())
                    .show_ui(ui, |ui| {
                        for e in KeycastEntrance::ALL {
                            if ui.selectable_value(&mut style.entrance, e, e.label()).changed() {
                                changed = true;
                                replay = true;
                            }
                        }
                    });
            });
            ui.end_row();

            ui.label("Tiempo visible:");
            changed |= ui
                .add(egui::Slider::new(&mut style.hold_secs, 0.8..=4.0).suffix(" s").step_by(0.1))
                .changed();
            ui.end_row();
        });
        ui.add_enabled_ui(!style.reduce_motion, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.checkbox(&mut style.stagger, "Teclas escalonadas").changed() {
                    changed = true;
                    replay = true;
                }
                changed |= ui.checkbox(&mut style.glow_breathing, "Glow que respira").changed();
                changed |= ui
                    .checkbox(&mut style.counter_pulse, "Pulso del contador ×N")
                    .changed();
            });
        });
        if ui
            .checkbox(&mut style.reduce_motion, "Reducir movimiento (solo fade)")
            .changed()
        {
            changed = true;
            replay = true;
        }

        ui.add_space(8.0);
        if ui
            .button(egui::RichText::new("▶  Probar en pantalla").color(TEAL))
            .clicked()
        {
            replay = true;
            keycast::set_style(&cfg.keycast_style);
            keycast::preview(preview_target(cfg, kui), true);
        }
    });

    if changed {
        keycast::set_style(&cfg.keycast_style);
        if cfg.keycast_enabled {
            keycast::preview(preview_target(cfg, kui), replay);
        }
    }
    changed
}

/// Preview on the screen being edited; for the defaults, on the screen the keycast would use.
fn preview_target(cfg: &AppConfig, kui: &KeycastUi) -> Option<String> {
    let st = &cfg.keycast_style;
    kui.edit_screen.clone().or_else(|| {
        (st.screen_mode == KeycastScreenMode::Fixed && !st.fixed_screen.is_empty())
            .then(|| st.fixed_screen.clone())
    })
}

pub(crate) fn screen_label(s: &keycast::ScreenInfo) -> String {
    let main = if s.is_main { " · principal" } else { "" };
    format!("{} ({:.0}×{:.0}{main})", s.key, s.width, s.height)
}

pub(crate) fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(title.to_uppercase()).small().strong().color(TEAL));
    ui.add_space(2.0);
}

fn c32(rgb: theme::Rgb, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(rgb.0, rgb.1, rgb.2, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Mini mock-up of a theme (painted with egui, approximates the real overlay).
fn theme_card(ui: &mut egui::Ui, t: KeycastTheme, selected: bool) -> egui::Response {
    let spec = theme::spec(t);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(140.0, 74.0), Sense::click());
    let p = ui.painter_at(rect);

    let stroke = if selected {
        Stroke::new(1.5_f32, TEAL)
    } else if resp.hovered() {
        Stroke::new(1.0_f32, MUTED)
    } else {
        Stroke::new(1.0_f32, BORDER)
    };
    p.rect(rect, Rounding::same(12.0), Color32::from_rgb(10, 10, 10), stroke);

    let pill = egui::Rect::from_center_size(rect.center_top() + Vec2::new(0.0, 28.0), Vec2::new(84.0, 30.0));
    let chip = Vec2::new(24.0, 21.0);
    let chips = [
        egui::Rect::from_center_size(pill.center() - Vec2::new(14.0, 0.0), chip),
        egui::Rect::from_center_size(pill.center() + Vec2::new(14.0, 0.0), chip),
    ];

    if spec.pill {
        if let Some(g) = spec.glow2.or(spec.glow) {
            if g.color != theme::BLACK {
                p.rect_filled(pill.expand(4.0), Rounding::same(19.0), c32(g.color, g.opacity * 0.35));
            }
        }
        p.rect_filled(pill, Rounding::same(15.0), c32(spec.fill, 0.95));
        let mid = spec.border[spec.border.len() / 2];
        p.rect_stroke(pill, Rounding::same(15.0), Stroke::new(1.0_f32, c32(spec.border[0], spec.border_opacity)));
        p.rect_stroke(pill.shrink(0.5), Rounding::same(15.0), Stroke::new(0.6_f32, c32(mid, spec.border_opacity * 0.6)));
        for c in chips {
            p.rect_filled(c, Rounding::same(6.0), c32(spec.chip_fill.0, spec.chip_fill.1 as f32));
            if let Some((bc, a)) = spec.chip_border {
                p.rect_stroke(c, Rounding::same(6.0), Stroke::new(1.0_f32, c32(bc, a as f32)));
            }
        }
    } else {
        for c in chips {
            p.rect_filled(c.translate(Vec2::new(0.0, 2.0)), Rounding::same(6.0), Color32::from_rgb(6, 6, 6));
            p.rect_filled(c, Rounding::same(6.0), Color32::from_rgb(32, 32, 32));
            p.rect_stroke(c, Rounding::same(6.0), Stroke::new(1.0_f32, BORDER));
        }
        if let Some(m) = spec.modifier_mark {
            let c = chips[0];
            p.line_segment(
                [c.center_bottom() + Vec2::new(-5.0, -4.0), c.center_bottom() + Vec2::new(5.0, -4.0)],
                Stroke::new(1.5_f32, c32(m, 1.0)),
            );
        }
    }
    let font = egui::FontId::proportional(13.0);
    p.text(chips[0].center(), egui::Align2::CENTER_CENTER, "⌘", font.clone(), c32(spec.text, 1.0));
    p.text(chips[1].center(), egui::Align2::CENTER_CENTER, "K", font, c32(spec.text, 1.0));

    let name_color = if selected { Color32::from_rgb(240, 240, 240) } else { MUTED };
    p.text(
        rect.center_bottom() - Vec2::new(0.0, 13.0),
        egui::Align2::CENTER_CENTER,
        spec.name,
        egui::FontId::proportional(12.0),
        name_color,
    );
    resp.on_hover_text(spec.blurb)
}

/// A small "screen" with 9 clickable anchor points.
fn anchor_picker(ui: &mut egui::Ui, anchor: &mut KeycastAnchor) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(132.0, 84.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect(rect, Rounding::same(8.0), SURFACE, Stroke::new(1.0_f32, BORDER));
    let inner = rect.shrink(14.0);
    let mut changed = false;
    for a in KeycastAnchor::ALL {
        let pos = egui::pos2(
            inner.left() + inner.width() * a.col() as f32 / 2.0,
            inner.top() + inner.height() * a.row() as f32 / 2.0,
        );
        let hit = egui::Rect::from_center_size(pos, Vec2::splat(22.0));
        let resp = ui.interact(hit, ui.id().with(("kc_anchor", a as u8)), Sense::click());
        let on = *anchor == a;
        if on {
            p.rect_filled(
                egui::Rect::from_center_size(pos, Vec2::new(26.0, 10.0)),
                Rounding::same(5.0),
                TEAL,
            );
        } else {
            let c = if resp.hovered() { Color32::from_rgb(200, 200, 200) } else { MUTED };
            p.circle_filled(pos, 3.5, c);
        }
        if resp.clicked() && !on {
            *anchor = a;
            changed = true;
        }
    }
    changed
}

/// Six theme cards plus accent and background opacity. Returns (changed, theme changed).
pub(crate) fn look_editor(
    ui: &mut egui::Ui,
    id: &str,
    theme: &mut KeycastTheme,
    accent: &mut KeycastAccent,
    bg_opacity: &mut f32,
) -> (bool, bool) {
    let mut changed = false;
    let mut theme_changed = false;
    egui::Grid::new((id, "themes")).spacing([8.0, 8.0]).show(ui, |ui| {
        for (i, t) in KeycastTheme::ALL.iter().enumerate() {
            if theme_card(ui, *t, *theme == *t).clicked() && *theme != *t {
                *theme = *t;
                changed = true;
                theme_changed = true;
            }
            if i % 3 == 2 {
                ui.end_row();
            }
        }
    });
    ui.add_space(4.0);
    egui::Grid::new((id, "colors")).num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Acento:");
        egui::ComboBox::from_id_salt((id, "accent"))
            .selected_text(accent.label())
            .show_ui(ui, |ui| {
                for a in KeycastAccent::ALL {
                    changed |= ui.selectable_value(accent, a, a.label()).changed();
                }
            })
            .response
            .on_hover_text("Cambia el color del glow, del contador y de los detalles de acento");
        ui.end_row();

        ui.label("Opacidad del fondo:");
        let mut pct = (*bg_opacity * 100.0).round();
        if ui.add(egui::Slider::new(&mut pct, 40.0..=100.0).suffix("%")).changed() {
            *bg_opacity = pct / 100.0;
            changed = true;
        }
        ui.end_row();
    });
    (changed, theme_changed)
}

/// "Follow the cursor" vs "always on <screen>". Returns true when changed.
pub(crate) fn screen_mode_editor(
    ui: &mut egui::Ui,
    id: &str,
    mode: &mut KeycastScreenMode,
    fixed: &mut String,
    screens: &[keycast::ScreenInfo],
    follow_label: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui
            .radio_value(mode, KeycastScreenMode::FollowCursor, follow_label)
            .changed();
        changed |= ui.radio_value(mode, KeycastScreenMode::Fixed, "Siempre en:").changed();
        ui.add_enabled_ui(*mode == KeycastScreenMode::Fixed, |ui| {
            let label = if fixed.is_empty() { "Elige una pantalla…".to_string() } else { fixed.clone() };
            egui::ComboBox::from_id_salt((id, "fixed_screen"))
                .selected_text(label)
                .width(170.0)
                .show_ui(ui, |ui| {
                    for s in screens {
                        changed |= ui
                            .selectable_value(fixed, s.key.clone(), screen_label(s))
                            .changed();
                    }
                });
        });
    });
    if *mode == KeycastScreenMode::Fixed
        && !fixed.is_empty()
        && !screens.iter().any(|s| s.key == *fixed)
    {
        ui.label(
            egui::RichText::new("Esa pantalla no está conectada: se usará la del cursor.")
                .small()
                .color(MUTED),
        );
    }
    changed
}

/// Per-screen anchor / size / offset editor. Returns (changed, edited screen switched).
pub(crate) fn placement_editor(
    ui: &mut egui::Ui,
    id: &str,
    default: &mut KeycastPlacement,
    per_screen: &mut BTreeMap<String, KeycastPlacement>,
    edit_screen: &mut Option<String>,
    screens: &[keycast::ScreenInfo],
) -> (bool, bool) {
    let mut changed = false;
    let mut switched = false;

    // Screens to edit: connected ones plus disconnected ones that have their own values.
    let mut editable: Vec<(String, String)> =
        screens.iter().map(|s| (s.key.clone(), screen_label(s))).collect();
    for k in per_screen.keys() {
        if !editable.iter().any(|(key, _)| key == k) {
            editable.push((k.clone(), format!("{k} (desconectada)")));
        }
    }
    if let Some(k) = edit_screen.as_ref() {
        if !editable.iter().any(|(key, _)| key == k) {
            *edit_screen = None;
        }
    }

    ui.horizontal(|ui| {
        ui.label("Configurar para:");
        let current = match edit_screen.as_ref() {
            None => "Todas las pantallas (por defecto)".to_string(),
            Some(k) => editable
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| k.clone()),
        };
        egui::ComboBox::from_id_salt((id, "edit_screen"))
            .selected_text(current)
            .width(230.0)
            .show_ui(ui, |ui| {
                switched |= ui
                    .selectable_value(edit_screen, None, "Todas las pantallas (por defecto)")
                    .clicked();
                for (key, label) in &editable {
                    let mark = if per_screen.contains_key(key) { "  ✓ propia" } else { "" };
                    switched |= ui
                        .selectable_value(edit_screen, Some(key.clone()), format!("{label}{mark}"))
                        .clicked();
                }
            });
    });

    let has_override = edit_screen.as_ref().map_or(false, |k| per_screen.contains_key(k));
    let mut place = match edit_screen.as_ref() {
        Some(k) => per_screen.get(k).copied().unwrap_or(*default),
        None => *default,
    };
    match edit_screen.as_ref() {
        Some(k) if has_override => {
            let k = k.clone();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Esta pantalla usa sus propios valores.").small().color(MUTED));
                if ui.small_button("Volver a los de por defecto").clicked() {
                    per_screen.remove(&k);
                    changed = true;
                }
            });
        }
        Some(_) => {
            ui.label(
                egui::RichText::new("Usa los valores por defecto; al cambiar algo se guardan solo para esta pantalla.")
                    .small()
                    .color(MUTED),
            );
        }
        None => {}
    }

    let mut place_changed = false;
    ui.horizontal(|ui| {
        place_changed |= anchor_picker(ui, &mut place.anchor);
        ui.add_space(12.0);
        ui.vertical(|ui| {
            egui::Grid::new((id, "place")).num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label("Tamaño:");
                ui.horizontal(|ui| {
                    for (name, v) in SIZE_PRESETS {
                        let on = (place.scale - v).abs() < 0.01;
                        if ui.selectable_label(on, name).clicked() {
                            place.scale = v;
                            place_changed = true;
                        }
                    }
                });
                ui.end_row();

                ui.label("");
                place_changed |= ui
                    .add(egui::Slider::new(&mut place.scale, 0.6..=2.0).suffix("x").step_by(0.05))
                    .changed();
                ui.end_row();

                ui.label("Ajuste ↔:");
                place_changed |= ui
                    .add(egui::Slider::new(&mut place.offset_x, -50.0..=50.0).suffix("%").step_by(0.5))
                    .on_hover_text("Positivo = hacia la derecha")
                    .changed();
                ui.end_row();

                ui.label("Ajuste ↕:");
                place_changed |= ui
                    .add(egui::Slider::new(&mut place.offset_y, -50.0..=50.0).suffix("%").step_by(0.5))
                    .on_hover_text("Positivo = hacia arriba")
                    .changed();
                ui.end_row();
            });
        });
    });
    if place_changed {
        match edit_screen.as_ref() {
            Some(k) => {
                per_screen.insert(k.clone(), place);
            }
            None => *default = place,
        }
        changed = true;
    }
    (changed, switched)
}
