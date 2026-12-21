//! Deterministic test pictures for the encoder tests. They are generated, never downloaded.

use wisesip_h264::Frame;

/// `frames` pictures of the `moving` scene: a panning textured background, two moving blocks, moving
/// chroma and low-amplitude seeded noise. A port of `scripts/h264/synthetic-source.py` with its default
/// noise mask 7, the source of the JM feasibility measurement; a test holds the two equal.
pub fn moving(width: u32, height: u32, frames: usize) -> Vec<Frame> {
    const NOISE_MASK: u32 = 7;
    let (w, h) = (i64::from(width), i64::from(height));
    let mut seed: u32 = 12345;
    (0..frames as i64)
        .map(|t| {
            // The first block wraps inside the picture; the second moves the other way.
            let bx = (8 * t + 20) % (w - 40).max(1);
            let by = (4 * t + 10) % (h - 40).max(1);
            let cx = (w - 24 - 6 * t).rem_euclid((w - 24).max(1));
            let mut luma = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345) & 0x7FFF_FFFF;
                    let mut v =
                        96 + ((x + 2 * t) * 3 + y * 2) % 64 + i64::from((seed >> 16) & NOISE_MASK);
                    if (bx..bx + 32).contains(&x) && (by..by + 32).contains(&y) {
                        v = 200 + ((x ^ y) & 15);
                    }
                    if (cx..cx + 24).contains(&x) && (h / 2..h / 2 + 24).contains(&y) {
                        v = 40 + ((x + y) & 15);
                    }
                    luma.push(v.min(255) as u8);
                }
            }
            let chroma = |plane: i64| -> Vec<u8> {
                let mut samples = Vec::with_capacity((w / 2 * (h / 2)) as usize);
                for y in 0..h / 2 {
                    for x in 0..w / 2 {
                        samples.push((110 + plane * 30 + ((x + t) / 4 + y / 4) % 16) as u8);
                    }
                }
                samples
            };
            Frame {
                width,
                height,
                poc: 0,
                y: luma,
                u: chroma(0),
                v: chroma(1),
            }
        })
        .collect()
}

/// `frames` pictures of the `static` scene: the first picture of [`moving`], repeated.
pub fn static_scene(width: u32, height: u32, frames: usize) -> Vec<Frame> {
    let picture = moving(width, height, 1).remove(0);
    vec![picture; frames]
}

/// `frames` pictures of the `half_pan` scene: a smooth texture of sine waves that moves half a luma
/// sample to the left with every picture. Each picture is rendered from the formula at its own shift,
/// so nothing is interpolated, and there is no noise.
pub fn half_pan(width: u32, height: u32, frames: usize) -> Vec<Frame> {
    pan(width, height, frames, 0.5)
}

/// The texture of [`half_pan`] moving a quarter of a luma sample to the left with every picture.
pub fn quarter_pan(width: u32, height: u32, frames: usize) -> Vec<Frame> {
    pan(width, height, frames, 0.25)
}

/// `frames` pictures of a smooth texture that moves `samples_per_picture` luma samples to the left with
/// every picture.
fn pan(width: u32, height: u32, frames: usize, samples_per_picture: f64) -> Vec<Frame> {
    use std::f64::consts::TAU;
    // The texture at the luma position `(u, y)` of the first picture.
    let luma = |u: f64, y: f64| {
        128.0
            + 45.0 * (TAU * u / 13.0).sin()
            + 35.0 * (TAU * (u / 29.0 + y / 17.0)).sin()
            + 25.0 * (TAU * y / 11.0).sin()
    };
    let chroma =
        |u: f64, y: f64, phase: f64| 128.0 + 40.0 * (TAU * (u / 37.0 + y / 41.0 + phase)).sin();
    (0..frames)
        .map(|t| {
            let shift = t as f64 * samples_per_picture;
            let plane = |w: u32, h: u32, sample: &dyn Fn(f64, f64) -> f64| -> Vec<u8> {
                (0..h)
                    .flat_map(|y| {
                        (0..w).map(move |x| sample(f64::from(x), f64::from(y)).round() as u8)
                    })
                    .collect()
            };
            Frame {
                width,
                height,
                poc: 0,
                y: plane(width, height, &|x, y| luma(x + shift, y)),
                // A chroma sample covers two luma samples each way.
                u: plane(width / 2, height / 2, &|x, y| {
                    chroma(2.0 * x + shift, 2.0 * y, 0.0)
                }),
                v: plane(width / 2, height / 2, &|x, y| {
                    chroma(2.0 * x + shift, 2.0 * y, 0.25)
                }),
            }
        })
        .collect()
}

/// `frames` pictures of the `opposing` scene: the texture of [`half_pan`] in two regions that move in
/// opposite directions, the upper one two luma samples to the left with every picture and the lower one
/// two to the right. The boundary is the row `boundary_row(height)`, in the middle of a macroblock row,
/// so every macroblock of that row holds both motions. Whole-sample moves of a formula: no noise, and
/// nothing is interpolated.
pub fn opposing(width: u32, height: u32, frames: usize) -> Vec<Frame> {
    use std::f64::consts::TAU;
    let luma = |u: f64, y: f64| {
        128.0
            + 45.0 * (TAU * u / 13.0).sin()
            + 35.0 * (TAU * (u / 29.0 + y / 17.0)).sin()
            + 25.0 * (TAU * y / 11.0).sin()
    };
    let chroma =
        |u: f64, y: f64, phase: f64| 128.0 + 40.0 * (TAU * (u / 37.0 + y / 41.0 + phase)).sin();
    let boundary = boundary_row(height);
    (0..frames)
        .map(|t| {
            // The shift of the texture at the luma row `y`.
            let shift = |y: u32| {
                if y < boundary {
                    2.0 * t as f64
                } else {
                    -2.0 * t as f64
                }
            };
            let plane = |w: u32, h: u32, sample: &dyn Fn(u32, u32) -> f64| -> Vec<u8> {
                (0..h)
                    .flat_map(|y| (0..w).map(move |x| sample(x, y).round() as u8))
                    .collect()
            };
            Frame {
                width,
                height,
                poc: 0,
                y: plane(width, height, &|x, y| {
                    luma(f64::from(x) + shift(y), f64::from(y))
                }),
                // A chroma sample covers two luma samples each way.
                u: plane(width / 2, height / 2, &|x, y| {
                    chroma(f64::from(2 * x) + shift(2 * y), f64::from(2 * y), 0.0)
                }),
                v: plane(width / 2, height / 2, &|x, y| {
                    chroma(f64::from(2 * x) + shift(2 * y), f64::from(2 * y), 0.25)
                }),
            }
        })
        .collect()
}

/// The first luma row of the lower region of [`opposing`]: eight rows into the macroblock row that
/// holds the middle of the picture.
pub fn boundary_row(height: u32) -> u32 {
    height / 32 * 16 + 8
}
