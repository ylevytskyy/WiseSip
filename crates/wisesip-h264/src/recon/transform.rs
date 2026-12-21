//! Dequantisation and the inverse transforms of clause 8.5, for the flat scaling lists of Constrained
//! Baseline (`weightScale` 16 everywhere).

/// Scan position to raster index within a 4x4 block: the frame zig-zag scan of Table 8-12 (clause 8.5.6).
pub const ZIGZAG_4X4: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];

/// `normAdjust4x4(m, i, j)` of clause 8.5.9: `v` by `m = qP % 6` and the class of the position
/// (both even, both odd, otherwise).
const NORM_ADJUST: [[i64; 3]; 6] = [
    [10, 16, 13],
    [11, 18, 14],
    [13, 20, 16],
    [14, 23, 18],
    [16, 25, 20],
    [18, 29, 23],
];

/// Dequantised values are held to this range. A conforming stream stays far inside it; it only keeps the
/// 32-bit transform arithmetic from overflowing on hostile input.
const LIMIT: i64 = 1 << 24;

fn clamp_range(v: i64) -> i32 {
    v.clamp(-LIMIT, LIMIT) as i32
}

/// `LevelScale4x4(qP % 6, i, j)` with `weightScale` 16, for the raster position `pos` of a 4x4 block.
fn level_scale(qp: i32, pos: usize) -> i64 {
    let (row, col) = (pos / 4, pos % 4);
    let class = match (row % 2, col % 2) {
        (0, 0) => 0,
        (1, 1) => 1,
        _ => 2,
    };
    16 * NORM_ADJUST[(qp % 6) as usize][class]
}

/// Scaling of one 4x4 block's coefficients (clause 8.5.12.1) with `qp` in 0..=51. `levels` are in scan
/// order; the result is raster order. When `dc_given` is `Some`, the DC coefficient is that value, already
/// scaled (Intra_16x16 and chroma blocks), and `levels[0]` is ignored.
pub fn scale_block(levels: &[i32; 16], qp: i32, dc_given: Option<i32>) -> [i32; 16] {
    let mut d = [0i32; 16];
    for (k, &c) in levels.iter().enumerate() {
        let pos = ZIGZAG_4X4[k];
        if let (0, Some(dc)) = (k, dc_given) {
            d[0] = dc;
            continue;
        }
        if c == 0 {
            continue;
        }
        let scaled = i64::from(c) * level_scale(qp, pos);
        d[pos] = clamp_range(if qp >= 24 {
            scaled << (qp / 6 - 4)
        } else {
            (scaled + (1 << (3 - qp / 6))) >> (4 - qp / 6)
        });
    }
    d
}

/// The 4x4 inverse transform of clause 8.5.12.2 on a raster block, giving the residual `r`.
pub fn inverse_4x4(d: &[i32; 16]) -> [i32; 16] {
    let mut f = [0i32; 16];
    for row in 0..4 {
        let [d0, d1, d2, d3] = [d[row * 4], d[row * 4 + 1], d[row * 4 + 2], d[row * 4 + 3]];
        let e0 = d0 + d2;
        let e1 = d0 - d2;
        let e2 = (d1 >> 1) - d3;
        let e3 = d1 + (d3 >> 1);
        f[row * 4] = e0 + e3;
        f[row * 4 + 1] = e1 + e2;
        f[row * 4 + 2] = e1 - e2;
        f[row * 4 + 3] = e0 - e3;
    }
    let mut r = [0i32; 16];
    for col in 0..4 {
        let [f0, f1, f2, f3] = [f[col], f[4 + col], f[8 + col], f[12 + col]];
        let g0 = f0 + f2;
        let g1 = f0 - f2;
        let g2 = (f1 >> 1) - f3;
        let g3 = f1 + (f3 >> 1);
        r[col] = (g0 + g3 + 32) >> 6;
        r[4 + col] = (g1 + g2 + 32) >> 6;
        r[8 + col] = (g1 - g2 + 32) >> 6;
        r[12 + col] = (g0 - g3 + 32) >> 6;
    }
    r
}

/// The Intra_16x16 luma DC transform and scaling (clause 8.5.10). `levels` are the 16 DC levels in scan
/// order; the result `dcY` is in raster order, where element `(i, j)` belongs to the 4x4 block in row `i`
/// and column `j` of the macroblock.
pub fn luma_dc(levels: &[i32; 16], qp: i32) -> [i32; 16] {
    let mut c = [0i64; 16];
    for (k, &level) in levels.iter().enumerate() {
        c[ZIGZAG_4X4[k]] = i64::from(level);
    }
    const A: [[i64; 4]; 4] = [[1, 1, 1, 1], [1, 1, -1, -1], [1, -1, -1, 1], [1, -1, 1, -1]];
    let mut t = [0i64; 16];
    for i in 0..4 {
        for j in 0..4 {
            t[i * 4 + j] = (0..4).map(|k| A[i][k] * c[k * 4 + j]).sum();
        }
    }
    let ls = level_scale(qp, 0);
    let mut out = [0i32; 16];
    for i in 0..4 {
        for j in 0..4 {
            let f: i64 = (0..4).map(|k| t[i * 4 + k] * A[k][j]).sum();
            out[i * 4 + j] = clamp_range(if qp >= 36 {
                (f * ls) << (qp / 6 - 6)
            } else {
                (f * ls + (1 << (5 - qp / 6))) >> (6 - qp / 6)
            });
        }
    }
    out
}

/// The chroma DC transform and scaling for 4:2:0 (clause 8.5.11) with the chroma `qp` (QP'c). `levels` is
/// `c = [[c0, c1], [c2, c3]]` in raster order; the result is in the same order, one value per 4x4 block.
pub fn chroma_dc(levels: &[i32; 4], qp: i32) -> [i32; 4] {
    let c = levels.map(i64::from);
    let f = [
        c[0] + c[1] + c[2] + c[3],
        c[0] - c[1] + c[2] - c[3],
        c[0] + c[1] - c[2] - c[3],
        c[0] - c[1] - c[2] + c[3],
    ];
    let ls = level_scale(qp, 0);
    f.map(|v| clamp_range(((v * ls) << (qp / 6)) >> 5))
}

/// `QP'c` of clause 8.5.8 (Table 8-15) from the luma QP and `chroma_qp_index_offset`.
pub fn chroma_qp(qp_y: i32, chroma_qp_index_offset: i32) -> i32 {
    const TABLE: [i32; 22] = [
        29, 30, 31, 32, 32, 33, 34, 34, 35, 35, 36, 36, 37, 37, 37, 38, 38, 38, 39, 39, 39, 39,
    ];
    let qpi = (qp_y + chroma_qp_index_offset).clamp(0, 51);
    if qpi < 30 {
        qpi
    } else {
        TABLE[(qpi - 30) as usize]
    }
}
