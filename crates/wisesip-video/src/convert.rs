//! Pictures of any size and format, into and out of the Core's format (I420, BT.601, video range).

use wisesip_h264::Frame;

/// The pixel layouts a platform's camera or display uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Planes Y, U, V.
    I420,
    /// Planes Y, interleaved UV.
    Nv12,
    /// Planes Y, interleaved VU.
    Nv21,
    /// One plane, bytes B, G, R, A.
    Bgra,
    /// One plane, bytes R, G, B, A.
    Rgba,
}

/// Degrees clockwise that make a picture upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    R0,
    R90,
    R180,
    R270,
}

/// One captured picture as the platform gives it; unused planes are empty.
#[derive(Debug, Clone, Copy)]
pub struct Picture<'a> {
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    pub planes: [&'a [u8]; 3],
    pub strides: [usize; 3],
    pub rotation: Rotation,
}

/// Why a conversion was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertError {
    /// A width or height that is odd, below 16 or above 4096.
    BadSize,
    /// A plane shorter than `stride * rows`, or a stride below the row's bytes.
    BadPlane,
    /// A destination too small for the picture and stride.
    BadDestination,
}

const MIN_SIDE: u32 = 16;
const MAX_SIDE: u32 = 4096;

fn check_side(n: u32) -> Result<usize, ConvertError> {
    if (MIN_SIDE..=MAX_SIDE).contains(&n) && n.is_multiple_of(2) {
        Ok(n as usize)
    } else {
        Err(ConvertError::BadSize)
    }
}

/// A plane of tightly packed rows.
struct Plane {
    data: Vec<u8>,
    w: usize,
    h: usize,
}

