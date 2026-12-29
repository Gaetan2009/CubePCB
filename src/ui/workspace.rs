use super::CubePcbApp;
use crate::{
    cam::{
        imported::{Imported, MAX_SOURCE_BYTES},
        toolpath::Hatch,
    },
    config::{self, AppTheme, Asset, Project, StartupDefaults},
};
use anyhow::{ensure, Result};
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Stroke, Vec2};

const FULL_BOX: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

#[derive(Clone, Copy)]
pub(super) struct ImageDrag {
    pointer: Pos2,
    bounds: [f32; 4],
    x_edge: Option<usize>,
    y_edge: Option<usize>,
}

impl CubePcbApp {
    pub(super) fn has_asset(&self) -> bool {
        self.image.is_some() || self.gcode_source.is_some()
    }

    pub(super) fn apply_aim_power(&mut self) -> bool {
        self.send(&format!(
            "M3 S{}\nG1 F1000",
            self.scale.spindle(self.laser_aim_power)
        ))
    }

    pub(super) fn refresh_import(&mut self) {
        self.imported = None;
        if let Some(source) = &self.gcode_source {
            match Imported::parse(
                source,
                self.settings.width_mm,
                self.settings.height_mm,
                self.scale.max_s,
            ) {
                Ok(imported) => self.imported = Some(imported),
                Err(error) => self.status = format!("{error:#}"),
            }
        }
    }

    fn import_image(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Images", &["svg", "png", "jpg", "jpeg", "bmp"])
            .pick_file()
        else {
            return;
        };
        let result = crate::parser::load(&path).and_then(|image| {
            let bounds = match image.size_mm {
                Some([width, height]) => {
                    let (board_w, board_h) = (self.settings.width_mm, self.settings.height_mm);
                    // Allow for floating-point conversion at the exact edge of the bed.
                    ensure!(width <= board_w + 0.001 && height <= board_h + 0.001,
                        "SVG de {width:.2} × {height:.2} mm trop grand pour le plateau de {board_w:.2} × {board_h:.2} mm");
                    let (w, h) = ((width / board_w).min(1.0), (height / board_h).min(1.0));
                    let [left, _, _, bottom] = self.default_image_box.unwrap_or(FULL_BOX);
                    let left = left.min(1.0 - w);
                    let bottom = bottom.max(h);
                    Some([left, bottom - h, left + w, bottom])
                }
                None => self.default_image_box,
            };
            Ok((image, bounds))
        });
        match result {
            Ok((image, bounds)) => {
                self.path = display_name(&path);
                self.image = Some(image.pixels);
                self.image_texture = None;
                self.gcode_source = None;
                self.imported = None;
                self.image_box = bounds;
                self.image_drag = None;
                self.image_selected = image.size_mm.is_some();
                self.prepare();
            }
            Err(error) => self.status = format!("{error:#}"),
        }
    }

    fn import_gcode(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("G-code GRBL", &["gcode", "nc", "ngc", "tap", "gc", "txt"])
            .pick_file()
        else {
            return;
        };
        let result = (|| -> Result<_> {
            ensure!(
                path.metadata()?.len() <= MAX_SOURCE_BYTES,
                "Fichier G-code trop volumineux"
            );
            let source = std::fs::read_to_string(&path)?;
            let program = Imported::parse(
                &source,
                self.settings.width_mm,
                self.settings.height_mm,
                self.scale.max_s,
            )?;
            Ok((source, program))
        })();
        match result {
            Ok((source, program)) => {
                self.path = display_name(&path);
                self.gcode.clone_from(&program.gcode);
                self.estimated_secs = program.seconds;
                self.gcode_source = Some(source);
                self.imported = Some(program);
                self.image = None;
                self.image_texture = None;
                self.image_box = None;
                self.image_drag = None;
                self.image_selected = false;
                self.status = "G-code importé · trajet prêt".into();
            }
            Err(error) => self.status = format!("{error:#}"),
        }
    }

