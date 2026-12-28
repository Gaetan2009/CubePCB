use anyhow::{Context, Result};
use image::{DynamicImage, GrayImage, ImageReader};
use std::path::Path;
pub fn load(path: &Path) -> Result<GrayImage> {
    let ext = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let img: DynamicImage = if ext == "svg" {
        let data = std::fs::read(path)?;
        let tree =
            usvg::Tree::from_data(&data, &usvg::Options::default()).context("SVG invalide")?;
        let size = tree.size().to_int_size();
        let mut pix = resvg::tiny_skia::Pixmap::new(size.width().max(1), size.height().max(1))
            .context("Taille SVG trop grande")?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::default(),
            &mut pix.as_mut(),
        );
        DynamicImage::ImageRgba8(
            image::RgbaImage::from_raw(size.width(), size.height(), pix.data().to_vec())
                .context("Raster SVG impossible")?,
        )
    } else {
        // An exported file can have a different format from its extension.
        ImageReader::open(path)
            .with_context(|| format!("Impossible d’ouvrir {}", path.display()))?
            .with_guessed_format()
            .context("Impossible de lire la signature de l’image")?
            .decode()
            .with_context(|| format!("Impossible de décoder {}", path.display()))?
    };
    Ok(img.to_luma8())
}
