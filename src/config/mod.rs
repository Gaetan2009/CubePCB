use crate::cam::toolpath::{Hatch, Settings};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{codecs::png::PngEncoder, ExtendedColorType, GrayImage, ImageEncoder};
use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};

const PROJECT_VERSION: u32 = 1;
const DEFAULTS_VERSION: u32 = 1;
const MAX_PROJECT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DEFAULTS_BYTES: u64 = 64 * 1024;
pub const JOG_STEP_RANGE: std::ops::RangeInclusive<f32> = 0.1..=50.0;
pub const GLASS_OPACITY_RANGE: std::ops::RangeInclusive<u8> = 40..=90;

fn default_jog_step_mm() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaserScale {
    pub rated_watts: f32,
    pub max_s: u16,
}

impl Default for LaserScale {
    fn default() -> Self {
        Self {
            rated_watts: 10.0,
            max_s: 1000,
        }
    }
}

impl LaserScale {
    pub fn watts(self, permille: u16) -> f32 {
        f32::from(permille) / 1000.0 * self.rated_watts
    }

    pub fn permille(self, watts: f32) -> u16 {
        (watts / self.rated_watts * 1000.0)
            .round()
            .clamp(0.0, 1000.0) as u16
    }

    pub fn spindle(self, permille: u16) -> u16 {
        ((u32::from(permille.min(1000)) * u32::from(self.max_s) + 500) / 1000) as u16
    }
}

#[derive(Serialize, Deserialize)]
pub struct StartupDefaults {
    pub version: u32,
    pub settings: Settings,
    pub scale: LaserScale,
    pub aim_power: u16,
    pub image_box: Option<[f32; 4]>,
    #[serde(default = "default_jog_step_mm")]
    pub jog_step_mm: f32,
    #[serde(default)]
    pub preferences: Preferences,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    #[default]
    Dark,
    Light,
    System,
    LiquidGlass,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub theme: AppTheme,
    pub glass_opacity: u8,
    pub glass_acrylic: bool,
    pub zoom_percent: u16,
    pub show_grid: bool,
    pub grid_spacing_mm: f32,
    pub show_laser_position: bool,
    pub show_rapid_moves: bool,
    pub double_click_jog: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: AppTheme::Dark,
            glass_opacity: 53,
            glass_acrylic: false,
            zoom_percent: 100,
            show_grid: true,
            grid_spacing_mm: 10.0,
            show_laser_position: true,
            show_rapid_moves: true,
            double_click_jog: true,
        }
    }
}

impl Default for StartupDefaults {
    fn default() -> Self {
        Self::new(
            Settings::default(),
            LaserScale::default(),
            100,
            None,
            default_jog_step_mm(),
        )
    }
}

impl StartupDefaults {
    pub fn new(
        settings: Settings,
        scale: LaserScale,
        aim_power: u16,
        image_box: Option<[f32; 4]>,
        jog_step_mm: f32,
    ) -> Self {
        Self {
            version: DEFAULTS_VERSION,
            settings,
            scale,
            aim_power,
            image_box,
            jog_step_mm,
            preferences: Preferences::default(),
        }
    }

    pub fn read_or_default(path: &Path) -> Result<Self> {
        match Self::read(path) {
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(Self::default())
            }
            result => result,
        }
    }

    pub fn read(path: &Path) -> Result<Self> {
        let metadata = path
            .metadata()
            .with_context(|| format!("Impossible de lire {}", path.display()))?;
        ensure!(
            metadata.len() <= MAX_DEFAULTS_BYTES,
            "Fichier de réglages trop volumineux"
        );
        let source = read_json(path)?;
        let defaults: Self = serde_json::from_slice(json_without_bom(&source))
            .context("JSON des réglages par défaut invalide")?;
        defaults.validate()?;
        Ok(defaults)
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let mut data = serde_json::to_string_pretty(self)?;
        data.push('\n');
        write_atomic(path, data.as_bytes())
            .with_context(|| format!("Impossible d’enregistrer {}", path.display()))
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == DEFAULTS_VERSION,
            "Version de defaults.json non prise en charge"
        );
        ensure!(
            JOG_STEP_RANGE.contains(&self.jog_step_mm),
            "Pas de déplacement hors limites"
        );
        ensure!(
            (90..=125).contains(&self.preferences.zoom_percent),
            "Taille de l’interface hors limites"
        );
        ensure!(
            GLASS_OPACITY_RANGE.contains(&self.preferences.glass_opacity),
            "Opacité du verre hors limites"
        );
        ensure!(
            (1.0..=100.0).contains(&self.preferences.grid_spacing_mm),
            "Maille de la grille hors limites"
        );
        validate_parameters(&self.settings, self.scale, self.aim_power, self.image_box)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Asset {
    Image { name: String, png: String },
    Gcode { name: String, source: String },
}

impl Asset {
    pub fn image(name: String, pixels: &GrayImage) -> Result<Self> {
        let mut png = Vec::new();
        PngEncoder::new(&mut png).write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            ExtendedColorType::L8,
        )?;
        Ok(Self::Image {
            name,
            png: STANDARD.encode(png),
        })
    }

    pub fn decode_image(png: &str) -> Result<GrayImage> {
        let bytes = STANDARD.decode(png).context("Image intégrée illisible")?;
        Ok(image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.to_luma8())
    }
}

