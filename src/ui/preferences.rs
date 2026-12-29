use super::{appearance, CubePcbApp};
use crate::config::{AppTheme, Preferences, StartupDefaults, GLASS_OPACITY_RANGE, JOG_STEP_RANGE};
use eframe::egui;

impl CubePcbApp {
    pub(super) fn open_settings(&mut self) {
        self.show_settings = true;
        self.show_image_dimensions = false;
        self.image_drag = None;
    }

    pub(super) fn apply_preferences(&self, ctx: &egui::Context) {
        let theme = match self.preferences.theme {
            AppTheme::Dark => egui::ThemePreference::Dark,
            AppTheme::Light | AppTheme::LiquidGlass => egui::ThemePreference::Light,
            AppTheme::System => egui::ThemePreference::System,
        };
        appearance::apply(ctx, self.preferences);
        ctx.set_theme(theme);
        ctx.set_zoom_factor(f32::from(self.preferences.zoom_percent) / 100.0);
    }

    pub(super) fn preferences_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Paramètres");
        ui.add_space(6.0);
        let before = self.preferences;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.set_max_width(620.0);
            appearance::card(ui, |ui| {
                ui.strong("Affichage");
                ui.horizontal_wrapped(|ui| {
                    ui.label("Thème");
                    for (theme, name) in [
                        (AppTheme::Dark, "Sombre"),
                        (AppTheme::Light, "Clair"),
                        (AppTheme::System, "Système"),
                        (AppTheme::LiquidGlass, "Liquid Glass"),
                    ] {
                        ui.selectable_value(&mut self.preferences.theme, theme, name);
                    }
                });
                if self.preferences.theme == AppTheme::LiquidGlass {
                    ui.add(
                        egui::Slider::new(&mut self.preferences.glass_opacity, GLASS_OPACITY_RANGE)
                            .suffix(" %")
                            .text("Opacité du verre"),
                    ).on_hover_text("Une opacité plus basse laisse davantage voir le bureau derrière la fenêtre.");
                    #[cfg(target_os = "windows")]
                    {
                        ui.checkbox(&mut self.preferences.glass_acrylic, "Flou acrylique Windows");
                        if self.preferences.glass_acrylic && self.acrylic_unavailable {
                            ui.small("Le flou acrylique nécessite une version compatible de Windows 11.");
                        }
                    }
                }
                egui::ComboBox::from_label("Taille de l’interface")
                    .selected_text(format!("{} %", self.preferences.zoom_percent))
                    .show_ui(ui, |ui| {
                        for zoom in [90, 100, 110, 125] {
                            ui.selectable_value(&mut self.preferences.zoom_percent, zoom, format!("{zoom} %"));
                        }
                    });
                if ui.button("Rétablir l’affichage par défaut").clicked() {
                    self.preferences = Preferences {
                        double_click_jog: self.preferences.double_click_jog,
                        ..Preferences::default()
                    };
                }
            });
            ui.add_space(8.0);
            appearance::card(ui, |ui| {
                ui.strong("Plan de travail");
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.preferences.show_grid, "Afficher la grille");
                    ui.add_enabled(
                        self.preferences.show_grid,
                        egui::DragValue::new(&mut self.preferences.grid_spacing_mm)
                            .range(1.0..=100.0)
                            .speed(0.5)
                            .prefix("Maille ")
                            .suffix(" mm"),
                    );
                });
                ui.checkbox(&mut self.preferences.show_laser_position, "Afficher la position de la tête");
                ui.checkbox(&mut self.preferences.show_rapid_moves, "Afficher les déplacements à vide dans les imports G-code");
            });
            ui.add_space(8.0);
            appearance::card(ui, |ui| {
                ui.strong("Déplacements");
                ui.checkbox(&mut self.preferences.double_click_jog, "Déplacer la tête par double-clic sur le plan");
                ui.add(
                    egui::DragValue::new(&mut self.jog_step_mm)
                        .range(JOG_STEP_RANGE)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .prefix("Pas du pavé ")
                        .suffix(" mm"),
                );
            });
            ui.add_space(8.0);
            appearance::card(ui, |ui| {
                ui.strong("Plateau et puissance du laser");
                self.machine_settings(ui);
                ui.small("Pour mémoriser le plateau et les réglages de gravure, utilise Réglages → Réglages de démarrage.");
            });
            ui.add_space(10.0);
            if ui.button("Enregistrer les préférences").clicked() {
                let result = StartupDefaults::read_or_default(&self.defaults_path)
                    .and_then(|mut defaults| {
                        defaults.preferences = self.preferences;
                        defaults.jog_step_mm = self.jog_step_mm;
                        defaults.write(&self.defaults_path)
                    });
                match result {
                    Ok(()) => {
                        self.defaults_error = None;
                        self.status = "Préférences enregistrées".into();
                    }
                    Err(error) => self.defaults_error = Some(format!("{error:#}")),
                }
            }
            ui.small("Mémorise l’affichage et les commandes de déplacement dans defaults.json.")
                .on_hover_text(self.defaults_path.display().to_string());
            if let Some(error) = &self.defaults_error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
        if before.theme != self.preferences.theme
            || before.zoom_percent != self.preferences.zoom_percent
            || before.glass_opacity != self.preferences.glass_opacity
        {
            self.apply_preferences(ui.ctx());
        }
    }
}
