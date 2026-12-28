//! Import the planar GRBL motion subset and emit a self-contained laser job.
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::f64::consts::{PI, TAU};
use std::fmt::Write;

type Point = [f64; 2];

#[derive(Clone, Copy)]
pub struct Segment {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub laser: bool,
}

pub struct Imported {
    pub gcode: String,
    pub segments: Vec<Segment>,
    pub seconds: f32,
    output_mode: u8,
}

pub const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SEGMENTS: usize = 500_000;
const RAPID_MM_MIN: f64 = 3000.0;

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    Rapid,
    Line,
    Clockwise,
    Counterclockwise,
}

#[derive(Default)]
struct Block {
    g: Vec<f64>,
    m: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    i: Option<f64>,
    j: Option<f64>,
    r: Option<f64>,
    feed: Option<f64>,
    power: Option<f64>,
}

fn words(line: &str) -> Result<Block> {
    let mut code = String::new();
    let mut comment = false;
    for c in line.chars() {
        match c {
            '(' if !comment => comment = true,
            ')' if comment => comment = false,
            ';' if !comment => break,
            _ if !comment => code.push(c),
            _ => {}
        }
    }
    ensure!(!comment, "Commentaire non fermé");
    let code = code.trim().to_ascii_uppercase();
    let mut block = Block::default();
    if code.is_empty() || code == "%" {
        return Ok(block);
    }
    let bytes = code.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let letter = bytes[pos];
        if letter.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        ensure!(letter.is_ascii_uppercase(), "Mot G-code invalide");
        pos += 1;
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < bytes.len() && matches!(bytes[pos], b'0'..=b'9' | b'.' | b'-' | b'+') {
            pos += 1;
        }
        let number: f64 = code[start..pos]
            .parse()
            .with_context(|| format!("Valeur invalide pour {}", letter as char))?;
        ensure!(number.is_finite(), "Valeur numérique invalide");
        let slot = match letter {
            b'G' => {
                block.g.push(number);
                continue;
            }
            b'N' if number >= 0.0 && number.fract() == 0.0 => continue,
            b'M' => &mut block.m,
            b'X' => &mut block.x,
            b'Y' => &mut block.y,
            b'I' => &mut block.i,
            b'J' => &mut block.j,
            b'R' => &mut block.r,
            b'F' => &mut block.feed,
            b'S' => &mut block.power,
            _ => bail!("Mot {} non pris en charge", letter as char),
        };
        ensure!(
            slot.replace(number).is_none(),
            "Mot {} en double",
            letter as char
        );
    }
    Ok(block)
}

struct State {
    point: Point,
    known: bool,
    motion: Motion,
    relative: bool,
    units: f64,
    laser_mode: u8,
    power: f64,
    feed: f64,
    ended: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            point: [0.0; 2],
            known: false,
            motion: Motion::Rapid,
            relative: false,
            units: 1.0,
            laser_mode: 0,
            power: 0.0,
            feed: 0.0,
            ended: false,
        }
    }
}

fn inside(p: Point, size: Point) -> Result<()> {
    ensure!(
        p.into_iter()
            .zip(size)
            .all(|(value, limit)| (-0.00001..=limit + 0.00001).contains(&value)),
        "Point hors du plan de travail (X {:.3}, Y {:.3} mm)",
        p[0],
        p[1]
    );
    Ok(())
}

fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn arc_geometry(
    start: Point,
    end: Point,
    block: &Block,
    units: f64,
    clockwise: bool,
) -> Result<(Point, f64, f64, f64)> {
    let chord = distance(start, end);
    let center = if let Some(r) = block.r {
        ensure!(
            block.i.is_none() && block.j.is_none() && chord > 0.0,
            "Un arc R exige un point final distinct sans I/J"
        );
        let radius = r.abs() * units;
        ensure!(radius >= chord / 2.0, "Rayon trop petit pour cet arc");
        let offset = (radius.powi(2) - (chord / 2.0).powi(2)).max(0.0).sqrt();
        let sign = if clockwise == (r > 0.0) { -1.0 } else { 1.0 };
        [
            (start[0] + end[0]) / 2.0 - sign * (end[1] - start[1]) / chord * offset,
            (start[1] + end[1]) / 2.0 + sign * (end[0] - start[0]) / chord * offset,
        ]
    } else {
        ensure!(
            block.i.is_some() || block.j.is_some(),
            "Un arc requiert I/J ou R"
        );
        [
            start[0] + block.i.unwrap_or(0.0) * units,
            start[1] + block.j.unwrap_or(0.0) * units,
        ]
    };
    let radius = distance(start, center);
    ensure!(
        (0.0001..=100_000.0).contains(&radius)
            && (radius - distance(end, center)).abs() <= 0.005_f64.max(radius * 0.001).min(0.05),
        "Rayons de l’arc incompatibles"
    );
    let start_angle = (start[1] - center[1]).atan2(start[0] - center[0]);
    let end_angle = (end[1] - center[1]).atan2(end[0] - center[0]);
    let sign = if clockwise { -1.0 } else { 1.0 };
    let sweep = if chord < 0.000001 {
        TAU
    } else {
        ((end_angle - start_angle) * sign).rem_euclid(TAU)
    };
    Ok((center, radius, start_angle, sweep * sign))
}

