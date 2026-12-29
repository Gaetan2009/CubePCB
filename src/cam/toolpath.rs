use anyhow::{bail, Result};
use image::GrayImage;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Hatch {
    Horizontal,
    Vertical,
    Cross,
    Follow,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub width_mm: f32,
    pub height_mm: f32,
    pub dpi: f32,
    pub invert: bool,
    pub mirror_x: bool,
    pub mirror_y: bool,
    pub pitch_mm: f32,
    pub kerf_mm: f32,
    #[serde(default)]
    pub material_thickness_mm: f32,
    pub hatch: Hatch,
    pub feed: f32,
    pub power: u16,
    pub passes: u8,
    pub dynamic: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            width_mm: 120.,
            height_mm: 120.,
            dpi: 254.,
            invert: false,
            mirror_x: false,
            // CubePCB starts with a vertical mirror applied to the artwork.
            mirror_y: true,
            pitch_mm: 0.15,
            kerf_mm: 0.,
            material_thickness_mm: 0.,
            hatch: Hatch::Horizontal,
            feed: 1200.,
            power: 250,
            passes: 1,
            dynamic: true,
        }
    }
}
#[derive(Clone, Copy)]
pub struct Move {
    pub x: f32,
    pub y: f32,
    pub laser: bool,
}

// Reflection is its own inverse, so this maps both source and output pixels.
fn mirror_pixel(x: u32, y: u32, width: u32, height: u32, s: &Settings) -> (u32, u32) {
    let x = if s.mirror_x { width - 1 - x } else { x };
    let y = if s.mirror_y { height - 1 - y } else { y };
    (x, y)
}

pub fn raster(img: &GrayImage, s: &Settings) -> Result<Vec<Move>> {
    if s.width_mm <= 0. || s.height_mm <= 0. || s.pitch_mm <= 0. {
        bail!("Dimensions et pas doivent être positifs")
    }
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (sx, sy) = (s.width_mm / w, s.height_mm / h);
    let mut out = Vec::new();
    let mut scan = |vertical: bool| {
        // Horizontal: scan each image row across X. Vertical: scan each column across Y.
        let (major, minor) = if vertical {
            (h as u32, w as u32)
        } else {
            (w as u32, h as u32)
        };
        let step = ((s.pitch_mm / if vertical { sx } else { sy }).round() as u32).max(1);
        let mut reverse = false;
        let mut k = 0;
        while k < minor {
            let pixel = |j| {
                let along = if reverse { major - 1 - j } else { j };
                if vertical {
                    (k, along)
                } else {
                    (along, k)
                }
            };
            let burn = |j| {
                let (px, py) = pixel(j);
                let (ix, iy) = mirror_pixel(px, py, img.width(), img.height(), s);
                let luma = img.get_pixel(ix, iy)[0];
                if s.invert {
                    luma > 127
                } else {
                    luma < 127
                }
            };
            let point = |j, laser| {
                let (px, py) = pixel(j);
                Move {
                    x: (px as f32 + 0.5) * sx,
                    y: (py as f32 + 0.5) * sy,
                    laser,
                }
            };
            let mut j = 0;
            while j < major {
                if !burn(j) {
                    j += 1;
                    continue;
                }
                let start = j;
                j += 1;
                while j < major && burn(j) {
                    j += 1;
                }
                // A constant-power, straight run needs only its two endpoints.
                out.push(point(start, false));
                out.push(point(j - 1, true));
            }
            reverse = !reverse;
            k += step;
        }
    };
    scan(false);
    if matches!(s.hatch, Hatch::Vertical | Hatch::Cross) {
        scan(true)
    }
    Ok(out)
}

#[cfg(test)]
mod raster_tests {
    use super::*;

    #[test]
    fn scan_keeps_both_endpoints_and_lifts_for_each_gap() {
        let image =
            GrayImage::from_raw(6, 2, vec![0, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 0]).unwrap();
        let settings = Settings {
            width_mm: 6.0,
            height_mm: 2.0,
            pitch_mm: 1.0,
            mirror_y: false,
            ..Settings::default()
        };

        let points: Vec<_> = raster(&image, &settings)
            .unwrap()
            .into_iter()
            .map(|point| (point.x, point.y, point.laser))
            .collect();

        assert_eq!(
            points,
            [
                (0.5, 0.5, false),
                (2.5, 0.5, true),
                (4.5, 0.5, false),
                (5.5, 0.5, true),
                (5.5, 1.5, false),
                (5.5, 1.5, true),
                (3.5, 1.5, false),
                (1.5, 1.5, true),
            ]
        );
    }
}

