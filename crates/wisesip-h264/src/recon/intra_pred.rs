//! Intra prediction (clause 8.3): Intra_4x4 (8.3.1), Intra_16x16 (8.3.3) and chroma (8.3.4) sample
//! predictors over already gathered neighbouring samples.

use super::ReconError;

/// The neighbouring samples of a block and which of them exist. `top` holds the row above (for Intra_4x4,
/// 8 entries with the top-right ones substituted when they are missing), `left` the column to the left.
#[derive(Debug, Clone)]
pub struct Edge {
    pub top: [i32; 16],
    pub left: [i32; 16],
    pub corner: i32,
    pub has_top: bool,
    pub has_left: bool,
    pub has_corner: bool,
}

impl Edge {
    /// `p[x, -1]` for `x` in -1..16 and `p[-1, y]` for `y` in 0..16.
    fn p(&self, x: i32, y: i32) -> i32 {
        if y < 0 {
            if x < 0 {
                self.corner
            } else {
                self.top[x as usize]
            }
        } else {
            self.left[y as usize]
        }
    }
}

fn need(have: bool, what: &'static str) -> Result<(), ReconError> {
    if have {
        Ok(())
    } else {
        Err(ReconError::InvalidStream(what))
    }
}

fn clip1(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// Intra_4x4 prediction with `Intra4x4PredMode` `mode` (Table 8-2). The result is raster, `y * 4 + x`.
pub fn predict_4x4(mode: u8, e: &Edge) -> Result<[u8; 16], ReconError> {
    const WHAT: &str = "Intra_4x4 mode needs a neighbour that is not available";
    let mut out = [0u8; 16];
    match mode {
        0 => {
            need(e.has_top, WHAT)?;
            for y in 0..4 {
                for x in 0..4 {
                    out[y * 4 + x] = e.top[x] as u8;
                }
            }
        }
        1 => {
            need(e.has_left, WHAT)?;
            for y in 0..4 {
                for x in 0..4 {
                    out[y * 4 + x] = e.left[y] as u8;
                }
            }
        }
        2 => {
            let top: i32 = e.top[..4].iter().sum();
            let left: i32 = e.left[..4].iter().sum();
            let dc = match (e.has_top, e.has_left) {
                (true, true) => (top + left + 4) >> 3,
                (false, true) => (left + 2) >> 2,
                (true, false) => (top + 2) >> 2,
                (false, false) => 128,
            };
            out.fill(dc as u8);
        }
        3 => {
            need(e.has_top, WHAT)?;
            for y in 0..4i32 {
                for x in 0..4i32 {
                    let v = if x == 3 && y == 3 {
                        (e.p(6, -1) + 3 * e.p(7, -1) + 2) >> 2
                    } else {
                        (e.p(x + y, -1) + 2 * e.p(x + y + 1, -1) + e.p(x + y + 2, -1) + 2) >> 2
                    };
                    out[(y * 4 + x) as usize] = v as u8;
                }
            }
        }
        4 => {
            need(e.has_top && e.has_left && e.has_corner, WHAT)?;
            for y in 0..4i32 {
                for x in 0..4i32 {
                    let v = if x > y {
                        (e.p(x - y - 2, -1) + 2 * e.p(x - y - 1, -1) + e.p(x - y, -1) + 2) >> 2
                    } else if x < y {
                        (e.p(-1, y - x - 2) + 2 * e.p(-1, y - x - 1) + e.p(-1, y - x) + 2) >> 2
                    } else {
                        (e.p(0, -1) + 2 * e.p(-1, -1) + e.p(-1, 0) + 2) >> 2
                    };
                    out[(y * 4 + x) as usize] = v as u8;
                }
            }
        }
        5 => {
            need(e.has_top && e.has_left && e.has_corner, WHAT)?;
            for y in 0..4i32 {
                for x in 0..4i32 {
                    let z = 2 * x - y;
                    let v = if z >= 0 && z % 2 == 0 {
                        (e.p(x - (y >> 1) - 1, -1) + e.p(x - (y >> 1), -1) + 1) >> 1
                    } else if z >= 0 {
                        (e.p(x - (y >> 1) - 2, -1)
                            + 2 * e.p(x - (y >> 1) - 1, -1)
                            + e.p(x - (y >> 1), -1)
                            + 2)
                            >> 2
                    } else if z == -1 {
                        (e.p(-1, 0) + 2 * e.p(-1, -1) + e.p(0, -1) + 2) >> 2
                    } else {
                        (e.p(-1, y - 1) + 2 * e.p(-1, y - 2) + e.p(-1, y - 3) + 2) >> 2
                    };
                    out[(y * 4 + x) as usize] = v as u8;
                }
            }
        }
        6 => {
            need(e.has_top && e.has_left && e.has_corner, WHAT)?;
            for y in 0..4i32 {
                for x in 0..4i32 {
                    let z = 2 * y - x;
                    let v = if z >= 0 && z % 2 == 0 {
                        (e.p(-1, y - (x >> 1) - 1) + e.p(-1, y - (x >> 1)) + 1) >> 1
                    } else if z >= 0 {
                        (e.p(-1, y - (x >> 1) - 2)
                            + 2 * e.p(-1, y - (x >> 1) - 1)
                            + e.p(-1, y - (x >> 1))
                            + 2)
                            >> 2
                    } else if z == -1 {
                        (e.p(-1, 0) + 2 * e.p(-1, -1) + e.p(0, -1) + 2) >> 2
                    } else {
                        (e.p(x - 1, -1) + 2 * e.p(x - 2, -1) + e.p(x - 3, -1) + 2) >> 2
                    };
                    out[(y * 4 + x) as usize] = v as u8;
                }
            }
        }
        7 => {
            need(e.has_top, WHAT)?;
            for y in 0..4i32 {
                for x in 0..4i32 {
                    let i = x + (y >> 1);
                    let v = if y % 2 == 0 {
                        (e.p(i, -1) + e.p(i + 1, -1) + 1) >> 1
                    } else {
                        (e.p(i, -1) + 2 * e.p(i + 1, -1) + e.p(i + 2, -1) + 2) >> 2
                    };
                    out[(y * 4 + x) as usize] = v as u8;
                }
            }
        }
        8 => {
            need(e.has_left, WHAT)?;
            for y in 0..4i32 {
                for x in 0..4i32 {
                    let z = x + 2 * y;
                    let i = y + (x >> 1);
                    let v = if z > 5 {
                        e.p(-1, 3)
                    } else if z == 5 {
                        (e.p(-1, 2) + 3 * e.p(-1, 3) + 2) >> 2
                    } else if z % 2 == 0 {
                        (e.p(-1, i) + e.p(-1, i + 1) + 1) >> 1
                    } else {
                        (e.p(-1, i) + 2 * e.p(-1, i + 1) + e.p(-1, i + 2) + 2) >> 2
                    };
                    out[(y * 4 + x) as usize] = v as u8;
                }
            }
        }
        _ => return Err(ReconError::InvalidStream("Intra4x4PredMode above 8")),
    }
    Ok(out)
}

/// Intra_16x16 prediction (Table 8-4): 0 vertical, 1 horizontal, 2 DC, 3 plane. Raster, `y * 16 + x`.
pub fn predict_16x16(mode: u8, e: &Edge) -> Result<[u8; 256], ReconError> {
    const WHAT: &str = "Intra_16x16 mode needs a neighbour that is not available";
    let mut out = [0u8; 256];
    match mode {
        0 => {
            need(e.has_top, WHAT)?;
            for y in 0..16 {
                for x in 0..16 {
                    out[y * 16 + x] = e.top[x] as u8;
                }
            }
        }
        1 => {
            need(e.has_left, WHAT)?;
            for y in 0..16 {
                for x in 0..16 {
                    out[y * 16 + x] = e.left[y] as u8;
                }
            }
        }
        2 => {
            let top: i32 = e.top.iter().sum();
            let left: i32 = e.left.iter().sum();
            let dc = match (e.has_top, e.has_left) {
                (true, true) => (top + left + 16) >> 5,
                (false, true) => (left + 8) >> 4,
                (true, false) => (top + 8) >> 4,
                (false, false) => 128,
            };
            out.fill(dc as u8);
        }
        3 => {
            need(e.has_top && e.has_left && e.has_corner, WHAT)?;
            let mut h = 0;
            let mut v = 0;
            for i in 0..8 {
                h += (i + 1) * (e.p(8 + i, -1) - e.p(6 - i, -1));
                v += (i + 1) * (e.left_or_corner(8 + i) - e.left_or_corner(6 - i));
            }
            let a = 16 * (e.left[15] + e.top[15]);
            let b = (5 * h + 32) >> 6;
            let c = (5 * v + 32) >> 6;
            for y in 0..16i32 {
                for x in 0..16i32 {
                    out[(y * 16 + x) as usize] = clip1((a + b * (x - 7) + c * (y - 7) + 16) >> 5);
                }
            }
        }
        _ => return Err(ReconError::InvalidStream("Intra16x16PredMode above 3")),
    }
    Ok(out)
}

/// Chroma prediction for 4:2:0 (Table 8-5): 0 DC, 1 horizontal, 2 vertical, 3 plane. The block is 8x8,
/// raster `y * 8 + x`; `e` holds 8 samples above and to the left.
pub fn predict_chroma(mode: u8, e: &Edge) -> Result<[u8; 64], ReconError> {
    const WHAT: &str = "chroma mode needs a neighbour that is not available";
    let mut out = [0u8; 64];
    match mode {
        0 => {
            for blk_y in 0..2 {
                for blk_x in 0..2 {
                    let top: i32 = e.top[blk_x * 4..blk_x * 4 + 4].iter().sum();
                    let left: i32 = e.left[blk_y * 4..blk_y * 4 + 4].iter().sum();
                    let both = (top + left + 4) >> 3;
                    let from_top = (top + 2) >> 2;
                    let from_left = (left + 2) >> 2;
                    let dc = if (blk_x == 0) == (blk_y == 0) {
                        // Blocks (0, 0) and (1, 1).
                        match (e.has_top, e.has_left) {
                            (true, true) => both,
                            (false, true) => from_left,
                            (true, false) => from_top,
                            (false, false) => 128,
                        }
                    } else if blk_y == 0 {
                        // Block (1, 0): the top row is preferred.
                        if e.has_top {
                            from_top
                        } else if e.has_left {
                            from_left
                        } else {
                            128
                        }
                    } else if e.has_left {
                        // Block (0, 1): the left column is preferred.
                        from_left
                    } else if e.has_top {
                        from_top
                    } else {
                        128
                    };
                    for y in 0..4 {
                        for x in 0..4 {
                            out[(blk_y * 4 + y) * 8 + blk_x * 4 + x] = dc as u8;
                        }
                    }
                }
            }
        }
        1 => {
            need(e.has_left, WHAT)?;
            for y in 0..8 {
                for x in 0..8 {
                    out[y * 8 + x] = e.left[y] as u8;
                }
            }
        }
        2 => {
            need(e.has_top, WHAT)?;
            for y in 0..8 {
                for x in 0..8 {
                    out[y * 8 + x] = e.top[x] as u8;
                }
            }
        }
        3 => {
            need(e.has_top && e.has_left && e.has_corner, WHAT)?;
            let mut h = 0;
            let mut v = 0;
            for i in 0..4 {
                h += (i + 1) * (e.p(4 + i, -1) - e.p(2 - i, -1));
                v += (i + 1) * (e.left_or_corner(4 + i) - e.left_or_corner(2 - i));
            }
            let a = 16 * (e.left[7] + e.top[7]);
            let b = (34 * h + 32) >> 6;
            let c = (34 * v + 32) >> 6;
            for y in 0..8i32 {
                for x in 0..8i32 {
                    out[(y * 8 + x) as usize] = clip1((a + b * (x - 3) + c * (y - 3) + 16) >> 5);
                }
            }
        }
        _ => return Err(ReconError::InvalidStream("intra_chroma_pred_mode above 3")),
    }
    Ok(out)
}

impl Edge {
    /// `p[-1, y]` for `y` in -1..16.
    fn left_or_corner(&self, y: i32) -> i32 {
        if y < 0 {
            self.corner
        } else {
            self.left[y as usize]
        }
    }
}
