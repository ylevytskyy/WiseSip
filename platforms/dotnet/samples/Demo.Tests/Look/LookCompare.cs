using System.Runtime.InteropServices;
using Avalonia;
using Avalonia.Media.Imaging;
using Avalonia.Platform;

namespace Demo.Tests.Look;

/// <summary>A rectangle of the window in pixels, as <c>Region</c> in platforms/expo/verify/e2e/compare.ts.</summary>
public readonly record struct Region(int X, int Y, int Width, int Height);

/// <summary>
/// The comparison rule of platforms/expo/verify/e2e/compare.ts: <c>measure()</c> over the region, with the pixel test of
/// pixelmatch 8.0.0 (the version platforms/expo/verify/bun.lock pins), threshold 0.1, anti-aliasing detection on
/// (includeAA false). Note that pixelmatch 8 measures colour distance as OKLab HyAB, not the YIQ delta of earlier versions.
/// </summary>
public static class LookCompare
{
    public const double Limit = 0.02;
    public const double MeanLimit = 8;
    private const double Threshold = 0.1;

    public static readonly Region Sidebar = new(0, 0, 272, 760);
    public static readonly Region Stage = new(272, 0, 620, 760);
    public static readonly Region Inspector = new(892, 0, 288, 760);

    /// <summary>The masks that touch <paramref name="region"/>, each clipped to it (window coordinates), as the Expo specs pass them per region.</summary>
    public static IReadOnlyList<Region> MasksFor(Region region, IReadOnlyList<Region> masks)
    {
        var clipped = new List<Region>();
        foreach (var mask in masks)
        {
            var x0 = Math.Max(mask.X, region.X);
            var y0 = Math.Max(mask.Y, region.Y);
            var x1 = Math.Min(mask.X + mask.Width, region.X + region.Width);
            var y1 = Math.Min(mask.Y + mask.Height, region.Y + region.Height);
            if (x1 > x0 && y1 > y0) clipped.Add(new Region(x0, y0, x1 - x0, y1 - y0));
        }
        return clipped;
    }

    /// <summary>Whether a measurement passes both gates.</summary>
    public static bool WithinLimits(double share, double mean) => share <= Limit && mean <= MeanLimit;

    /// <summary>
    /// Compares <paramref name="region"/> of two full pictures; masks (picture coordinates) are painted the same in both and left
    /// out of both numbers. Share: differing pixels over unmasked pixels (0 to 1). Mean: mean absolute R, G, B difference
    /// over the unmasked pixels (0 to 255). Diff: the pixelmatch diff picture of the region.
    /// </summary>
    public static (double Share, double Mean, Bitmap Diff) Measure(Bitmap actual, Bitmap reference, Region region, IReadOnlyList<Region> masks)
    {
        var a = Crop(ToRgba(actual, out var aw, out var ah), aw, ah, region);
        var r = Crop(ToRgba(reference, out var rw, out var rh), rw, rh, region);
        foreach (var mask in masks)
        {
            Paint(a, mask, region);
            Paint(r, mask, region);
        }
        var diff = new byte[a.Length];
        var differing = Pixelmatch(a, r, diff, region.Width, region.Height);
        var masked = masks.Sum(m => (long)m.Width * m.Height);
        var unmasked = Math.Max(1, (long)region.Width * region.Height - masked);
        long total = 0;
        for (var i = 0; i < a.Length; i += 4)
            total += Math.Abs(a[i] - r[i]) + Math.Abs(a[i + 1] - r[i + 1]) + Math.Abs(a[i + 2] - r[i + 2]);
        return ((double)differing / unmasked, (double)total / (3.0 * unmasked), FromRgba(region.Width, region.Height, diff));
    }

    /// <summary>A bitmap from straight (non-premultiplied) RGBA bytes.</summary>
    public static Bitmap FromRgba(int width, int height, byte[] rgba)
    {
        var bitmap = new WriteableBitmap(new PixelSize(width, height), new Vector(96, 96), PixelFormat.Rgba8888, AlphaFormat.Unpremul);
        using var frame = bitmap.Lock();
        for (var y = 0; y < height; y++)
            Marshal.Copy(rgba, y * width * 4, frame.Address + y * frame.RowBytes, width * 4);
        return bitmap;
    }