/// Thins dark raster strokes to a one-pixel skeleton and follows each skeleton branch.
pub fn follow_lines(img: &GrayImage, s: &Settings) -> Result<Vec<Move>> {
    if s.width_mm <= 0. || s.height_mm <= 0. {
        bail!("Dimensions doivent être positives");
    }
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w < 3 || h < 3 {
        bail!("Image trop petite pour le suivi de ligne");
    }
    let mut mask: Vec<bool> = img
        .pixels()
        .map(|p| if s.invert { p[0] > 127 } else { p[0] < 127 })
        .collect();
    let at = |x: usize, y: usize| y * w + x;
    for _ in 0..100 {
        let mut changed = false;
        for phase in 0..2 {
            let mut remove = Vec::new();
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    if !mask[at(x, y)] {
                        continue;
                    }
                    let p = [
                        mask[at(x, y - 1)],
                        mask[at(x + 1, y - 1)],
                        mask[at(x + 1, y)],
                        mask[at(x + 1, y + 1)],
                        mask[at(x, y + 1)],
                        mask[at(x - 1, y + 1)],
                        mask[at(x - 1, y)],
                        mask[at(x - 1, y - 1)],
                    ];
                    let n = p.iter().filter(|v| **v).count();
                    let transitions = (0..8).filter(|i| !p[*i] && p[(*i + 1) % 8]).count();
                    let (a, b) = if phase == 0 {
                        (!p[0] || !p[2] || !p[4], !p[2] || !p[4] || !p[6])
                    } else {
                        (!p[0] || !p[2] || !p[6], !p[0] || !p[4] || !p[6])
                    };
                    if (2..=6).contains(&n) && transitions == 1 && a && b {
                        remove.push(at(x, y));
                    }
                }
            }
            for i in remove {
                mask[i] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let neighbors = |i: usize| {
        let x = i % w;
        let y = i / w;
        let mut v = Vec::new();
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let xx = x as isize + dx;
                let yy = y as isize + dy;
                if xx >= 0 && yy >= 0 && xx < w as isize && yy < h as isize {
                    let j = yy as usize * w + xx as usize;
                    if mask[j] {
                        // Keep diagonal links only when they are needed for continuity.
                        // Otherwise a staircase corner turns into a three-edge loop.
                        if dx != 0
                            && dy != 0
                            && (mask[y * w + xx as usize] || mask[yy as usize * w + x])
                        {
                            continue;
                        }
                        v.push(j);
                    }
                }
            }
        }
        v
    };
    let xy = |i: usize| {
        let (x, y) = mirror_pixel((i % w) as u32, (i / w) as u32, img.width(), img.height(), s);
        // Match raster: origin at the top left. The canvas-to-GRBL conversion
        // flips Y once when it places the moves in work coordinates.
        (
            (x as f32 + 0.5) * s.width_mm / w as f32,
            (y as f32 + 0.5) * s.height_mm / h as f32,
        )
    };
    let mut seen = std::collections::HashSet::<(usize, usize)>::new();
    let mut out = Vec::new();
    let mut starts: Vec<usize> = (0..mask.len())
        .filter(|i| mask[*i] && neighbors(*i).len() != 2)
        .collect();
    starts.sort_unstable();
    for start in starts
        .into_iter()
        .chain((0..mask.len()).filter(|i| mask[*i]))
    {
        for next in neighbors(start) {
            if !seen.insert((start.min(next), start.max(next))) {
                continue;
            }
            let mut path = vec![start, next];
            let (mut prev, mut cur) = (start, next);
            while cur != start {
                let adjacent = neighbors(cur);
                let [a, b] = adjacent.as_slice() else { break };
                let n = if *a == prev { *b } else { *a };
                if !seen.insert((cur.min(n), cur.max(n))) {
                    break;
                }
                prev = cur;
                cur = n;
                path.push(cur);
            }
            let (x, y) = xy(start);
            out.push(Move { x, y, laser: false });
            for i in simplify_stroke(&path, w).into_iter().skip(1) {
                let (x, y) = xy(i);
                out.push(Move { x, y, laser: true });
            }
        }
    }
    Ok(out)
}

/// Remove pixel stair steps with Ramer–Douglas–Peucker. Keep the error below
/// one source pixel so corners and small PCB features remain distinguishable.
fn simplify_stroke(path: &[usize], width: usize) -> Vec<usize> {
    const TOLERANCE_PX: f64 = 0.9;
    let pixel = |index| ((index % width) as f64, (index / width) as f64);
    let mut keep = vec![false; path.len()];
    let last = path.len() - 1;
    keep[0] = true;
    keep[last] = true;
    let mut sections = vec![(0, last)];

    while let Some((first, last)) = sections.pop() {
        let (ax, ay) = pixel(path[first]);
        let (bx, by) = pixel(path[last]);
        let (dx, dy) = (bx - ax, by - ay);
        let length_sq = dx * dx + dy * dy;
        let mut max_error_sq = TOLERANCE_PX * TOLERANCE_PX;
        let mut split = None;
        for (offset, &point) in path[first + 1..last].iter().enumerate() {
            let (x, y) = pixel(point);
            let (px, py) = (x - ax, y - ay);
            let projection = if length_sq > 0.0 {
                ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let error_sq = (px - projection * dx).powi(2) + (py - projection * dy).powi(2);
            if error_sq > max_error_sq {
                max_error_sq = error_sq;
                split = Some(first + 1 + offset);
            }
        }
        if let Some(index) = split {
            keep[index] = true;
            sections.push((first, index));
            sections.push((index, last));
        }
    }

    path.iter()
        .copied()
        .zip(keep)
        .filter_map(|(point, keep)| keep.then_some(point))
        .collect()
}