#[derive(Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub settings: Settings,
    pub scale: LaserScale,
    pub aim_power: u16,
    pub image_box: Option<[f32; 4]>,
    pub asset: Option<Asset>,
}

impl Project {
    pub fn new(
        settings: Settings,
        scale: LaserScale,
        aim_power: u16,
        image_box: Option<[f32; 4]>,
        asset: Option<Asset>,
    ) -> Self {
        Self {
            version: PROJECT_VERSION,
            settings,
            scale,
            aim_power,
            image_box,
            asset,
        }
    }

    pub fn read(path: &Path) -> Result<Self> {
        ensure!(
            path.metadata()?.len() <= MAX_PROJECT_BYTES,
            "Projet trop volumineux"
        );
        let project: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        project.validate()?;
        Ok(project)
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let data = toml::to_string(self)?;
        ensure!(
            data.len() as u64 <= MAX_PROJECT_BYTES,
            "Projet trop volumineux"
        );
        write_atomic(path, data.as_bytes()).context("Impossible d’enregistrer le projet")
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == PROJECT_VERSION,
            "Version de projet non prise en charge"
        );
        validate_parameters(&self.settings, self.scale, self.aim_power, self.image_box)
    }
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let folder = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let temporary = folder.join(format!(".cubepcb-{}-{stamp}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let written = file.write_all(data).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    Ok(result?)
}

fn validate_parameters(
    s: &Settings,
    scale: LaserScale,
    aim_power: u16,
    image_box: Option<[f32; 4]>,
) -> Result<()> {
    ensure!(
        (1.0..=1000.0).contains(&s.width_mm) && (1.0..=1000.0).contains(&s.height_mm),
        "Dimensions du plan invalides"
    );
    ensure!(
        (0.01..=10.0).contains(&s.pitch_mm)
            && s.kerf_mm.is_finite()
            && s.dpi.is_finite()
            && (0.0..=1000.0).contains(&s.material_thickness_mm),
        "Paramètres CAM invalides"
    );
    ensure!(
        (1.0..=10000.0).contains(&s.feed) && s.power <= 1000 && (1..=15).contains(&s.passes),
        "Vitesse, puissance ou nombre de passes invalide"
    );
    ensure!(
        (1.0..=100.0).contains(&scale.rated_watts) && scale.max_s > 0 && aim_power <= 200,
        "Échelle de puissance ou viseur invalide"
    );
    if let Some([l, t, r, b]) = image_box {
        ensure!(
            0.0 <= l && l < r && r <= 1.0 && 0.0 <= t && t < b && b <= 1.0,
            "Cotes de l’image invalides"
        );
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub feed_mm_min: f32,
    pub power_w: f32,
    pub passes: u8,
    pub hatch: Hatch,
    pub dynamic: bool,
    pub pitch_mm: f32,
}

impl Preset {
    pub fn apply(&self, settings: &mut Settings, scale: LaserScale) {
        settings.feed = self.feed_mm_min;
        settings.power = scale.permille(self.power_w);
        settings.passes = self.passes;
        settings.hatch = self.hatch;
        settings.dynamic = self.dynamic;
        settings.pitch_mm = self.pitch_mm;
    }
}

pub fn presets_path() -> std::path::PathBuf {
    companion_path("presets.json")
}

pub fn defaults_path() -> std::path::PathBuf {
    companion_path("defaults.json")
}

fn companion_path(file_name: &str) -> std::path::PathBuf {
    let alongside_exe = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(file_name));
    let in_current_dir = std::env::current_dir().unwrap_or_default().join(file_name);
    match alongside_exe {
        Some(path) if path.exists() || !in_current_dir.exists() => path,
        _ => in_current_dir,
    }
}

fn read_json(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("Impossible de lire {}", path.display()))
}

fn json_without_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

pub fn load_presets(path: &Path) -> Result<Vec<Preset>> {
    let bytes = read_json(path)?;
    let source = json_without_bom(&bytes);
    let presets: Vec<Preset> =
        serde_json::from_slice(source).context("JSON des préréglages invalide")?;
    let mut names = std::collections::HashSet::new();
    for (index, preset) in presets.iter().enumerate() {
        let name = preset.name.trim();
        ensure!(
            !name.is_empty(),
            "Préréglage n°{} : le nom est vide",
            index + 1
        );
        ensure!(
            names.insert(name),
            "Le préréglage « {name} » existe en double"
        );
        ensure!(
            (100.0..=10000.0).contains(&preset.feed_mm_min),
            "« {name} » : feed_mm_min doit être entre 100 et 10 000"
        );
        ensure!(
            (0.0..=100.0).contains(&preset.power_w),
            "« {name} » : power_w doit être entre 0 et 100"
        );
        ensure!(
            (1..=15).contains(&preset.passes),
            "« {name} » : passes doit être entre 1 et 15"
        );
        ensure!(
            (0.01..=10.0).contains(&preset.pitch_mm),
            "« {name} » : pitch_mm doit être entre 0,01 et 10"
        );
    }
    Ok(presets)
}