    /// <summary>The pixels of a bitmap as straight RGBA bytes, row after row.</summary>
    public static byte[] ToRgba(Bitmap bitmap, out int width, out int height)
    {
        width = bitmap.PixelSize.Width;
        height = bitmap.PixelSize.Height;
        using var copy = new WriteableBitmap(bitmap.PixelSize, new Vector(96, 96), PixelFormat.Rgba8888, AlphaFormat.Unpremul);
        using (var frame = copy.Lock())
            bitmap.CopyPixels(frame);
        var data = new byte[width * height * 4];
        using var read = copy.Lock();
        for (var y = 0; y < height; y++)
            Marshal.Copy(read.Address + y * read.RowBytes, data, y * width * 4, width * 4);
        return data;
    }

    private static byte[] Crop(byte[] source, int width, int height, Region region)
    {
        if (region.X < 0 || region.Y < 0 || region.X + region.Width > width || region.Y + region.Height > height)
            throw new ArgumentException($"region {region} is outside a {width}x{height} picture");
        var data = new byte[region.Width * region.Height * 4];
        for (var y = 0; y < region.Height; y++)
            Buffer.BlockCopy(source, ((region.Y + y) * width + region.X) * 4, data, y * region.Width * 4, region.Width * 4);
        return data;
    }

    private static void Paint(byte[] data, Region mask, Region region)
    {
        for (var y = mask.Y - region.Y; y < mask.Y - region.Y + mask.Height; y++)
            for (var x = mask.X - region.X; x < mask.X - region.X + mask.Width; x++)
            {
                if (x < 0 || y < 0 || x >= region.Width || y >= region.Height) continue;
                var i = (y * region.Width + x) * 4;
                data[i] = 255; data[i + 1] = 0; data[i + 2] = 255; data[i + 3] = 255;
            }
    }

    // ---- pixelmatch 8.0.0 (index.js), default options but for the diff output; windowSize and ignoreMask are not used. ----

    private static int Pixelmatch(byte[] img1, byte[] img2, byte[] output, int width, int height)
    {
        var len = width * height;
        var a32 = MemoryMarshal.Cast<byte, uint>(img1);
        var b32 = MemoryMarshal.Cast<byte, uint>(img2);
        var identical = true;
        for (var i = 0; i < len; i++)
            if (a32[i] != b32[i]) { identical = false; break; }
        if (identical)
        {
            for (int i = 0, pos = 0; i < len; i++, pos += 4) DrawGrayPixel(output, pos, img1, 0.1);
            return 0;
        }
        var diff = 0;
        for (int i = 0, pos = 0; i < len; i++, pos += 4)
        {
            var delta = a32[i] == b32[i] ? 0 : ColorDelta(img1, img2, pos);
            if (delta != 0)
            {
                var x = i % width;
                var y = i / width;
                if (Antialiased(img1, x, y, width, height, a32, b32) || Antialiased(img2, x, y, width, height, b32, a32))
                    DrawPixel(output, pos, 255, 255, 0);
                else
                {
                    DrawPixel(output, pos, 255, 0, 0);
                    diff++;
                }
            }
            else
                DrawGrayPixel(output, pos, img1, 0.1);
        }
        return diff;
    }

