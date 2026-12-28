mod workspace;

use crate::{
    cam::{
        gcode,
        imported::Imported,
        toolpath::{self, Hatch, Settings},
    },
    comm::{self, Event, Link},
    config::{self, LaserScale, Preset, StartupDefaults},
};
use eframe::egui;
use image::GrayImage;
use std::path::PathBuf;

pub struct CubePcbApp {
    ports: Vec<String>,
    selected: usize,
    link: Option<Link>,
    link_ready: bool,
    log: Vec<String>,
    image: Option<GrayImage>,
    image_texture: Option<egui::TextureHandle>,
    gcode_source: Option<String>,
    imported: Option<Imported>,
    project_path: Option<PathBuf>,
    defaults_path: PathBuf,
    defaults_error: Option<String>,
    default_image_box: Option<[f32; 4]>,
    scale: LaserScale,
    show_machine_settings: bool,
    show_image_dimensions: bool,
    preset_name: Option<String>,
    presets: Vec<Preset>,
    presets_path: PathBuf,
    presets_error: Option<String>,
    path: String,
    settings: Settings,
    gcode: String,
    status: String,
    job_lines: usize,
    job_total: usize,
    job_seconds: f32,
    confirm_start: bool,
    laser_aim_on: bool,
    laser_aim_power: u16,
    image_box: Option<[f32; 4]>,
    image_drag: Option<workspace::ImageDrag>,
    image_selected: bool,
    machine_pos: Option<(f32, f32)>,
    machine_state: String,
    job_started: Option<std::time::Instant>,
    estimated_secs: f32,
}
impl CubePcbApp {
    pub fn new() -> Self {
        let (link, status) = match Link::detect() {
            Ok(link) => (Some(link), "Recherche de GRBL…".into()),
            Err(error) => (None, error.to_string()),
        };
        let presets_path = config::presets_path();
        let (presets, presets_error) = match config::load_presets(&presets_path) {
            Ok(presets) => (presets, None),
            Err(error) => (Vec::new(), Some(format!("{error:#}"))),
        };
        let defaults_path = config::defaults_path();
        let (defaults, defaults_error) = match StartupDefaults::read(&defaults_path) {
            Ok(defaults) => (defaults, None),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                (StartupDefaults::default(), None)
            }
            Err(error) => (StartupDefaults::default(), Some(format!("{error:#}"))),
        };
        let log = defaults_error.iter().cloned().collect();
        Self {
            ports: comm::ports(),
            selected: 0,
            link,
            link_ready: false,
            log,
            image: None,
            image_texture: None,
            gcode_source: None,
            imported: None,
            project_path: None,
            defaults_path,
            defaults_error,
            default_image_box: defaults.image_box,
            scale: defaults.scale,
            show_machine_settings: false,
            show_image_dimensions: false,
            preset_name: None,
            presets,
            presets_path,
            presets_error,
            path: String::new(),
            settings: defaults.settings,
            gcode: String::new(),
            status,
            job_lines: 0,
            job_total: 0,
            job_seconds: 0.0,
            confirm_start: false,
            laser_aim_on: false,
            laser_aim_power: defaults.aim_power,
            image_box: None,
            image_drag: None,
            image_selected: false,
            machine_pos: None,
            machine_state: String::new(),
            job_started: None,
            estimated_secs: 0.0,
        }
    }
    fn send(&mut self, s: &str) -> bool {
        if !self.link_ready {
            return false;
        }
        if let Some(l) = &self.link {
            match l.send(s) {
                Ok(()) => return true,
                Err(error) => {
                    self.link_ready = false;
                    self.status = error.to_string();
                    self.log.push(self.status.clone());
                }
            }
        }
        false
    }
    fn prepare(&mut self) {
        self.gcode.clear();
        if self.gcode_source.is_some() {
            self.refresh_import();
            if let Some(program) = &self.imported {
                self.gcode.clone_from(&program.gcode);
                self.estimated_secs = program.seconds;
                self.status = format!("Trajet importé · {} lignes", self.gcode.lines().count());
            }
            return;
        }
        if let Some(im) = &self.image {
            let b = self.image_box.unwrap_or([0.0, 0.0, 1.0, 1.0]);
            let mut cam_settings = self.settings.clone();
            cam_settings.width_mm *= b[2] - b[0];
            cam_settings.height_mm *= b[3] - b[1];
            cam_settings.power = self.scale.spindle(self.settings.power);
            let generated = if cam_settings.hatch == Hatch::Follow {
                toolpath::follow_lines(im, &cam_settings)
            } else {
                toolpath::raster(im, &cam_settings)
            };
            match generated {
                Ok(m) => {
                    let mut m = m;
                    // CAM moves start at the top left. GRBL work coordinates start
                    // at the bottom left, so place the image and flip Y once.
                    let dx = b[0] * self.settings.width_mm;
                    let dy = (1.0 - b[3]) * self.settings.height_mm;
                    for p in &mut m {
                        p.x += dx;
                        p.y = dy + cam_settings.height_mm - p.y;
                    }
                    self.gcode = gcode::generate(&m, &cam_settings);
                    self.estimated_secs = estimate_seconds(&self.gcode);
                    self.status = format!("Trajet prêt: {} lignes", self.gcode.lines().count())
                }
                Err(e) => self.status = e.to_string(),
            }
        }
    }
}
impl eframe::App for CubePcbApp {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(l) = &self.link {
            while let Ok(ev) = l.rx.try_recv() {
                match ev {
                    Event::Probing(port) => self.status = format!("Attente de GRBL sur {port}…"),
                    Event::Connected(port) => {
                        self.link_ready = true;
                        if let Some(index) = self.ports.iter().position(|p| p == &port) {
                            self.selected = index;
                        } else {
                            self.selected = self.ports.len();
                            self.ports.push(port.clone());
                        }
                        self.status = format!("GRBL connecté sur {port}");
                    }
                    Event::Line(s) => {
                        if s.starts_with('<') {
                            self.machine_pos = parse_position(&s);
                            self.machine_state = s
                                .trim_start_matches('<')
                                .split(['|', '>'])
                                .next()
                                .unwrap_or_default()
                                .to_owned();
                        } else {
                            if s.starts_with("error:") || s.starts_with("ALARM:") {
                                self.status = format!("GRBL: {s}");
                                self.job_started = None;
                            }
                            self.log.push(s);
                        }
                    }
                    Event::Disconnected(e) => {
                        self.log.push(e.clone());
                        self.status = if e.contains(" / ") {
                            "Aucun port n’a répondu. Détail dans la console.".into()
                        } else {
                            format!("Déconnecté · {e}")
                        };
                        self.link = None;
                        self.link_ready = false;
                        self.machine_pos = None;
                        self.machine_state.clear();
                        self.job_started = None;
                        self.confirm_start = false;
                        self.laser_aim_on = false;
                        break;
                    }
                    Event::Progress(a, b) => {
                        self.job_lines = a;
                        self.job_total = b;
                        self.status = format!("{a}/{b}")
                    }
                }
            }
        }
        if self.job_started.is_some()
            && self.job_total > 0
            && self.job_lines >= self.job_total
            && self.machine_state == "Idle"
        {
            self.job_started = None;
        }
        egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| self.menu_bar(ui));
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("CubePCB");
                ui.separator();
                ui.label(&self.status);
                if self.link_ready && !self.machine_state.is_empty() {
                    ui.label(&self.machine_state);
                }
                if self.job_started.is_some() {
                    let total = self.job_total.max(1) as f32;
                    let ratio = (self.job_lines as f32 / total).clamp(0.0, 1.0);
                    let left = (self.job_seconds * (1.0 - ratio)).max(0.0);
                    ui.label(format!(
                        "Restant estimé: {:02}:{:02}",
                        (left as u64) / 60,
                        left as u64 % 60
                    ));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("■ STOP / Reset").clicked() && self.send("\u{18}") {
                        self.laser_aim_on = false;
                        self.job_started = None;
                        self.status = "Reset envoyé".into()
                    }
                    let aim_label = if self.laser_aim_on {
                        "◎ Couper le viseur".into()
                    } else {
                        format!("◎ Viseur ({:.2} W)", self.scale.watts(self.laser_aim_power))
                    };
                    if ui
                        .add_enabled(
                            self.link_ready && self.job_started.is_none(),
                            egui::Button::new(aim_label),
                        )
                        .on_hover_text("Puissance nominale calculée à partir de la consigne GRBL")
                        .clicked()
                    {
                        if self.laser_aim_on {
                            if self.send("M5 S0\nG0") {
                                self.laser_aim_on = false;
                            }
                        } else {
                            self.laser_aim_on = self.apply_aim_power();
                        }
                    }
                    if ui
                        .add_enabled(
                            self.link_ready && self.has_asset() && self.job_started.is_none(),
                            egui::Button::new("▶ Démarrer"),
                        )
                        .clicked()
                    {
                        if self.gcode.is_empty() {
                            self.prepare()
                        }
                        if !self.gcode.is_empty() {
                            self.confirm_start = true;
                        }
                    }
                });
            });
        });
        egui::SidePanel::left("connect")
            .resizable(true)
            .default_width(260.)
            .show(ctx, |ui| {
                ui.heading("Connexion GRBL");
                if ui
                    .add_enabled(self.link.is_none(), egui::Button::new("↻ Détecter GRBL"))
                    .clicked()
                {
                    self.ports = comm::ports();
                    self.selected = self.selected.min(self.ports.len().saturating_sub(1));
                    match Link::detect() {
                        Ok(link) => {
                            self.link = Some(link);
                            self.status = "Recherche de GRBL…".into();
                        }
                        Err(error) => self.status = error.to_string(),
                    }
                }
                if self.ports.is_empty() {
                    ui.label("Aucun port COM/tty. Bluetooth SPP appairé apparaît ici.");
                } else {
                    egui::ComboBox::from_label("Port")
                        .selected_text(self.ports.get(self.selected).cloned().unwrap_or_default())
                        .show_ui(ui, |ui| {
                            for (i, p) in self.ports.iter().enumerate() {
                                ui.selectable_value(&mut self.selected, i, p);
                            }
                        });
                }
                if self.link.is_none() {
                    if ui.button("Connecter 115200").clicked() {
                        if let Some(p) = self.ports.get(self.selected) {
                            match Link::open(p.clone()) {
                                Ok(l) => {
                                    self.link = Some(l);
                                    self.status = format!("Attente de GRBL sur {p}…");
                                }
                                Err(e) => self.status = e.to_string(),
                            }
                        }
                    }
                } else if ui.button("Déconnecter").clicked() {
                    self.link = None;
                    self.link_ready = false;
                    self.machine_pos = None;
                    self.machine_state.clear();
                    self.job_started = None;
                    self.confirm_start = false;
                    self.laser_aim_on = false;
                    self.status = "Déconnecté".into()
                }
                ui.separator();
                ui.heading("Jog");
                ui.horizontal(|ui| {
                    ui.label("Pas mm");
                });
                for (label, cmd) in [
                    ("←", "G91\nG0 X-1\nG90"),
                    ("↑", "G91\nG0 Y1\nG90"),
                    ("↓", "G91\nG0 Y-1\nG90"),
                    ("→", "G91\nG0 X1\nG90"),
                ] {
                    if ui
                        .add_enabled(self.link_ready, egui::Button::new(label))
                        .clicked()
                    {
                        self.send(cmd);
                    }
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.link_ready, egui::Button::new("Home $H"))
                        .clicked()
                    {
                        self.send("$H");
                    }
                    if ui
                        .add_enabled(self.link_ready, egui::Button::new("Set Origin"))
                        .clicked()
                    {
                        self.send("G92 X0 Y0");
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.link_ready, egui::Button::new("Pause !"))
                        .clicked()
                    {
                        self.send("!");
                    }
                    if ui
                        .add_enabled(self.link_ready, egui::Button::new("Resume ~"))
                        .clicked()
                    {
                        self.send("~");
                    }
                });
                ui.separator();
                ui.heading("Console");
                if ui.button("Effacer logs").clicked() {
                    self.log.clear()
                }
                egui::ScrollArea::vertical()
                    .max_height(240.)
                    .show(ui, |ui| {
                        for l in self.log.iter().rev().take(100) {
                            ui.monospace(l);
                        }
                    });
            });
        egui::SidePanel::right("settings")
            .resizable(true)
            .default_width(290.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.settings_panel(ui));
            });
        egui::CentralPanel::default().show(ctx, |ui| self.canvas(ui));
        self.image_dimensions_window(ctx);
        self.machine_settings(ctx);
        if self.confirm_start {
            egui::Window::new("Confirmer le travail laser").collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label("Le laser peut démarrer immédiatement. Vérifiez la zone, le point zéro, la ventilation et la protection oculaire.");
                ui.horizontal(|ui| {
                    if ui.button("Annuler").clicked() { self.confirm_start = false; }
                    if ui.add_enabled(self.link_ready, egui::Button::new("Démarrer le job")).clicked() {
                        self.prepare();
                        if self.gcode.is_empty() {
                            self.confirm_start = false;
                            return;
                        }
                        let job = self.gcode.clone();
                        self.confirm_start = false;
                        if self.send(&job) {
                            self.job_lines = 0;
                            self.job_total = job.lines().filter(|line| !line.trim().is_empty()).count();
                            self.job_seconds = self.estimated_secs;
                            self.job_started = Some(std::time::Instant::now());
                            self.laser_aim_on = false;
                        }
                    }
                });
            });
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

