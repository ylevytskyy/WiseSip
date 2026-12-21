using WiseSip.Native;

namespace WiseSip
{
    /// <summary>A pixel layout, with the numbers of the C ABI's WS_PIXEL_*.</summary>
    public enum PixelFormat
    {
        /// <summary>Planes Y, U, V.</summary>
        I420 = 1,
        /// <summary>Planes Y, then interleaved UV.</summary>
        Nv12 = 2,
        /// <summary>Planes Y, then interleaved VU.</summary>
        Nv21 = 3,
        /// <summary>One plane, 4 bytes a pixel: B, G, R, A.</summary>
        Bgra = 4,
        /// <summary>One plane, 4 bytes a pixel: R, G, B, A.</summary>
        Rgba = 5,
    }

    /// <summary>
    /// One decoded picture of a call (640x480), a copy that the receiver owns: <see cref="Dispose"/> it when done. A frame
    /// that is dropped without being disposed is released by its finalizer, which is late and not to be relied on.
    /// </summary>
    public sealed class VideoFrame : IDisposable
    {
        private static long s_outstanding;
        private readonly object _gate = new();
        private nint _frame;

        /// <summary>How many frames are alive, not disposed and not finalized (for the tests).</summary>
        internal static long Outstanding => Interlocked.Read(ref s_outstanding);

        /// <summary>Takes over <paramref name="retained"/>, a frame the caller owns (from <c>ws_frame_retain</c>).</summary>
        internal VideoFrame(nint retained, int width, int height)
        {
            _frame = retained;
            Width = width;
            Height = height;
            Interlocked.Increment(ref s_outstanding);
        }

        ~VideoFrame() => Release();

        public int Width { get; }

        public int Height { get; }

        /// <summary>
        /// Writes the picture into <paramref name="destination"/> as <paramref name="format"/> (<see cref="PixelFormat.Bgra"/>,
        /// <see cref="PixelFormat.Rgba"/>, <see cref="PixelFormat.Nv12"/> or <see cref="PixelFormat.I420"/>; alpha is 255).
        /// <paramref name="stride"/> is the bytes of a row (of the luma plane for the planar formats: NV12 holds its UV rows
        /// after the Y rows, I420 its U and V rows after them with half the stride).
        /// </summary>
        /// <exception cref="ObjectDisposedException">The frame has been disposed.</exception>
        /// <exception cref="ArgumentException">The destination or the stride is too small for the format.</exception>
        /// <exception cref="ArgumentOutOfRangeException">The format is not one the copy writes.</exception>
        public unsafe void CopyTo(Span<byte> destination, PixelFormat format, int stride)
        {
            if (stride <= 0) throw new ArgumentOutOfRangeException(nameof(stride), stride, "The stride is the bytes of a row.");
            int status;
            lock (_gate)
            {
                ObjectDisposedException.ThrowIf(_frame == 0, this);
                fixed (byte* p = destination)
                {
                    status = NativeMethods.ws_frame_copy(_frame, (int)format, p, (nuint)destination.Length, (nuint)stride);
                }
            }
            switch (status)
            {
                case NativeConstants.WS_OK:
                    return;
                case NativeConstants.WS_ERR_UNSUPPORTED:
                    throw new ArgumentOutOfRangeException(nameof(format), format, "The copy writes Bgra, Rgba, Nv12 and I420.");
                case NativeConstants.WS_ERR_INVALID_ARGUMENT:
                    throw new ArgumentException($"The destination ({destination.Length} bytes) or the stride ({stride}) is too small for {format} at {Width}x{Height}.");
                default:
                    throw new WiseSipException(NativeMethods.StatusText(status));
            }
        }

        public void Dispose()
        {
            Release();
            GC.SuppressFinalize(this);
        }

        private void Release()
        {
            lock (_gate)
            {
                if (_frame == 0) return;
                NativeMethods.ws_frame_release(_frame);
                _frame = 0;
            }
            Interlocked.Decrement(ref s_outstanding);
        }
    }
}