fn clip(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

fn rgb_to_y(r: i32, g: i32, b: i32) -> u8 {
    clip(((66 * r + 129 * g + 25 * b + 128) >> 8) + 16)
}

fn rgb_to_u(r: i32, g: i32, b: i32) -> u8 {
    clip(((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128)
}

fn rgb_to_v(r: i32, g: i32, b: i32) -> u8 {
    clip(((112 * r - 94 * g - 18 * b + 128) >> 8) + 128)
}

fn yuv_to_rgb(y: u8, u: u8, v: u8) -> (u8, u8, u8) {
    let c = i32::from(y) - 16;
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    (
        clip((298 * c + 409 * e + 128) >> 8),
        clip((298 * c - 100 * d - 208 * e + 128) >> 8),
        clip((298 * c + 516 * d + 128) >> 8),
    )
}

/// The bytes a plane needs: `stride * (rows - 1) + row_bytes`, none for no rows; `None` on overflow.
fn plane_len(stride: usize, row_bytes: usize, rows: usize) -> Option<usize> {
    match rows.checked_sub(1) {
        None => Some(0),
        Some(n) => stride.checked_mul(n)?.checked_add(row_bytes),
    }
}

/// Checks one source plane: enough stride for a row, enough bytes up to the end of the last row's
/// picture bytes (the last row needs no padding after it).
fn check_plane(
    plane: &[u8],
    stride: usize,
    row_bytes: usize,
    rows: usize,
) -> Result<(), ConvertError> {
    if stride < row_bytes
        || plane.len() < plane_len(stride, row_bytes, rows).ok_or(ConvertError::BadPlane)?
    {
        return Err(ConvertError::BadPlane);
    }
    Ok(())
}

/// The picture's samples as tight Y, U, V planes in the picture's own orientation.
fn to_planes(p: &Picture<'_>, w: usize, h: usize) -> Result<[Plane; 3], ConvertError> {
    let (cw, ch) = (w / 2, h / 2);
    let mut y = vec![0u8; w * h];
    let mut u = vec![0u8; cw * ch];
    let mut v = vec![0u8; cw * ch];
    match p.format {
        PixelFormat::I420 => {
            check_plane(p.planes[0], p.strides[0], w, h)?;
            check_plane(p.planes[1], p.strides[1], cw, ch)?;
            check_plane(p.planes[2], p.strides[2], cw, ch)?;
            for r in 0..h {
                y[r * w..(r + 1) * w].copy_from_slice(&p.planes[0][r * p.strides[0]..][..w]);
            }
            for r in 0..ch {
                u[r * cw..(r + 1) * cw].copy_from_slice(&p.planes[1][r * p.strides[1]..][..cw]);
                v[r * cw..(r + 1) * cw].copy_from_slice(&p.planes[2][r * p.strides[2]..][..cw]);
            }
        }
        PixelFormat::Nv12 | PixelFormat::Nv21 => {
            check_plane(p.planes[0], p.strides[0], w, h)?;
            check_plane(p.planes[1], p.strides[1], w, ch)?;
            let swap = p.format == PixelFormat::Nv21;
            for r in 0..h {
                y[r * w..(r + 1) * w].copy_from_slice(&p.planes[0][r * p.strides[0]..][..w]);
            }
            for r in 0..ch {
                let row = &p.planes[1][r * p.strides[1]..][..w];
                for c in 0..cw {
                    let (a, b) = (row[2 * c], row[2 * c + 1]);
                    (u[r * cw + c], v[r * cw + c]) = if swap { (b, a) } else { (a, b) };
                }
            }
        }
        PixelFormat::Bgra | PixelFormat::Rgba => {
            check_plane(p.planes[0], p.strides[0], 4 * w, h)?;
            let bgra = p.format == PixelFormat::Bgra;
            let px = |x: usize, r: usize| -> (i32, i32, i32) {
                let o = r * p.strides[0] + 4 * x;
                let s = &p.planes[0][o..o + 4];
                if bgra {
                    (i32::from(s[2]), i32::from(s[1]), i32::from(s[0]))
                } else {
                    (i32::from(s[0]), i32::from(s[1]), i32::from(s[2]))
                }
            };
            for r in 0..h {
                for x in 0..w {
                    let (rr, g, b) = px(x, r);
                    y[r * w + x] = rgb_to_y(rr, g, b);
                }
            }
            for r in 0..ch {
                for c in 0..cw {
                    let (mut rs, mut gs, mut bs) = (0, 0, 0);
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (rr, g, b) = px(2 * c + dx, 2 * r + dy);
                        rs += rr;
                        gs += g;
                        bs += b;
                    }
                    let (rr, g, b) = ((rs + 2) / 4, (gs + 2) / 4, (bs + 2) / 4);
                    u[r * cw + c] = rgb_to_u(rr, g, b);
                    v[r * cw + c] = rgb_to_v(rr, g, b);
                }
            }
        }
    }
    Ok([
        Plane { data: y, w, h },
        Plane {
            data: u,
            w: cw,
            h: ch,
        },
        Plane {
            data: v,
            w: cw,
            h: ch,
        },
    ])
}

/// Turns a plane clockwise by `rotation`.
fn rotate(plane: Plane, rotation: Rotation) -> Plane {
    let Plane { data, w, h } = plane;
    let (nw, nh) = match rotation {
        Rotation::R0 | Rotation::R180 => (w, h),
        Rotation::R90 | Rotation::R270 => (h, w),
    };
    if rotation == Rotation::R0 {
        return Plane { data, w, h };
    }
    let mut out = vec![0u8; data.len()];
    for r in 0..h {
        for c in 0..w {
            let (nx, ny) = match rotation {
                Rotation::R90 => (h - 1 - r, c),
                Rotation::R180 => (w - 1 - c, h - 1 - r),
                Rotation::R270 => (r, w - 1 - c),
                Rotation::R0 => unreachable!(),
            };
            out[ny * nw + nx] = data[r * w + c];
        }
    }
    Plane {
        data: out,
        w: nw,
        h: nh,
    }
}

/// Bilinear scale of the centred crop `(fx, fy, fw, fh)` (fractions of the plane) to `dw` x `dh`.
fn scale(src: &Plane, crop: (f64, f64, f64, f64), dw: usize, dh: usize) -> Vec<u8> {
    if src.w == dw && src.h == dh && crop == (0.0, 0.0, 1.0, 1.0) {
        return src.data.clone();
    }
    let axis = |n: usize, d: usize, f0: f64, fl: f64| -> Vec<(usize, usize, f64)> {
        (0..d)
            .map(|i| {
                let s = (f0 * n as f64 + (i as f64 + 0.5) * fl * n as f64 / d as f64 - 0.5)
                    .clamp(0.0, (n - 1) as f64);
                let i0 = s.floor() as usize;
                (i0, (i0 + 1).min(n - 1), s - i0 as f64)
            })
            .collect()
    };
    let xs = axis(src.w, dw, crop.0, crop.2);
    let ys = axis(src.h, dh, crop.1, crop.3);
    let mut out = Vec::with_capacity(dw * dh);
    for &(y0, y1, fy) in &ys {
        for &(x0, x1, fx) in &xs {
            let s = |x: usize, y: usize| f64::from(src.data[y * src.w + x]);
            let top = s(x0, y0) * (1.0 - fx) + s(x1, y0) * fx;
            let bot = s(x0, y1) * (1.0 - fx) + s(x1, y1) * fx;
            out.push((top * (1.0 - fy) + bot * fy + 0.5) as u8);
        }
    }
    out
}

/// Upright, scaled to fill width x height (the overflow cropped evenly on both sides), as I420.
pub fn to_frame(picture: &Picture<'_>, width: u32, height: u32) -> Result<Frame, ConvertError> {
    let (w, h) = (check_side(picture.width)?, check_side(picture.height)?);
    let (dw, dh) = (check_side(width)?, check_side(height)?);
    let [y, u, v] = to_planes(picture, w, h)?;
    let [y, u, v] = [y, u, v].map(|p| rotate(p, picture.rotation));
    let (uw, uh) = (y.w as f64, y.h as f64);
    // Scale that makes the picture cover the destination, and the part of it that stays.
    let s = (dw as f64 / uw).max(dh as f64 / uh);
    let (fw, fh) = (dw as f64 / s / uw, dh as f64 / s / uh);
    let crop = ((1.0 - fw) / 2.0, (1.0 - fh) / 2.0, fw, fh);
    Ok(Frame {
        width,
        height,
        poc: 0,
        y: scale(&y, crop, dw, dh),
        u: scale(&u, crop, dw / 2, dh / 2),
        v: scale(&v, crop, dw / 2, dh / 2),
    })
}

/// The frame as `format` into `dst`, laid out as abi-v2.h says for ws_frame_copy.
pub fn copy_frame(
    frame: &Frame,
    format: PixelFormat,
    dst: &mut [u8],
    stride: usize,
) -> Result<(), ConvertError> {
    let (w, h) = (check_side(frame.width)?, check_side(frame.height)?);
    let (cw, ch) = (w / 2, h / 2);
    if frame.y.len() < w * h || frame.u.len() < cw * ch || frame.v.len() < cw * ch {
        return Err(ConvertError::BadPlane);
    }
    let needed = match format {
        PixelFormat::Bgra | PixelFormat::Rgba => {
            (stride >= 4 * w).then(|| stride.checked_mul(h)).flatten()
        }
        PixelFormat::Nv12 | PixelFormat::Nv21 => {
            (stride >= w).then(|| stride.checked_mul(h + ch)).flatten()
        }
        PixelFormat::I420 => (stride >= w)
            .then(|| {
                let luma = stride.checked_mul(h)?;
                luma.checked_add((stride / 2).checked_mul(2 * ch)?)
            })
            .flatten(),
    };
    match needed {
        Some(n) if dst.len() >= n => {}
        _ => return Err(ConvertError::BadDestination),
    }
    match format {
        PixelFormat::Bgra | PixelFormat::Rgba => {
            let bgra = format == PixelFormat::Bgra;
            for r in 0..h {
                for x in 0..w {
                    let ci = (r / 2) * cw + x / 2;
                    let (rr, g, b) = yuv_to_rgb(frame.y[r * w + x], frame.u[ci], frame.v[ci]);
                    let o = r * stride + 4 * x;
                    dst[o..o + 4].copy_from_slice(&if bgra {
                        [b, g, rr, 255]
                    } else {
                        [rr, g, b, 255]
                    });
                }
            }
        }
        PixelFormat::Nv12 | PixelFormat::Nv21 => {
            let swap = format == PixelFormat::Nv21;
            for r in 0..h {
                dst[r * stride..r * stride + w].copy_from_slice(&frame.y[r * w..(r + 1) * w]);
            }
            for r in 0..ch {
                for c in 0..cw {
                    let (a, b) = (frame.u[r * cw + c], frame.v[r * cw + c]);
                    let o = (h + r) * stride + 2 * c;
                    (dst[o], dst[o + 1]) = if swap { (b, a) } else { (a, b) };
                }
            }
        }
        PixelFormat::I420 => {
            let cs = stride / 2;
            for r in 0..h {
                dst[r * stride..r * stride + w].copy_from_slice(&frame.y[r * w..(r + 1) * w]);
            }
            let u0 = h * stride;
            let v0 = u0 + ch * cs;
            for r in 0..ch {
                dst[u0 + r * cs..u0 + r * cs + cw].copy_from_slice(&frame.u[r * cw..(r + 1) * cw]);
                dst[v0 + r * cs..v0 + r * cs + cw].copy_from_slice(&frame.v[r * cw..(r + 1) * cw]);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// White, yellow, cyan, green, magenta, red, blue, black.
    const BARS: [(f64, f64, f64); 8] = [
        (255.0, 255.0, 255.0),
        (255.0, 255.0, 0.0),
        (0.0, 255.0, 255.0),
        (0.0, 255.0, 0.0),
        (255.0, 0.0, 255.0),
        (255.0, 0.0, 0.0),
        (0.0, 0.0, 255.0),
        (0.0, 0.0, 0.0),
    ];

    fn yuv601(c: (f64, f64, f64)) -> (f64, f64, f64) {
        let (r, g, b) = (c.0 / 255.0, c.1 / 255.0, c.2 / 255.0);
        (
            16.0 + 65.481 * r + 128.553 * g + 24.966 * b,
            128.0 - 37.797 * r - 74.203 * g + 112.0 * b,
            128.0 + 112.0 * r - 93.786 * g - 18.214 * b,
        )
    }

    fn bar(x: usize, width: usize) -> usize {
        (x * 8 / width).min(7)
    }

    /// Bars as planes of `format` with each stride `pad` bytes wider than needed, padding 0xAA.
    fn bars(format: PixelFormat, w: usize, h: usize, pad: usize) -> (Vec<Vec<u8>>, [usize; 3]) {
        let mut planes = Vec::new();
        let mut strides = [0usize; 3];
        let col = |x: usize| BARS[bar(x, w)];
        let px = |c: (f64, f64, f64)| (c.0 as i32, c.1 as i32, c.2 as i32);
        match format {
            PixelFormat::Bgra | PixelFormat::Rgba => {
                strides[0] = 4 * w + pad;
                let mut p = vec![0xAAu8; strides[0] * h];
                for r in 0..h {
                    for x in 0..w {
                        let (rr, g, b) = px(col(x));
                        let q = [rr as u8, g as u8, b as u8, 255];
                        let q = if format == PixelFormat::Bgra {
                            [q[2], q[1], q[0], 255]
                        } else {
                            q
                        };
                        p[r * strides[0] + 4 * x..][..4].copy_from_slice(&q);
                    }
                }
                planes.push(p);
            }
            _ => {
                let yuv = |x: usize| {
                    let c = col(x);
                    let (y, u, v) = yuv601(c);
                    (y.round() as u8, u.round() as u8, v.round() as u8)
                };
                strides[0] = w + pad;
                let mut y = vec![0xAAu8; strides[0] * h];
                for r in 0..h {
                    for x in 0..w {
                        y[r * strides[0] + x] = yuv(x).0;
                    }
                }
                planes.push(y);
                if format == PixelFormat::I420 {
                    strides[1] = w / 2 + pad;
                    strides[2] = w / 2 + pad;
                    let mut u = vec![0xAAu8; strides[1] * h / 2];
                    let mut v = vec![0xAAu8; strides[2] * h / 2];
                    for r in 0..h / 2 {
                        for x in 0..w / 2 {
                            u[r * strides[1] + x] = yuv(2 * x).1;
                            v[r * strides[2] + x] = yuv(2 * x).2;
                        }
                    }
                    planes.push(u);
                    planes.push(v);
                } else {
                    strides[1] = w + pad;
                    let mut uv = vec![0xAAu8; strides[1] * h / 2];
                    for r in 0..h / 2 {
                        for x in 0..w / 2 {
                            let (_, u, v) = yuv(2 * x);
                            let (a, b) = if format == PixelFormat::Nv12 {
                                (u, v)
                            } else {
                                (v, u)
                            };
                            uv[r * strides[1] + 2 * x] = a;
                            uv[r * strides[1] + 2 * x + 1] = b;
                        }
                    }
                    planes.push(uv);
                }
            }
        }
        (planes, strides)
    }

    fn picture<'a>(
        format: PixelFormat,
        w: u32,
        h: u32,
        planes: &'a [Vec<u8>],
        strides: [usize; 3],
        rotation: Rotation,
    ) -> Picture<'a> {
        let empty: &[u8] = &[];
        Picture {
            format,
            width: w,
            height: h,
            planes: [
                planes.first().map_or(empty, |p| p.as_slice()),
                planes.get(1).map_or(empty, |p| p.as_slice()),
                planes.get(2).map_or(empty, |p| p.as_slice()),
            ],
            strides,
            rotation,
        }
    }

    fn convert_bars(format: PixelFormat, w: usize, h: usize) -> Frame {
        let (planes, strides) = bars(format, w, h, 32);
        let pic = picture(format, w as u32, h as u32, &planes, strides, Rotation::R0);
        to_frame(&pic, 640, 480).unwrap()
    }

    #[test]
    fn colour_bars_in_every_format_match_bt601() {
        for format in [
            PixelFormat::Nv12,
            PixelFormat::Nv21,
            PixelFormat::Bgra,
            PixelFormat::Rgba,
            PixelFormat::I420,
        ] {
            let f = convert_bars(format, 640, 480);
            assert_eq!((f.width, f.height), (640, 480), "{format:?}");
            for r in (0..480).step_by(7) {
                for x in 0..640 {
                    let e = yuv601(BARS[bar(x, 640)]);
                    let y = f64::from(f.y[r * 640 + x]);
                    let u = f64::from(f.u[(r / 2) * 320 + x / 2]);
                    let v = f64::from(f.v[(r / 2) * 320 + x / 2]);
                    assert!(
                        (y - e.0).abs() <= 2.0,
                        "{format:?} Y at {x},{r}: {y} vs {}",
                        e.0
                    );
                    assert!(
                        (u - e.1).abs() <= 2.0,
                        "{format:?} U at {x},{r}: {u} vs {}",
                        e.1
                    );
                    assert!(
                        (v - e.2).abs() <= 2.0,
                        "{format:?} V at {x},{r}: {v} vs {}",
                        e.2
                    );
                }
            }
        }
    }

    #[test]
    fn planes_ending_at_the_last_rows_picture_bytes_convert_like_full_ones_and_one_byte_less_is_refused()
     {
        let (w, h) = (640usize, 480usize);
        for format in [
            PixelFormat::Nv12,
            PixelFormat::Nv21,
            PixelFormat::Bgra,
            PixelFormat::Rgba,
            PixelFormat::I420,
        ] {
            let (planes, strides) = bars(format, w, h, 32);
            // Bytes in a row and rows of each plane.
            let shapes: Vec<(usize, usize)> = match format {
                PixelFormat::I420 => vec![(w, h), (w / 2, h / 2), (w / 2, h / 2)],
                PixelFormat::Nv12 | PixelFormat::Nv21 => vec![(w, h), (w, h / 2)],
                _ => vec![(4 * w, h)],
            };
            let full = to_frame(
                &picture(format, w as u32, h as u32, &planes, strides, Rotation::R0),
                640,
                480,
            )
            .unwrap();
            let cut = |less: usize| -> Vec<Vec<u8>> {
                planes
                    .iter()
                    .zip(&shapes)
                    .enumerate()
                    .map(|(i, (p, &(row, rows)))| {
                        p[..strides[i] * (rows - 1) + row - less].to_vec()
                    })
                    .collect()
            };
            let min = cut(0);
            let got = to_frame(
                &picture(format, w as u32, h as u32, &min, strides, Rotation::R0),
                640,
                480,
            )
            .unwrap();
            assert!(
                got.y == full.y && got.u == full.u && got.v == full.v,
                "{format:?}"
            );
            for short in 0..planes.len() {
                let mut one_less = cut(0);
                one_less[short].pop();
                let r = to_frame(
                    &picture(format, w as u32, h as u32, &one_less, strides, Rotation::R0),
                    640,
                    480,
                );
                assert!(
                    matches!(r, Err(ConvertError::BadPlane)),
                    "{format:?} plane {short}"
                );
            }
        }
    }

    #[test]
    fn wide_pictures_are_scaled_and_cropped_evenly() {
        let f = convert_bars(PixelFormat::Bgra, 1280, 720);
        assert_eq!((f.width, f.height), (640, 480));
        assert_eq!(
            (f.y.len(), f.u.len(), f.v.len()),
            (640 * 480, 320 * 240, 320 * 240)
        );
        let row = &f.y[240 * 640..241 * 640];
        // The crop keeps source bars 1 to 6, each 640 / 6 pixels wide.
        let ys: Vec<f64> = (1..7).map(|k| yuv601(BARS[k]).0).collect();
        let bar_of = |x: usize| (x * 6 / 640).min(5);
        // Middle column pair: the fourth and fifth source bars (indices 3 and 4).
        assert!((f64::from(row[319]) - ys[2]).abs() <= 2.0);
        assert!((f64::from(row[320]) - ys[3]).abs() <= 2.0);
        // The chroma planes keep the same bars: the middle pair, and the two edges.
        let crow = 120 * 320;
        for (plane, name, pick) in [
            (
                &f.u,
                "U",
                (|c: (f64, f64, f64)| c.1) as fn((f64, f64, f64)) -> f64,
            ),
            (&f.v, "V", |c| c.2),
        ] {
            for (x, bar) in [(0usize, 1usize), (159, 3), (160, 4), (319, 6)] {
                let e = pick(yuv601(BARS[bar]));
                let got = f64::from(plane[crow + x]);
                assert!((got - e).abs() <= 2.0, "{name} at {x}: {got} vs {e}");
            }
        }
        // Edges: the first and last kept bars, and every boundary where it should be, within 2 pixels.
        assert!((f64::from(row[0]) - ys[0]).abs() <= 2.0);
        assert!((f64::from(row[639]) - ys[5]).abs() <= 2.0);
        for x in 0..640usize {
            let near_edge = (0..=6).any(|k| (x as f64 + 0.5 - k as f64 * 640.0 / 6.0).abs() <= 2.0);
            if !near_edge {
                let e = ys[bar_of(x)];
                assert!(
                    (f64::from(row[x]) - e).abs() <= 2.0,
                    "x {x}: {} vs {e}",
                    row[x]
                );
            }
        }
    }

    #[test]
    fn rotation_puts_the_marker_in_the_upright_corner() {
        // A 480x640 picture, white marker 160x160 in its top-left corner, black elsewhere.
        let (w, h) = (480usize, 640usize);
        let mut y = vec![16u8; w * h];
        for r in 0..160 {
            for x in 0..160 {
                y[r * w + x] = 235;
            }
        }
        // The same marker in the chroma planes: U high and V low inside, neutral elsewhere.
        let (cw, ch) = (w / 2, h / 2);
        let mut u = vec![128u8; cw * ch];
        let mut v = vec![128u8; cw * ch];
        for r in 0..80 {
            for x in 0..80 {
                u[r * cw + x] = 200;
                v[r * cw + x] = 60;
            }
        }
        let planes = vec![y, u, v];
        let strides = [w, w / 2, w / 2];
        // Degrees clockwise: the top-left corner goes to top-right, bottom-right, bottom-left.
        let cases = [
            (Rotation::R90, (1, 0)),
            (Rotation::R180, (1, 1)),
            (Rotation::R270, (0, 1)),
        ];
        for (rotation, (cx, cy)) in cases {
            let pic = picture(
                PixelFormat::I420,
                w as u32,
                h as u32,
                &planes,
                strides,
                rotation,
            );
            let f = to_frame(&pic, 640, 480).unwrap();
            for (qx, qy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let x = if qx == 1 { 640 - 12 } else { 12 };
                let r = if qy == 1 { 480 - 12 } else { 12 };
                let bright = f.y[r * 640 + x] > 200;
                let ci = (r / 2) * 320 + x / 2;
                let (cu, cv) = (f.u[ci], f.v[ci]);
                let marked = (qx, qy) == (cx, cy);
                assert!(
                    (cu > 180 && cv < 80) == marked && (marked || (cu == 128 && cv == 128)),
                    "{rotation:?} corner {qx},{qy}: U {cu} V {cv}"
                );
                assert_eq!(
                    bright,
                    (qx, qy) == (cx, cy),
                    "{rotation:?} corner {qx},{qy}: Y {}",
                    f.y[r * 640 + x]
                );
            }
        }
    }

    #[test]
    fn copy_frame_round_trips_and_refuses_bad_arguments() {
        let (planes, _) = bars(PixelFormat::I420, 640, 480, 0);
        let frame = Frame {
            width: 640,
            height: 480,
            poc: 0,
            y: planes[0].clone(),
            u: planes[1].clone(),
            v: planes[2].clone(),
        };
        for format in [
            PixelFormat::Rgba,
            PixelFormat::Bgra,
            PixelFormat::Nv12,
            PixelFormat::Nv21,
            PixelFormat::I420,
        ] {
            let stride = match format {
                PixelFormat::Rgba | PixelFormat::Bgra => 4 * 640 + 64,
                _ => 640 + 64,
            };
            let rows = match format {
                PixelFormat::Rgba | PixelFormat::Bgra => 480,
                _ => 480 + 240,
            };
            let mut dst = vec![0x55u8; stride * rows];
            copy_frame(&frame, format, &mut dst, stride).unwrap();
            let (p, st) = match format {
                PixelFormat::I420 => (
                    vec![
                        dst[..stride * 480].to_vec(),
                        dst[stride * 480..][..stride / 2 * 240].to_vec(),
                        dst[stride * 480 + stride / 2 * 240..][..stride / 2 * 240].to_vec(),
                    ],
                    [stride, stride / 2, stride / 2],
                ),
                PixelFormat::Nv12 | PixelFormat::Nv21 => (
                    vec![dst[..stride * 480].to_vec(), dst[stride * 480..].to_vec()],
                    [stride, stride, 0],
                ),
                _ => (vec![dst.clone()], [stride, 0, 0]),
            };
            let back =
                to_frame(&picture(format, 640, 480, &p, st, Rotation::R0), 640, 480).unwrap();
            for (name, a, b) in [
                ("Y", &frame.y, &back.y),
                ("U", &frame.u, &back.u),
                ("V", &frame.v, &back.v),
            ] {
                let worst = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(worst <= 3, "{format:?} {name}: worst {worst}");
            }
        }
        // A destination one byte short, and a stride below the row.
        let mut short = vec![0u8; 4 * 640 * 480 - 1];
        assert_eq!(
            copy_frame(&frame, PixelFormat::Rgba, &mut short, 4 * 640),
            Err(ConvertError::BadDestination)
        );
        let mut ok = vec![0u8; 4 * 640 * 480];
        assert_eq!(
            copy_frame(&frame, PixelFormat::Rgba, &mut ok, 4 * 640 - 4),
            Err(ConvertError::BadDestination)
        );
        // Sizes.
        let (p, st) = bars(PixelFormat::Bgra, 640, 480, 0);
        for bad in [15u32, 17, 5000] {
            let pic = picture(PixelFormat::Bgra, bad, 480, &p, st, Rotation::R0);
            assert_eq!(
                to_frame(&pic, 640, 480).unwrap_err(),
                ConvertError::BadSize,
                "width {bad}"
            );
        }
        // A plane shorter than stride * rows.
        let short_plane = vec![p[0][..p[0].len() - st[0]].to_vec()];
        let pic = picture(PixelFormat::Bgra, 640, 480, &short_plane, st, Rotation::R0);
        assert_eq!(
            to_frame(&pic, 640, 480).unwrap_err(),
            ConvertError::BadPlane
        );
    }

    #[test]
    fn a_huge_stride_is_refused_without_a_panic() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let strides = [1usize << 63, 1 << 62, (1 << 61) + 1];
        for format in [PixelFormat::Bgra, PixelFormat::Nv12, PixelFormat::I420] {
            for stride in strides {
                let plane = vec![0u8; 4096];
                let planes = vec![plane.clone(), plane.clone(), plane];
                let pic = picture(format, 16, 16, &planes, [stride; 3], Rotation::R0);
                let got = catch_unwind(AssertUnwindSafe(|| to_frame(&pic, 16, 16).map(|_| ())));
                assert_eq!(
                    got.ok(),
                    Some(Err(ConvertError::BadPlane)),
                    "to_frame {format:?} stride {stride}"
                );
                let frame = Frame {
                    width: 16,
                    height: 16,
                    poc: 0,
                    y: vec![0; 256],
                    u: vec![0; 64],
                    v: vec![0; 64],
                };
                let mut dst = vec![0u8; 4096];
                let got = catch_unwind(AssertUnwindSafe(|| {
                    copy_frame(&frame, format, &mut dst, stride)
                }));
                assert_eq!(
                    got.ok(),
                    Some(Err(ConvertError::BadDestination)),
                    "copy_frame {format:?} stride {stride}"
                );
            }
        }
    }

    #[test]
    fn the_colour_maths_matches_bt601_on_the_eight_bars() {
        for c in BARS {
            let (r, g, b) = (c.0 as i32, c.1 as i32, c.2 as i32);
            let (ey, eu, ev) = yuv601(c);
            let (y, u, v) = (rgb_to_y(r, g, b), rgb_to_u(r, g, b), rgb_to_v(r, g, b));
            for (name, got, e) in [("Y", y, ey), ("U", u, eu), ("V", v, ev)] {
                assert!(
                    (f64::from(got) - e).abs() <= 1.0,
                    "{name} of {c:?}: {got} vs {e}"
                );
            }
            // Back from the exact BT.601 values, not from our own.
            let (ry, ru, rv) = (ey.round() as u8, eu.round() as u8, ev.round() as u8);
            let (rr, rg, rb) = yuv_to_rgb(ry, ru, rv);
            for (name, got, e) in [("R", rr, c.0), ("G", rg, c.1), ("B", rb, c.2)] {
                assert!(
                    (f64::from(got) - e).abs() <= 1.0,
                    "{name} from yuv of {c:?}: {got} vs {e}"
                );
            }
        }
    }
}
