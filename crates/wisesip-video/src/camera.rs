//! The synthetic camera and the counter reader.
//!
//! Layout of every 640x480 picture, in blocks of `BLOCK` x `BLOCK` luma samples:
//! - row 0: columns 0..16 are the counter bits, most significant first (white is 1, black is 0);
//!   columns 16..20 are fixed sync blocks;
//! - row 1: columns 0..20 are fixed sync blocks, alternating white and black;
//! - below row 1: a moving pattern that depends on the counter.
//!
//! The reader takes each block's mean luma and accepts only clearly dark or clearly bright
//! blocks, so quantisation noise does not change the reading and a picture without the sync
//! pattern reads as no counter.
use wisesip_h264::Frame;

const WIDTH: usize = 640;
const HEIGHT: usize = 480;
/// Side of a counter or sync block in luma samples.
const BLOCK: usize = 32;
const COUNTER_BITS: usize = 16;
/// Blocks per sync row (and per picture row of the header).
const HEADER_COLUMNS: usize = 20;
/// First luma row of the moving pattern, independent of `BLOCK`.
const PATTERN_TOP: usize = 64;
/// A block mean below this is black, above `BRIGHT_MIN` white; between is unreadable.
const DARK_MAX: u32 = 64;
const BRIGHT_MIN: u32 = 192;

/// The fixed sync value at header `row`, `column`; the counter row has sync only from column 16.
fn sync_bit(row: usize, column: usize) -> bool {
    if row == 0 {
        column % 4 < 2
    } else {
        column.is_multiple_of(2)
    }
}

/// A synthetic camera: picture n carries counter n.
pub struct Camera;

impl Camera {
    /// Picture number `counter` (only its low 16 bits are drawn).
    pub fn frame(counter: u32) -> Frame {
        let n = (counter & 0xffff) as usize;
        let mut y = vec![0u8; WIDTH * HEIGHT];
        let mut u = vec![128u8; WIDTH * HEIGHT / 4];
        let mut v = vec![128u8; WIDTH * HEIGHT / 4];

        // Moving pattern: a diagonal gradient that scrolls and a bouncing box.
        for row in PATTERN_TOP..HEIGHT {
            for col in 0..WIDTH {
                y[row * WIDTH + col] = (48 + ((row + col + 3 * n) % 160)) as u8;
            }
        }
        let bounce = |extent: usize, speed: usize| {
            let period = 2 * extent;
            let p = (speed * n) % period;
            if p < extent { p } else { period - p }
        };
        let box_x = bounce(WIDTH - 96, 5);
        let box_y = PATTERN_TOP + bounce(HEIGHT - PATTERN_TOP - 96, 3);
        for row in box_y..box_y + 96 {
            for col in box_x..box_x + 96 {
                y[row * WIDTH + col] = 235;
            }
        }
        for row in 0..HEIGHT / 2 {
            for col in 0..WIDTH / 2 {
                u[row * (WIDTH / 2) + col] = (64 + (col + n) % 128) as u8;
                v[row * (WIDTH / 2) + col] = (64 + (row + 2 * n) % 128) as u8;
            }
        }

        // Header: counter and sync blocks.
        for row in 0..2 {
            for column in 0..HEADER_COLUMNS {
                let white = if row == 0 && column < COUNTER_BITS {
                    (n >> (COUNTER_BITS - 1 - column)) & 1 == 1
                } else {
                    sync_bit(row, column)
                };
                fill_block(&mut y, row, column, if white { 255 } else { 0 });
            }
        }
        // Keep the header's chroma neutral.
        for row in 0..PATTERN_TOP / 2 {
            for col in 0..WIDTH / 2 {
                u[row * (WIDTH / 2) + col] = 128;
                v[row * (WIDTH / 2) + col] = 128;
            }
        }

        Frame {
            width: WIDTH as u32,
            height: HEIGHT as u32,
            poc: 0,
            y,
            u,
            v,
        }
    }
}

fn fill_block(y: &mut [u8], row: usize, column: usize, value: u8) {
    for r in row * BLOCK..(row + 1) * BLOCK {
        let start = r * WIDTH + column * BLOCK;
        y[start..start + BLOCK].fill(value);
    }
}

/// The bit drawn in header block `row`, `column`: `Some(true)` for clearly white, `Some(false)` for
/// clearly black, `None` when the mean is in between.
fn block_bit(frame: &Frame, row: usize, column: usize) -> Option<bool> {
    let mut sum = 0u32;
    for r in row * BLOCK..(row + 1) * BLOCK {
        let start = r * WIDTH + column * BLOCK;
        sum += frame.y[start..start + BLOCK]
            .iter()
            .map(|&s| u32::from(s))
            .sum::<u32>();
    }
    let mean = sum / (BLOCK * BLOCK) as u32;
    if mean < DARK_MAX {
        Some(false)
    } else if mean > BRIGHT_MIN {
        Some(true)
    } else {
        None
    }
}

/// The counter drawn in `frame`, or `None` when the sync pattern is absent.
pub fn read_counter(frame: &Frame) -> Option<u32> {
    if frame.width as usize != WIDTH
        || frame.height as usize != HEIGHT
        || frame.y.len() != WIDTH * HEIGHT
    {
        return None;
    }
    for row in 0..2 {
        for column in 0..HEADER_COLUMNS {
            if row == 0 && column < COUNTER_BITS {
                continue;
            }
            if block_bit(frame, row, column)? != sync_bit(row, column) {
                return None;
            }
        }
    }
    let mut counter = 0u32;
    for column in 0..COUNTER_BITS {
        counter = counter << 1 | u32::from(block_bit(frame, 0, column)?);
    }
    Some(counter)
}