    private static bool Antialiased(byte[] img, int x1, int y1, int width, int height, ReadOnlySpan<uint> a32, ReadOnlySpan<uint> b32)
    {
        var x0 = x1 > 0 ? x1 - 1 : 0;
        var y0 = y1 > 0 ? y1 - 1 : 0;
        var x2 = x1 < width - 1 ? x1 + 1 : width - 1;
        var y2 = y1 < height - 1 ? y1 + 1 : height - 1;
        var pos4 = (y1 * width + x1) * 4;
        int cr = img[pos4], cg = img[pos4 + 1], cb = img[pos4 + 2], ca = img[pos4 + 3];
        var zeroes = x1 == x0 || x1 == x2 || y1 == y0 || y1 == y2 ? 1 : 0;
        double min = 0, max = 0;
        int minX = 0, minY = 0, maxX = 0, maxY = 0;
        var rowStep = width * 4;
        for (var x = x0; x <= x2; x++)
        {
            var m = (y0 * width + x) * 4;
            for (var y = y0; y <= y2; y++, m += rowStep)
            {
                if (x == x1 && y == y1) continue;
                var delta = BrightnessDelta(img, m, cr, cg, cb, ca);
                if (delta == 0)
                {
                    zeroes++;
                    if (zeroes > 2) return false;
                }
                else if (delta < min) { min = delta; minX = x; minY = y; }
                else if (delta > max) { max = delta; maxX = x; maxY = y; }
            }
        }
        if (min == 0 || max == 0) return false;
        return (HasManySiblings(a32, minX, minY, width, height) && HasManySiblings(b32, minX, minY, width, height)) ||
               (HasManySiblings(a32, maxX, maxY, width, height) && HasManySiblings(b32, maxX, maxY, width, height));
    }

    private static bool HasManySiblings(ReadOnlySpan<uint> img, int x1, int y1, int width, int height)
    {
        var pos1 = y1 * width + x1;
        var val = img[pos1];
        if (x1 > 0 && x1 < width - 1 && y1 > 0 && y1 < height - 1)
        {
            return (val == img[pos1 - width - 1] ? 1 : 0) + (val == img[pos1 - 1] ? 1 : 0) + (val == img[pos1 + width - 1] ? 1 : 0) +
                   (val == img[pos1 - width] ? 1 : 0) + (val == img[pos1 + width] ? 1 : 0) +
                   (val == img[pos1 - width + 1] ? 1 : 0) + (val == img[pos1 + 1] ? 1 : 0) + (val == img[pos1 + width + 1] ? 1 : 0) > 2;
        }
        var x0 = x1 > 0 ? x1 - 1 : 0;
        var y0 = y1 > 0 ? y1 - 1 : 0;
        var x2 = x1 < width - 1 ? x1 + 1 : width - 1;
        var y2 = y1 < height - 1 ? y1 + 1 : height - 1;
        var zeroes = x1 == x0 || x1 == x2 || y1 == y0 || y1 == y2 ? 1 : 0;
        for (var x = x0; x <= x2; x++)
        {
            var pos = y0 * width + x;
            for (var y = y0; y <= y2; y++, pos += width)
            {
                if (x == x1 && y == y1) continue;
                zeroes += val == img[pos] ? 1 : 0;
                if (zeroes > 2) return true;
            }
        }
        return false;
    }

    private static readonly double[] Lin = BuildLin();
    private const int CbrtN = 4096;
    private const int CbrtExact = 8;
    private static readonly double[] Cbrt = BuildCbrt();
    private const double ToeK1 = 0.206;
    private const double ToeK2 = 0.03;
    private const double ToeK3 = (1 + ToeK1) / (1 + ToeK2);

    private static double[] BuildLin()
    {
        var lin = new double[257];
        for (var i = 0; i < 256; i++)
        {
            var c = i / 255.0;
            lin[i] = c <= 0.04045 ? c / 12.92 : Math.Pow((c + 0.055) / 1.055, 2.4);
        }
        lin[256] = lin[255];
        return lin;
    }

    private static double[] BuildCbrt()
    {
        var table = new double[CbrtN + 2];
        for (var i = 0; i <= CbrtN + 1; i++) table[i] = Math.Cbrt((double)i / CbrtN);
        return table;
    }

    private static double LinLut(double x)
    {
        var i = (int)x;
        return Lin[i] + (Lin[i + 1] - Lin[i]) * (x - i);
    }

    private static double CbrtLut(double x)
    {
        var t = x * CbrtN;
        var i = (int)t;
        if (i < CbrtExact) return Math.Cbrt(x);
        return Cbrt[i] + (Cbrt[i + 1] - Cbrt[i]) * (t - i);
    }

    private static double Lightness(double l, double m, double s)
    {
        var lum = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
        var x = ToeK3 * lum - ToeK1;
        return 0.5 * (x + Math.Sqrt(x * x + 4 * ToeK2 * ToeK3 * lum));
    }