    fn export_gcode(&mut self) {
        self.prepare();
        if self.gcode.is_empty() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("G-code", &["gcode"])
            .set_file_name("trajet.gcode")
            .save_file()
        {
            match std::fs::write(&path, &self.gcode) {
                Ok(()) => self.status = format!("Trajet enregistré · {}", display_name(&path)),
                Err(error) => self.status = error.to_string(),
            }
        }
    }

    fn save_project(&mut self, save_as: bool) {
        let path = if save_as {
            None
        } else {
            self.project_path.clone()
        };
        let Some(mut path) = path.or_else(|| {
            rfd::FileDialog::new()
                .add_filter("Projet CubePCB", &["cubepcb"])
                .set_file_name("projet.cubepcb")
                .save_file()
        }) else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("cubepcb");
        }
        let result = (|| -> Result<_> {
            let asset = if let Some(image) = &self.image {
                Some(Asset::image(self.path.clone(), image)?)
            } else {
                self.gcode_source.as_ref().map(|source| Asset::Gcode {
                    name: self.path.clone(),
                    source: source.clone(),
                })
            };
            Project::new(
                self.settings.clone(),
                self.scale,
                self.laser_aim_power,
                self.image_box,
                asset,
            )
            .write(&path)
        })();
        match result {
            Ok(()) => {
                self.status = format!("Projet enregistré · {}", display_name(&path));
                self.project_path = Some(path);
            }
            Err(error) => self.status = format!("{error:#}"),
        }
    }

    fn open_project(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Projet CubePCB", &["cubepcb"])
            .pick_file()
        else {
            return;
        };
        let result = (|| -> Result<_> {
            let mut project = Project::read(&path)?;
            let (mut name, mut image, mut source, mut imported) = (String::new(), None, None, None);
            match project.asset.take() {
                Some(Asset::Image {
                    name: asset_name,
                    png,
                }) => {
                    image = Some(Asset::decode_image(&png)?);
                    name = asset_name;
                }
                Some(Asset::Gcode {
                    name: asset_name,
                    source: code,
                }) => {
                    imported = Some(Imported::parse(
                        &code,
                        project.settings.width_mm,
                        project.settings.height_mm,
                        project.scale.max_s,
                    )?);
                    source = Some(code);
                    name = asset_name;
                }
                None => {}
            }
            Ok((project, name, image, source, imported))
        })();
        match result {
            Ok((project, name, image, source, imported)) => {
                self.settings = project.settings;
                self.scale = project.scale;
                self.laser_aim_power = project.aim_power;
                self.image_box = project.image_box;
                self.path = name;
                self.image = image;
                self.gcode_source = source;
                self.imported = imported;
                self.gcode.clear();
                self.estimated_secs = 0.0;
                self.image_texture = None;
                self.image_selected = false;
                self.image_drag = None;
                self.preset_name = None;
                self.job_lines = 0;
                self.job_total = 0;
                self.status = format!("Projet ouvert · {}", display_name(&path));
                self.project_path = Some(path);
            }
            Err(error) => self.status = format!("{error:#}"),
        }
    }

    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let can_edit = self.job_started.is_none() && !self.confirm_start && !self.laser_aim_on;
        egui::menu::bar(ui, |ui| {
            ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
            ui.add_enabled_ui(can_edit, |ui| {
                ui.menu_button("Fichier", |ui| {
                    for (label, action) in [
                        ("Ouvrir un projet…", Self::open_project as fn(&mut Self)),
                        ("Importer une image…", Self::import_image),
                        ("Importer un G-code…", Self::import_gcode),
                    ] {
                        if ui.button(label).clicked() {
                            ui.close_menu();
                            action(self);
                        }
                    }
                    ui.separator();
                    if ui.button("Enregistrer le projet").clicked() {
                        ui.close_menu();
                        self.save_project(false);
                    }
                    if ui.button("Enregistrer le projet sous…").clicked() {
                        ui.close_menu();
                        self.save_project(true);
                    }
                    if ui
                        .add_enabled(self.has_asset(), egui::Button::new("Exporter le G-code…"))
                        .clicked()
                    {
                        ui.close_menu();
                        self.export_gcode();
                    }
                });
                ui.menu_button("Édition", |ui| {
                    ui.add_enabled_ui(self.image.is_some(), |ui| {
                        if ui.button("Ajuster l’image au plan").clicked() {
                            self.image_box = None;
                            self.gcode.clear();
                            ui.close_menu();
                        }
                        self.mirror_controls(ui);
                    });
                });
                ui.menu_button("Réglages", |ui| {
                    if ui.button("Plan et puissance du laser…").clicked() {
                        ui.close_menu();
                        self.open_settings();
                    }
                    ui.menu_button("Réglages de démarrage", |ui| self.defaults_menu(ui));
                    ui.menu_button("Préréglages matière", |ui| self.preset_menu(ui));
                });
            });
            ui.separator();
            if ui
                .selectable_label(!self.show_settings, "Atelier")
                .clicked()
            {
                self.show_settings = false;
            }
            if ui
                .add_enabled_ui(!self.confirm_start, |ui| {
                    ui.selectable_label(self.show_settings, "Paramètres")
                        .clicked()
                })
                .inner
            {
                self.open_settings();
            }
            if let Some(path) = &self.project_path {
                ui.separator();
                ui.label(display_name(path));
            }
        });
    }

    fn defaults_menu(&mut self, ui: &mut egui::Ui) {
        let path = self.defaults_path.display().to_string();
        ui.small("defaults.json").on_hover_text(&path);
        if ui
            .button("Enregistrer les réglages actuels par défaut")
            .on_hover_text("Mémorise les réglages sans enregistrer le fichier image ou G-code.")
            .clicked()
        {
            let image_box = if self.image.is_some() {
                self.image_box
            } else {
                self.default_image_box
            };
            let mut defaults = StartupDefaults::new(
                self.settings.clone(),
                self.scale,
                self.laser_aim_power,
                image_box,
                self.jog_step_mm,
            );
            defaults.preferences = self.preferences;
            match defaults.write(&self.defaults_path) {
                Ok(()) => {
                    self.default_image_box = image_box;
                    self.defaults_error = None;
                    self.status = "Réglages de démarrage enregistrés".into();
                    ui.close_menu();
                }
                Err(error) => self.defaults_error = Some(format!("{error:#}")),
            }
        }
        if ui.button("Recharger les réglages par défaut").clicked() {
            match StartupDefaults::read(&self.defaults_path) {
                Ok(defaults) => {
                    self.settings = defaults.settings;
                    self.scale = defaults.scale;
                    self.laser_aim_power = defaults.aim_power;
                    self.jog_step_mm = defaults.jog_step_mm;
                    self.preferences = defaults.preferences;
                    self.apply_preferences(ui.ctx());
                    self.default_image_box = defaults.image_box;
                    if self.image.is_some() {
                        self.image_box = defaults.image_box;
                        self.image_drag = None;
                    }
                    self.gcode.clear();
                    self.preset_name = None;
                    self.defaults_error = None;
                    self.status = "Réglages de démarrage chargés".into();
                    self.refresh_import();
                    ui.close_menu();
                }
                Err(error) => self.defaults_error = Some(format!("{error:#}")),
            }
        }
        if let Some(error) = &self.defaults_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    fn preset_menu(&mut self, ui: &mut egui::Ui) {
        if ui
            .button("Recharger presets.json")
            .on_hover_text(self.presets_path.display().to_string())
            .clicked()
        {
            match config::load_presets(&self.presets_path) {
                Ok(presets) => {
                    self.status = format!("{} préréglages chargés", presets.len());
                    self.presets = presets;
                    self.presets_error = None;
                }
                Err(error) => {
                    self.presets_error = Some(format!("{error:#}"));
                    self.status = "Erreur dans presets.json".into();
                }
            }
        }
        if let Some(error) = &self.presets_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if self.presets.is_empty() {
            ui.label("Aucun préréglage dans le fichier.");
        }
        ui.separator();
        ui.add_enabled_ui(self.gcode_source.is_none(), |ui| {
            for preset in &self.presets {
                let power_available = preset.power_w <= self.scale.rated_watts;
                let button = ui.add_enabled(power_available, egui::Button::new(&preset.name));
                let button = if power_available {
                    button
                } else {
                    button.on_disabled_hover_text(
                        "Ce préréglage dépasse la puissance nominale du module.",
                    )
                };
                if button.clicked() {
                    preset.apply(&mut self.settings, self.scale);
                    self.preset_name = Some(preset.name.clone());
                    self.gcode.clear();
                    self.status = format!("Préréglage d’essai · {}", preset.name);
                    ui.close_menu();
                }
            }
        });
    }

    fn mirror_controls(&mut self, ui: &mut egui::Ui) {
        if ui
            .checkbox(&mut self.settings.mirror_x, "Miroir X")
            .changed()
        {
            self.gcode.clear();
        }
        let mut normal_y = !self.settings.mirror_y;
        if ui
            .checkbox(&mut normal_y, "Miroir Y")
            .on_hover_text("Décoché : miroir vertical. Coché : orientation verticale normale.")
            .changed()
        {
            self.settings.mirror_y = !normal_y;
            self.gcode.clear();
        }
    }

    pub(super) fn settings_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Préparation");
        if !self.path.is_empty() {
            ui.label(&self.path);
        }
        let can_edit = self.job_started.is_none() && !self.confirm_start;
        ui.add_enabled_ui(can_edit, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!self.laser_aim_on, egui::Button::new("Importer une image"))
                    .clicked()
                {
                    self.import_image();
                }
                if ui
                    .add_enabled(!self.laser_aim_on, egui::Button::new("Importer G-code"))
                    .clicked()
                {
                    self.import_gcode();
                }
            });
            ui.separator();
            if self.gcode_source.is_none() {
                let previous = self.settings.clone();
                let preset_label = self
                    .preset_name
                    .clone()
                    .unwrap_or_else(|| "Préréglages matière".into());
                ui.menu_button(preset_label, |ui| self.preset_menu(ui));
                if self.preset_name.is_some() {
                    ui.label("Point de départ à valider sur une chute du matériau.");
                }
                if self.image.is_some() {
                    self.image_dimensions(ui);
                }
                self.mirror_controls(ui);
                ui.checkbox(&mut self.settings.invert, "Négatif PCB");
                ui.add(
                    egui::DragValue::new(&mut self.settings.pitch_mm)
                        .range(0.01..=10.0)
                        .speed(0.01)
                        .prefix("Pas ")
                        .suffix(" mm"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.settings.kerf_mm)
                        .speed(0.01)
                        .prefix("Surépaisseur ")
                        .suffix(" mm"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.settings.material_thickness_mm)
                        .range(0.0..=1000.0)
                        .speed(0.1)
                        .prefix("Épaisseur matière ")
                        .suffix(" mm"),
                )
                .on_hover_text("Épaisseur mémorisée à titre indicatif.");
                ui.add(
                    egui::DragValue::new(&mut self.settings.dpi)
                        .range(1.0..=9600.0)
                        .speed(1.0)
                        .prefix("DPI de référence "),
                )
                .on_hover_text("La taille du trajet est définie par les cotes de l’image.");
                egui::ComboBox::from_label("Trajet")
                    .selected_text(hatch_label(self.settings.hatch))
                    .show_ui(ui, |ui| {
                        for hatch in [
                            Hatch::Horizontal,
                            Hatch::Vertical,
                            Hatch::Cross,
                            Hatch::Follow,
                        ] {
                            ui.selectable_value(
                                &mut self.settings.hatch,
                                hatch,
                                hatch_label(hatch),
                            );
                        }
                    });
                ui.add(
                    egui::Slider::new(&mut self.settings.feed, 100.0..=10000.0)
                        .text("Vitesse mm/min"),
                );
                let mut watts = self.scale.watts(self.settings.power);
                if ui
                    .add(
                        egui::Slider::new(&mut watts, 0.0..=self.scale.rated_watts)
                            .fixed_decimals(2)
                            .suffix(" W")
                            .text("Gravure / coupe"),
                    )
                    .changed()
                {
                    self.settings.power = self.scale.permille(watts);
                }
                ui.add(egui::Slider::new(&mut self.settings.passes, 1..=15).text("Passes"));
                ui.checkbox(&mut self.settings.dynamic, "M4 dynamique");
                if previous != self.settings {
                    self.gcode.clear();
                }
            } else {
                ui.label("Le trajet importé conserve ses vitesses et ses puissances.");
                if self.preferences.show_rapid_moves {
                    ui.label("Orange · laser actif     Gris · déplacement");
                } else {
                    ui.label("Orange · laser actif");
                }
                if self
                    .imported
                    .as_ref()
                    .is_some_and(|job| job.segments.len() > 30_000)
                {
                    ui.small("Aperçu échantillonné pour ce fichier volumineux.");
                }
            }
            let mut watts = self.scale.watts(self.laser_aim_power);
            if ui
                .add(
                    egui::Slider::new(&mut watts, 0.0..=self.scale.watts(200))
                        .fixed_decimals(2)
                        .suffix(" W")
                        .text("Viseur faible"),
                )
                .changed()
            {
                self.laser_aim_power = self.scale.permille(watts).min(200);
                if self.laser_aim_on {
                    self.apply_aim_power();
                }
            }
            ui.small("Watts nominaux calculés à partir de la consigne GRBL.");
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(self.has_asset(), egui::Button::new("Générer le trajet"))
                    .clicked()
                {
                    self.prepare();
                }
                if ui
                    .add_enabled(self.has_asset(), egui::Button::new("Exporter G-code"))
                    .clicked()
                {
                    self.export_gcode();
                }
            });
        });
        if self.job_total > 0 {
            ui.add(
                egui::ProgressBar::new(self.job_lines as f32 / self.job_total as f32)
                    .show_percentage(),
            );
        }
    }

    fn image_dimensions(&mut self, ui: &mut egui::Ui) {
        let [l, t, r, b] = self.image_box.unwrap_or(FULL_BOX);
        let (w, h) = (self.settings.width_mm, self.settings.height_mm);
        let (mut width, mut height) = ((r - l) * w, (b - t) * h);
        let (mut x, mut y) = (l * w, (1.0 - b) * h);
        let min = 0.1_f32;
        ui.separator();
        ui.label("Cotes de l’image");
        let dw = dimension(ui, "Largeur ", &mut width, min..=w);
        let dh = dimension(ui, "Hauteur ", &mut height, min..=h);
        let dx = dimension(ui, "X ", &mut x, 0.0..=(w - width).max(0.0));
        let dy = dimension(ui, "Y ", &mut y, 0.0..=(h - height).max(0.0));
        if dw || dh || dx || dy {
            x = x.clamp(0.0, w - width);
            y = y.clamp(0.0, h - height);
            self.set_image_box([x / w, 1.0 - (y + height) / h, (x + width) / w, 1.0 - y / h]);
        }
    }

    fn set_image_box(&mut self, bounds: [f32; 4]) {
        self.image_box = Some(bounds.map(|v| v.clamp(0.0, 1.0)));
        self.gcode.clear();
    }

    pub(super) fn image_dimensions_window(&mut self, ctx: &egui::Context) {
        if self.image.is_none() || self.job_started.is_some() || self.confirm_start {
            self.show_image_dimensions = false;
        }
        if !self.show_image_dimensions {
            return;
        }
        let mut open = true;
        egui::Window::new("Modifier les cotes")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                self.image_dimensions(ui);
                if ui.button("Terminé").clicked() {
                    self.show_image_dimensions = false;
                }
            });
        self.show_image_dimensions &= open;
    }

    pub(super) fn machine_settings(&mut self, ui: &mut egui::Ui) {
        let old_scale = self.scale;
        let old_size = (self.settings.width_mm, self.settings.height_mm);
        ui.add_enabled_ui(
            self.job_started.is_none() && !self.laser_aim_on && !self.confirm_start,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    dimension(ui, "Largeur ", &mut self.settings.width_mm, 1.0..=1000.0);
                    dimension(ui, "Hauteur ", &mut self.settings.height_mm, 1.0..=1000.0);
                });
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut self.scale.rated_watts)
                            .range(1.0..=100.0)
                            .speed(0.1)
                            .suffix(" W")
                            .prefix("Module laser "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.scale.max_s)
                            .range(1..=65535)
                            .prefix("Maximum S ($30) "),
                    );
                });
                ui.small("Recopie ici le $30 du contrôleur pour étalonner l’affichage en watts.");
            },
        );
        if old_scale != self.scale || old_size != (self.settings.width_mm, self.settings.height_mm)
        {
            self.gcode.clear();
            self.refresh_import();
        }
    }

    pub(super) fn canvas(&mut self, ui: &mut egui::Ui) {
        let can_move =
            self.job_started.is_none() && !self.confirm_start && !self.show_image_dimensions;
        let (w, h) = (self.settings.width_mm, self.settings.height_mm);
        ui.horizontal_wrapped(|ui| {
            ui.heading("Plan de travail");
            if self.image_selected && self.image.is_some() {
                let [l, t, r, b] = self.image_box.unwrap_or(FULL_BOX);
                let label = format!("{:.2} × {:.2} mm", (r - l) * w, (b - t) * h);
                if ui
                    .add_enabled(can_move, egui::Button::new(label))
                    .on_hover_text("Cliquer pour modifier les cotes de l’image")
                    .clicked()
                {
                    self.show_image_dimensions = true;
                    self.image_drag = None;
                }
            }
        });
        let available = ui.available_size();
        let side = available.x.min(available.y).max(0.0);
        let (space, _) = ui.allocate_exact_size(available.max(Vec2::ZERO), egui::Sense::hover());
        if side < 1.0 {
            return;
        }
        let square = Rect::from_center_size(space.center(), Vec2::splat(side));
        let scale = (side - 8.0).max(1.0) / w.max(h);
        let board = Rect::from_center_size(square.center(), egui::vec2(w * scale, h * scale));
        let response = ui.interact(
            board,
            ui.id().with("work_area"),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(square);
        let dark = ui.visuals().dark_mode;
        let gray = |dark_value, light_value| {
            Color32::from_gray(if dark { dark_value } else { light_value })
        };
        let selection = if dark {
            Color32::LIGHT_BLUE
        } else {
            Color32::from_rgb(0, 91, 156)
        };
        let glass = self.preferences.theme == AppTheme::LiquidGlass;
        let shell = if glass {
            Color32::from_rgba_unmultiplied(217, 240, 255, 24)
        } else {
            gray(18, 230)
        };
        let bed = if glass {
            Color32::from_rgba_unmultiplied(232, 247, 255, 50)
        } else {
            gray(29, 250)
        };
        let grid = if glass {
            Color32::from_rgba_unmultiplied(27, 74, 109, 96)
        } else {
            gray(51, 210)
        };
        painter.rect_filled(square, 13.0, shell);
        painter.rect_filled(board, 9.0, bed);
        painter.rect_stroke(board, 9.0, ui.visuals().window_stroke());

        let (to_screen, to_work) = (
            |[x, y]: [f32; 2]| egui::pos2(board.left() + x * scale, board.bottom() - y * scale),
            |p: Pos2| [(p.x - board.left()) / scale, (board.bottom() - p.y) / scale],
        );
        if self.preferences.show_grid {
            let spacing = self.preferences.grid_spacing_mm;
            let stroke = Stroke::new(1.0_f32, grid);
            for n in 0..=(w / spacing) as u32 {
                let x = n as f32 * spacing;
                painter.line_segment([to_screen([x, 0.0]), to_screen([x, h])], stroke);
            }
            for n in 0..=(h / spacing) as u32 {
                let y = n as f32 * spacing;
                painter.line_segment([to_screen([0.0, y]), to_screen([w, y])], stroke);
            }
        }

        if let Some(im) = &self.image {
            let [l, t, r, b] = self.image_box.unwrap_or(FULL_BOX);
            let image_rect = Rect::from_min_max(
                egui::pos2(
                    board.left() + l * board.width(),
                    board.top() + t * board.height(),
                ),
                egui::pos2(
                    board.left() + r * board.width(),
                    board.top() + b * board.height(),
                ),
            );
            let texture = self.image_texture.get_or_insert_with(|| {
                let max_size = ui.ctx().input(|input| input.max_texture_side) as u32;
                let image = if im.width().max(im.height()) > max_size {
                    let ratio = max_size as f32 / im.width().max(im.height()) as f32;
                    std::borrow::Cow::Owned(image::imageops::resize(
                        im,
                        (im.width() as f32 * ratio).max(1.0) as u32,
                        (im.height() as f32 * ratio).max(1.0) as u32,
                        image::imageops::FilterType::Triangle,
                    ))
                } else {
                    std::borrow::Cow::Borrowed(im)
                };
                ui.ctx().load_texture(
                    "pcb",
                    egui::ColorImage::from_gray(
                        [image.width() as usize, image.height() as usize],
                        image.as_raw(),
                    ),
                    egui::TextureOptions::LINEAR,
                )
            });
            let u = if self.settings.mirror_x { 1.0 } else { 0.0 };
            let v = if self.settings.mirror_y { 1.0 } else { 0.0 };
            painter.image(
                texture.id(),
                image_rect,
                Rect {
                    min: egui::pos2(u, v),
                    max: egui::pos2(1.0 - u, 1.0 - v),
                },
                Color32::WHITE,
            );
            if self.image_selected {
                painter.rect_stroke(image_rect, 0.0, Stroke::new(1.5_f32, selection));
                for point in [
                    image_rect.left_top(),
                    image_rect.right_top(),
                    image_rect.left_bottom(),
                    image_rect.right_bottom(),
                ] {
                    painter.rect_filled(
                        Rect::from_center_size(point, Vec2::splat(8.0)),
                        1.0,
                        selection,
                    );
                }
            }
            if can_move && !self.show_image_dimensions {
                self.edit_image(ui, board, image_rect);
            }
        } else if let Some(program) = &self.imported {
            let (mut travel, mut mark) = (Vec::new(), Vec::new());
            let stride = program.segments.len().div_ceil(30_000).max(1);
            for segment in program.segments.iter().step_by(stride) {
                if !segment.laser && !self.preferences.show_rapid_moves {
                    continue;
                }
                let points = [to_screen(segment.from), to_screen(segment.to)];
                let shape = egui::Shape::line_segment(
                    points,
                    if segment.laser {
                        let orange = if dark {
                            Color32::from_rgb(255, 164, 87)
                        } else {
                            Color32::from_rgb(171, 75, 0)
                        };
                        Stroke::new(1.3_f32, orange)
                    } else {
                        Stroke::new(1.0_f32, gray(105, 145))
                    },
                );
                if segment.laser {
                    mark.push(shape);
                } else {
                    travel.push(shape);
                }
            }
            painter.extend(travel);
            painter.extend(mark);
        }
        if let Some((x, y)) = self
            .machine_pos
            .filter(|_| self.preferences.show_laser_position)
        {
            let p = to_screen([x, y]);
            if board.contains(p) {
                let stroke = Stroke::new(2.0_f32, Color32::RED);
                painter.line_segment([p - egui::vec2(8.0, 0.0), p + egui::vec2(8.0, 0.0)], stroke);
                painter.line_segment([p - egui::vec2(0.0, 8.0), p + egui::vec2(0.0, 8.0)], stroke);
            }
        }
        if self.preferences.double_click_jog
            && can_move
            && !self.show_image_dimensions
            && response.double_clicked()
        {
            if let Some(pos) = response
                .interact_pointer_pos()
                .filter(|pos| board.contains(*pos))
            {
                let [x, y] = to_work(pos);
                self.send(&format!("G90\nG0 X{x:.3} Y{y:.3}"));
            }
        }
    }

    fn edit_image(&mut self, ui: &egui::Ui, board: Rect, image_rect: Rect) {
        let (pressed, down, pointer, window_focused) = ui.ctx().input(|input| {
            (
                input.pointer.primary_pressed(),
                input.pointer.primary_down(),
                input.pointer.interact_pos(),
                input.focused,
            )
        });
        if !down || !window_focused {
            self.image_drag = None;
        }
        let over_image =
            |p: &Pos2| board.expand(4.0).contains(*p) && image_rect.expand(8.0).contains(*p);
        if pressed {
            if let Some(p) = pointer.filter(over_image) {
                let (x_edge, y_edge) = image_edges(p, image_rect);
                self.image_selected = true;
                self.image_drag = Some(ImageDrag {
                    pointer: p,
                    bounds: self.image_box.unwrap_or(FULL_BOX),
                    x_edge,
                    y_edge,
                });
            } else {
                self.image_selected = false;
            }
        }
        if let Some((dx, dy)) = self
            .image_drag
            .map(|drag| (drag.x_edge, drag.y_edge))
            .or_else(|| {
                pointer
                    .filter(over_image)
                    .map(|p| image_edges(p, image_rect))
            })
        {
            ui.ctx().set_cursor_icon(match (dx, dy) {
                (Some(0), Some(1)) | (Some(2), Some(3)) => CursorIcon::ResizeNwSe,
                (Some(_), Some(_)) => CursorIcon::ResizeNeSw,
                (Some(_), None) => CursorIcon::ResizeHorizontal,
                (None, Some(_)) => CursorIcon::ResizeVertical,
                _ => CursorIcon::Move,
            });
        }
        if let (Some(drag), Some(pointer)) = (self.image_drag, pointer) {
            let delta = pointer - drag.pointer;
            if delta == Vec2::ZERO && self.image_box.unwrap_or(FULL_BOX) == drag.bounds {
                return;
            }
            let mut bounds = drag.bounds;
            let (dx, dy) = (delta.x / board.width(), delta.y / board.height());
            if drag.x_edge.is_none() && drag.y_edge.is_none() {
                let dx = dx.clamp(-bounds[0], 1.0 - bounds[2]);
                let dy = dy.clamp(-bounds[1], 1.0 - bounds[3]);
                bounds[0] += dx;
                bounds[2] += dx;
                bounds[1] += dy;
                bounds[3] += dy;
            } else {
                let min_w = (0.1 / self.settings.width_mm).min(bounds[2] - bounds[0]);
                let min_h = (0.1 / self.settings.height_mm).min(bounds[3] - bounds[1]);
                match drag.x_edge {
                    Some(0) => bounds[0] = (bounds[0] + dx).clamp(0.0, bounds[2] - min_w),
                    Some(_) => bounds[2] = (bounds[2] + dx).clamp(bounds[0] + min_w, 1.0),
                    None => {}
                }
                match drag.y_edge {
                    Some(1) => bounds[1] = (bounds[1] + dy).clamp(0.0, bounds[3] - min_h),
                    Some(_) => bounds[3] = (bounds[3] + dy).clamp(bounds[1] + min_h, 1.0),
                    None => {}
                }
            }
            self.set_image_box(bounds);
        }
    }
}

fn image_edges(p: Pos2, rect: Rect) -> (Option<usize>, Option<usize>) {
    let edge = |coord: f32, min: f32, max: f32, a, b| {
        let (dmin, dmax) = ((coord - min).abs(), (coord - max).abs());
        if dmin.min(dmax) > 8.0 {
            None
        } else if dmin <= dmax {
            Some(a)
        } else {
            Some(b)
        }
    };
    (
        edge(p.x, rect.left(), rect.right(), 0, 2),
        edge(p.y, rect.top(), rect.bottom(), 1, 3),
    )
}

fn dimension(
    ui: &mut egui::Ui,
    name: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    ui.add(
        egui::DragValue::new(value)
            .range(range)
            .speed(0.1)
            .fixed_decimals(2)
            .prefix(name)
            .suffix(" mm"),
    )
    .changed()
}

fn hatch_label(hatch: Hatch) -> &'static str {
    match hatch {
        Hatch::Horizontal => "Horizontal",
        Hatch::Vertical => "Vertical",
        Hatch::Cross => "Croisé",
        Hatch::Follow => "Suivi de ligne",
    }
}

fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