impl Imported {
    pub fn parse(source: &str, width: f32, height: f32, max_s: u16) -> Result<Self> {
        ensure!(
            source.len() as u64 <= MAX_SOURCE_BYTES,
            "Fichier G-code trop volumineux"
        );
        let size = [f64::from(width), f64::from(height)];
        let mut job = Self {
            gcode: "; CubePCB - import GRBL XY\nM5 S0\nG21 G90 G17 G94 G54\n".into(),
            segments: Vec::new(),
            seconds: 0.0,
            output_mode: 0,
        };
        let mut state = State::default();
        for (index, line) in source.trim_start_matches('\u{feff}').lines().enumerate() {
            (|| -> Result<()> {
                let block = words(line)?;
                job.line(&mut state, block, size, max_s)
            })()
            .with_context(|| format!("G-code, ligne {}", index + 1))?;
        }
        ensure!(state.known, "Le programme ne contient aucun déplacement XY");
        job.gcode.push_str("M5 S0\n");
        Ok(job)
    }

    fn line(&mut self, s: &mut State, block: Block, size: Point, max_s: u16) -> Result<()> {
        let xy = block.x.is_some() || block.y.is_some();
        let arc_words = block.i.is_some() || block.j.is_some() || block.r.is_some();
        if s.ended {
            ensure!(
                !xy && !arc_words
                    && block.g.is_empty()
                    && matches!(block.m, None | Some(5.0))
                    && block.feed.is_none()
                    && block.power.unwrap_or(0.0) == 0.0,
                "Commande après la fin du programme"
            );
            return Ok(());
        }
        let (mut motion, mut units, mut relative) = (None, None, None);
        for &g in &block.g {
            match g {
                0.0 | 1.0 | 2.0 | 3.0 => {
                    let next = match g as u8 {
                        0 => Motion::Rapid,
                        1 => Motion::Line,
                        2 => Motion::Clockwise,
                        _ => Motion::Counterclockwise,
                    };
                    ensure!(
                        motion.replace(next).is_none(),
                        "Mouvements incompatibles dans le même bloc"
                    );
                }
                17.0 | 40.0 | 49.0 | 54.0 | 91.1 | 94.0 => {}
                20.0 | 21.0 => ensure!(
                    units.replace(if g == 20.0 { 25.4 } else { 1.0 }).is_none(),
                    "Unités en double"
                ),
                90.0 | 91.0 => ensure!(
                    relative.replace(g == 91.0).is_none(),
                    "Mode de coordonnées en double"
                ),
                _ => bail!("G{g} non pris en charge par l’import XY"),
            }
        }
        if let Some(value) = motion {
            s.motion = value;
        }
        if let Some(value) = units {
            s.units = value;
        }
        if let Some(value) = relative {
            s.relative = value;
        }

        if let Some(m) = block.m {
            match m {
                3.0 | 4.0 => s.laser_mode = m as u8,
                5.0 => s.laser_mode = 0,
                2.0 | 30.0 => {
                    ensure!(
                        !xy && !arc_words,
                        "La fin de programme doit être sur une ligne séparée"
                    );
                    s.ended = true;
                    return Ok(());
                }
                _ => bail!("M{m} non pris en charge par l’import XY"),
            }
        }
        if let Some(value) = block.power {
            ensure!(
                (0.0..=f64::from(max_s)).contains(&value),
                "Puissance S hors de l’échelle configurée"
            );
            s.power = value;
        }
        if let Some(value) = block.feed {
            s.feed = value * s.units;
            ensure!((0.001..=100_000.0).contains(&s.feed), "Vitesse F invalide");
        }

        if !xy && !arc_words {
            return Ok(());
        }
        let start = s.point;
        let target = |value: Option<f64>, current| match value {
            Some(value) if s.relative => current + value * s.units,
            Some(value) => value * s.units,
            None => current,
        };
        let end = [target(block.x, start[0]), target(block.y, start[1])];
        inside(end, size)?;
        let rapid = s.motion == Motion::Rapid;
        let is_arc = matches!(s.motion, Motion::Clockwise | Motion::Counterclockwise);
        ensure!(is_arc || !arc_words, "I, J et R sont réservés aux arcs");
        if s.known && !is_arc && distance(start, end) < 0.00005 {
            return Ok(());
        }
        let laser = !rapid && s.laser_mode != 0 && s.power > 0.0;
        ensure!(
            s.known || !laser,
            "Le premier déplacement doit établir la position XY laser coupé"
        );
        ensure!(
            rapid || s.feed > 0.0,
            "Vitesse F manquante pour un mouvement de travail"
        );

        let length = if is_arc {
            ensure!(s.known, "Un arc nécessite un point de départ XY");
            let (center, radius, angle, sweep) =
                arc_geometry(start, end, &block, s.units, s.motion == Motion::Clockwise)?;
            for quadrant in 0..4 {
                let check = f64::from(quadrant) * PI / 2.0;
                if ((check - angle) * sweep.signum()).rem_euclid(TAU) <= sweep.abs() {
                    inside(
                        [
                            center[0] + radius * check.cos(),
                            center[1] + radius * check.sin(),
                        ],
                        size,
                    )?;
                }
            }
            self.set_laser(s, laser);
            let mode = if s.motion == Motion::Clockwise { 2 } else { 3 };
            writeln!(
                self.gcode,
                "G{mode} X{:.4} Y{:.4} I{:.4} J{:.4} F{:.3} S{:.3}",
                end[0],
                end[1],
                center[0] - start[0],
                center[1] - start[1],
                s.feed,
                if laser { s.power } else { 0.0 }
            )?;
            let steps = ((sweep.abs() * radius / 0.8).ceil() as usize).clamp(8, 2048);
            let mut last = start;
            for step in 1..=steps {
                let theta = angle + sweep * step as f64 / steps as f64;
                let next = if step == steps {
                    end
                } else {
                    [
                        center[0] + radius * theta.cos(),
                        center[1] + radius * theta.sin(),
                    ]
                };
                self.push(last, next, laser)?;
                last = next;
            }
            sweep.abs() * radius
        } else {
            self.set_laser(s, laser);
            if rapid {
                writeln!(self.gcode, "G0 X{:.4} Y{:.4}", end[0], end[1])?;
            } else {
                writeln!(
                    self.gcode,
                    "G1 X{:.4} Y{:.4} F{:.3} S{:.3}",
                    end[0],
                    end[1],
                    s.feed,
                    if laser { s.power } else { 0.0 }
                )?;
            }
            self.push(start, end, laser)?;
            distance(start, end)
        };
        self.seconds += (length / if rapid { RAPID_MM_MIN } else { s.feed } * 60.0) as f32;
        s.point = end;
        s.known = true;
        Ok(())
    }

    fn set_laser(&mut self, state: &State, laser: bool) {
        let line = match (laser, state.laser_mode) {
            (true, 3) => "M3 S0\n",
            (true, _) => "M4 S0\n",
            _ => "M5 S0\n",
        };
        // A mode change is only emitted when needed. Power is set on each move.
        let next = if laser { state.laser_mode } else { 0 };
        if self.output_mode != next {
            self.gcode.push_str(line);
            self.output_mode = next;
        }
    }

    fn push(&mut self, from: Point, to: Point, laser: bool) -> Result<()> {
        if self.segments.len() == MAX_SEGMENTS {
            return Err(anyhow!("Le trajet importé dépasse {MAX_SEGMENTS} segments"));
        }
        self.segments.push(Segment {
            from: from.map(|value| value as f32),
            to: to.map(|value| value as f32),
            laser,
        });
        Ok(())
    }
}