    /// <summary>0 when the colours are within the threshold, else 1 (the second pixel brighter) or -1 (darker).</summary>
    private static int ColorDelta(byte[] img1, byte[] img2, int k)
    {
        double r1 = img1[k], g1 = img1[k + 1], b1 = img1[k + 2], a1 = img1[k + 3];
        double r2 = img2[k], g2 = img2[k + 1], b2 = img2[k + 2], a2 = img2[k + 3];
        if (a1 < 255 || a2 < 255)
        {
            // Blend with the checkerboard background (pixelmatch's default), one of 8 colours per pixel.
            var h = unchecked((uint)((k >> 2) * unchecked((int)0x9e3779b1)));
            double rb = 48 + 159 * (h >> 31), gb = 48 + 159 * ((h >> 30) & 1), bb = 48 + 159 * ((h >> 29) & 1);
            r1 = (r1 * a1 + rb * (255 - a1)) / 255; g1 = (g1 * a1 + gb * (255 - a1)) / 255; b1 = (b1 * a1 + bb * (255 - a1)) / 255;
            r2 = (r2 * a2 + rb * (255 - a2)) / 255; g2 = (g2 * a2 + gb * (255 - a2)) / 255; b2 = (b2 * a2 + bb * (255 - a2)) / 255;
        }
        var (l1, m1, s1) = Lms(r1, g1, b1);
        var (l2, m2, s2) = Lms(r2, g2, b2);
        return HyabDelta(Lightness(l1, m1, s1) - Lightness(l2, m2, s2), l1 - l2, m1 - m2, s1 - s2);
    }

    private static (double L, double M, double S) Lms(double r, double g, double b)
    {
        double lr, lg, lb;
        if (r == Math.Floor(r) && g == Math.Floor(g) && b == Math.Floor(b)) { lr = Lin[(int)r]; lg = Lin[(int)g]; lb = Lin[(int)b]; }
        else { lr = LinLut(r); lg = LinLut(g); lb = LinLut(b); }
        return (CbrtLut(0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb),
                CbrtLut(0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb),
                CbrtLut(0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb));
    }

    private static int HyabDelta(double dLr, double dl, double dm, double ds)
    {
        var rest = Threshold - Math.Abs(dLr);
        if (rest >= 0)
        {
            var da = 1.9779984951 * dl - 2.4285922050 * dm + 0.4505937099 * ds;
            var db = 0.0259040371 * dl + 0.7827717662 * dm - 0.8086757660 * ds;
            if (da * da + db * db <= rest * rest) return 0;
        }
        return dLr > 0 ? -1 : 1;
    }

    private static double BrightnessDelta(byte[] img, int m, int r1, int g1, int b1, int a1)
    {
        int r2 = img[m], g2 = img[m + 1], b2 = img[m + 2], a2 = img[m + 3];
        double dr = r1 - r2, dg = g1 - g2, db = b1 - b2;
        double da = a1 - a2;
        if (dr == 0 && dg == 0 && db == 0 && da == 0) return 0;
        if (a1 < 255 || a2 < 255)
        {
            dr = (r1 * a1 - r2 * a2 - 255 * da) / 255;
            dg = (g1 * a1 - g2 * a2 - 255 * da) / 255;
            db = (b1 * a1 - b2 * a2 - 255 * da) / 255;
            var d = dr * 0.29889531 + dg * 0.58662247 + db * 0.11448223;
            return d == 0 && da != 0 ? da / 2 : d;
        }
        return dr * 0.29889531 + dg * 0.58662247 + db * 0.11448223;
    }

    private static void DrawPixel(byte[] output, int pos, byte r, byte g, byte b)
    {
        output[pos] = r; output[pos + 1] = g; output[pos + 2] = b; output[pos + 3] = 255;
    }

    private static void DrawGrayPixel(byte[] output, int i, byte[] img, double alpha)
    {
        var val = 255 + (img[i] * 0.29889531 + img[i + 1] * 0.58662247 + img[i + 2] * 0.11448223 - 255) * alpha * img[i + 3] / 255;
        var gray = (byte)Math.Clamp(val, 0, 255);
        DrawPixel(output, i, gray, gray, gray);
    }
}