fn parse_position(status: &str) -> Option<(f32, f32)> {
    let fields: Vec<&str> = status.split('|').collect();
    // The preview and emitted G-code use work coordinates (G54/WPos). Never
    // switch to MPos while a job is running or the cursor visibly jumps by WCO.
    let field = fields
        .iter()
        .copied()
        .find(|s| s.starts_with("WPos:"))
        .or_else(|| fields.iter().copied().find(|s| s.starts_with("MPos:")))?;
    let mut xyz = field.split(':').nth(1)?.split(',');
    Some((xyz.next()?.parse().ok()?, xyz.next()?.parse().ok()?))
}

fn estimate_seconds(program: &str) -> f32 {
    let (mut x, mut y, mut feed, mut total) = (0.0f32, 0.0f32, 1000.0f32, 0.0f32);
    for line in program.lines() {
        let rapid = line.starts_with("G0 ");
        let (old_x, old_y) = (x, y);
        for word in line.split_whitespace() {
            if let Some(v) = word.strip_prefix('F') {
                feed = v.parse().unwrap_or(feed);
            }
            if let Some(v) = word.strip_prefix('X') {
                x = v.parse().unwrap_or(x);
            }
            if let Some(v) = word.strip_prefix('Y') {
                y = v.parse().unwrap_or(y);
            }
        }
        let distance = ((x - old_x).powi(2) + (y - old_y).powi(2)).sqrt();
        total += distance / if rapid { 3000.0 } else { feed.max(1.0) } * 60.0;
    }
    total.max(1.0)
}
