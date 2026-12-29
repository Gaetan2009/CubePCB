use super::CubePcbApp;
use crate::{comm::MotionGate, config::JOG_STEP_RANGE};
use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, Vec2};

#[derive(Clone, Copy)]
enum Jog {
    Up,
    Left,
    Home,
    Right,
    Down,
}

impl Jog {
    fn label(self) -> &'static str {
        match self {
            Self::Up => "Haut (Y+)",
            Self::Left => "Gauche (X-)",
            Self::Home => "Prise d’origine machine ($H)",
            Self::Right => "Droite (X+)",
            Self::Down => "Bas (Y-)",
        }
    }

    fn direction(self) -> Option<(f32, f32)> {
        match self {
            Self::Up => Some((0.0, 1.0)),
            Self::Left => Some((-1.0, 0.0)),
            Self::Home => None,
            Self::Right => Some((1.0, 0.0)),
            Self::Down => Some((0.0, -1.0)),
        }
    }

    fn command(self, step: f32) -> String {
        match self.direction() {
            Some((x, _)) if x != 0.0 => format!("G21 G91\nG0 X{:.1}\nG90", x * step),
            Some((_, y)) => format!("G21 G91\nG0 Y{:.1}\nG90", y * step),
            None => "$H".into(),
        }
    }

    fn paint(self, painter: &egui::Painter, center: Pos2, color: Color32) {
        if let Some((x, y)) = self.direction() {
            // Machining Y points up. Screen Y points down.
            let forward = egui::vec2(x, -y);
            let across = egui::vec2(-forward.y, forward.x);
            let p =
                |along: f32, across_offset: f32| center + forward * along + across * across_offset;
            painter.rect_filled(Rect::from_two_pos(p(-10.0, -3.5), p(2.0, 3.5)), 0.5, color);
            painter.add(Shape::convex_polygon(
                vec![p(11.0, 0.0), p(1.0, 8.0), p(1.0, -8.0)],
                color,
                Stroke::NONE,
            ));
        } else {
            let p = |x, y| center + egui::vec2(x, y);
            painter.add(Shape::convex_polygon(
                vec![p(0.0, -11.0), p(11.0, -1.5), p(-11.0, -1.5)],
                color,
                Stroke::NONE,
            ));
            for (min, max) in [
                (p(-8.0, -2.0), p(8.0, 3.0)),
                (p(-8.0, 2.0), p(-3.0, 9.0)),
                (p(3.0, 2.0), p(8.0, 9.0)),
            ] {
                painter.rect_filled(Rect::from_min_max(min, max), 0.0, color);
            }
        }
    }
}

impl CubePcbApp {
    pub(super) fn jog_controls(&mut self, ui: &mut egui::Ui) {
        const SIDE: f32 = 44.0;
        ui.heading("Déplacement manuel");
        let can_jog = self.link_ready && self.job_started.is_none() && !self.confirm_start;
        ui.vertical_centered(|ui| {
            egui::Grid::new("jog_controls")
                .spacing(Vec2::splat(4.0))
                .min_col_width(SIDE)
                .min_row_height(SIDE)
                .show(ui, |ui| {
                    for row in [
                        [None, Some(Jog::Up), None],
                        [Some(Jog::Left), Some(Jog::Home), Some(Jog::Right)],
                        [None, Some(Jog::Down), None],
                    ] {
                        for jog in row {
                            if let Some(jog) = jog {
                                let enabled = can_jog
                                    && match jog {
                                        Jog::Home => self.motion_gate.allows("$H"),
                                        _ => self.motion_gate == MotionGate::Ready,
                                    };
                                let button = egui::Button::new("").min_size(Vec2::splat(SIDE));
                                let response = ui.add_enabled(enabled, button);
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        enabled,
                                        jog.label(),
                                    )
                                });
                                let color = ui.style().interact(&response).fg_stroke.color;
                                jog.paint(ui.painter(), response.rect.center(), color);
                                if response.on_hover_text(jog.label()).clicked() {
                                    self.send(&jog.command(self.jog_step_mm));
                                }
                            } else {
                                ui.allocate_exact_size(Vec2::splat(SIDE), egui::Sense::hover());
                            }
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(6.0);
            ui.add(
                egui::Slider::new(&mut self.jog_step_mm, JOG_STEP_RANGE)
                    .logarithmic(true)
                    .step_by(0.1)
                    .fixed_decimals(1)
                    .suffix(" mm")
                    .text("Pas"),
            );
        });
    }
}
