use anyhow::{Context, Result};
use image::{DynamicImage, GrayImage, ImageReader};
use std::path::Path;

const SVG_DPI: f32 = 96.0;
const SVG_RASTER_SCALE: f32 = 4.0;
const MAX_SVG_RASTER_SIDE: f32 = 4096.0;

pub struct LoadedImage {
    pub pixels: GrayImage,
    pub size_mm: Option<[f32; 2]>,
}

pub fn load(path: &Path) -> Result<LoadedImage> {
    let ext = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "svg" {
        return load_svg(&std::fs::read(path)?);
    }
    // An exported file can have a different format from its extension.
    let img = ImageReader::open(path)
        .with_context(|| format!("Impossible d’ouvrir {}", path.display()))?
        .with_guessed_format()
        .context("Impossible de lire la signature de l’image")?
        .decode()
        .with_context(|| format!("Impossible de décoder {}", path.display()))?;
    Ok(LoadedImage {
        pixels: img.to_luma8(),
        size_mm: None,
    })
}

fn load_svg(data: &[u8]) -> Result<LoadedImage> {
    let options = usvg::Options {
        dpi: SVG_DPI,
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(data, &options).context("SVG invalide")?;
    // Use the unrounded viewport rather than the raster's integer dimensions.
    let viewport = tree.size();
    let size_mm = [viewport.width(), viewport.height()].map(|px| px * 25.4 / SVG_DPI);
    // Sample thin strokes above CSS resolution without changing their size in mm.
    let scale = SVG_RASTER_SCALE.min(MAX_SVG_RASTER_SIDE / viewport.width().max(viewport.height()));
    let [width, height] = [viewport.width(), viewport.height()]
        .map(|px| (px * scale).ceil().clamp(1.0, MAX_SVG_RASTER_SIDE) as u32);
    let mut pix = resvg::tiny_skia::Pixmap::new(width, height).context("Taille SVG trop grande")?;
    // Composite onto white before dropping alpha so clear areas don't become black.
    pix.fill(resvg::tiny_skia::Color::WHITE);
    let transform = resvg::tiny_skia::Transform::from_scale(
        width as f32 / viewport.width(),
        height as f32 / viewport.height(),
    );
    resvg::render(&tree, transform, &mut pix.as_mut());
    let raster =
        image::RgbaImage::from_raw(width, height, pix.take()).context("Raster SVG impossible")?;
    Ok(LoadedImage {
        pixels: DynamicImage::ImageRgba8(raster).to_luma8(),
        size_mm: Some(size_mm),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_preserves_a_thin_mark_at_the_bottom_edge() {
        let svg =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 96 96">
            <path d="M 1 95.875 H 95" stroke="black" stroke-width="0.25"/>
        </svg>"#;
        let image = load_svg(svg).unwrap();
        let x = image.pixels.width() / 2;
        assert_eq!(image.pixels.get_pixel(x, 0)[0], 255);
        assert!(image.pixels.get_pixel(x, image.pixels.height() - 1)[0] < 128);
    }

    #[test]
    fn svg_dimensions_use_the_viewport_and_css_units() {
        for (width, height, expected) in [
            ("37.25mm", "1.5in", [37.25, 38.1]),
            ("96px", "192", [25.4, 50.8]),
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 400 300"><rect width="400" height="300"/></svg>"#
            );
            let size = load_svg(svg.as_bytes()).unwrap().size_mm.unwrap();
            for (actual, expected) in size.into_iter().zip(expected) {
                assert!((actual - expected).abs() < 0.001);
            }
        }
    }
}
