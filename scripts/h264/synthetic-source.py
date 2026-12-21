"""Write a deterministic I420 test sequence: a textured background with moving blocks and a little noise.

Usage: python3 -I scripts/h264/synthetic-source.py <width> <height> <frames> <out.yuv> [noise-mask]
noise-mask (default 7) is ANDed with a pseudo-random byte and added to the luma; 255 gives heavy noise.
The content is only a workload for the JM encoder; it has no meaning beyond being reproducible.
"""
import sys


def main():
    width, height, frames = (int(a) for a in sys.argv[1:4])
    out = sys.argv[4]
    noise = int(sys.argv[5]) if len(sys.argv) > 5 else 7
    seed = 12345
    cw, ch = width // 2, height // 2
    with open(out, "wb") as f:
        for t in range(frames):
            luma = bytearray(width * height)
            for y in range(height):
                row = y * width
                for x in range(width):
                    seed = (seed * 1103515245 + 12345) & 0x7FFFFFFF
                    v = 96 + ((x + 2 * t) * 3 + y * 2) % 64 + ((seed >> 16) & noise)
                    # two moving blocks
                    bx = (8 * t + 20) % max(1, width - 40)
                    by = (4 * t + 10) % max(1, height - 40)
                    if bx <= x < bx + 32 and by <= y < by + 32:
                        v = 200 + ((x ^ y) & 15)
                    cx = (width - 24 - 6 * t) % max(1, width - 24)
                    if cx <= x < cx + 24 and height // 2 <= y < height // 2 + 24:
                        v = 40 + ((x + y) & 15)
                    luma[row + x] = min(v, 255)
            f.write(luma)
            for plane in range(2):
                chroma = bytearray(cw * ch)
                for y in range(ch):
                    for x in range(cw):
                        chroma[y * cw + x] = 110 + plane * 30 + ((x + t) // 4 + y // 4) % 16
                f.write(chroma)


main()
