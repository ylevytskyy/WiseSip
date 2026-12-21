using System.Runtime.CompilerServices;
using Windows.Graphics.Imaging;
using Windows.Media.Capture;
using Windows.Media.Capture.Frames;
using Windows.Media.MediaProperties;
using WiseSip;
using WinMemoryBufferReference = Windows.Foundation.IMemoryBufferReference;
using FrameArrived = Windows.Foundation.TypedEventHandler<Windows.Media.Capture.Frames.MediaFrameReader, Windows.Media.Capture.Frames.MediaFrameArrivedEventArgs>;

namespace WiseSip.Windows;

/// <summary>
/// The camera, through a <c>MediaCapture</c> and a <c>MediaFrameReader</c> on its colour source. It picks the format
/// nearest to 640x480, NV12 first; a frame in NV12 or BGRA is pushed as it is, any other is converted to BGRA first.
/// Written from Microsoft's documentation of MediaFrameReader; it has not been compiled or run.
/// </summary>
public sealed class CameraCapture : ICameraDriver
{
    // MF_MT_VIDEO_ROTATION: the degrees counter-clockwise that the content has been turned; turning it clockwise by the
    // same number makes it upright, which is what the Core asks for.
    private static readonly Guid VideoRotation = new("C380465D-2271-428C-9B83-ECEA3B4A85C1");

    private readonly DeviceInput _input;
    private readonly PictureItemCaptured _onFrame;
    private readonly object _gate = new();
    private MediaCapture? _capture;
    private MediaFrameReader? _reader;
    private FrameArrived? _onArrived;

    public CameraCapture(CameraFrameCaptured onFrame)
    {
        ArgumentNullException.ThrowIfNull(onFrame);
        _input = new DeviceInput();
        _onFrame = (_, format, width, height, plane0, stride0, plane1, stride1, rotation) =>
            onFrame(format, width, height, plane0, stride0, plane1, stride1, rotation);
    }

    /// <summary>Marks each picture with the run that its reader was started for.</summary>
    internal CameraCapture(DeviceInput input, PictureItemCaptured onFrame)
    {
        _input = input;
        _onFrame = onFrame;
    }

    public async Task StartAsync(CancellationToken cancellationToken = default)
    {
        long run = _input.Run; // a callback of this reader is of this run, however late it comes
        Stop();
        MediaCapture? capture = null;
        MediaFrameReader? reader = null;
        FrameArrived? onArrived = null;
        try
        {
            IReadOnlyList<MediaFrameSourceGroup> groups = await MediaFrameSourceGroup.FindAllAsync();
            MediaFrameSourceGroup? group = null;
            MediaFrameSourceInfo? info = null;
            foreach (MediaFrameSourceGroup candidate in groups)
            {
                foreach (MediaFrameSourceInfo source in candidate.SourceInfos)
                {
                    if (source.SourceKind == MediaFrameSourceKind.Color
                        && (source.MediaStreamType == MediaStreamType.VideoPreview || source.MediaStreamType == MediaStreamType.VideoRecord))
                    {
                        group = candidate;
                        info = source;
                        break;
                    }
                }
                if (info is not null) break;
            }
            if (group is null || info is null) throw new IOException("No camera was found.");

            capture = new MediaCapture();
            await capture.InitializeAsync(new MediaCaptureInitializationSettings
            {
                SourceGroup = group,
                SharingMode = MediaCaptureSharingMode.ExclusiveControl,
                StreamingCaptureMode = StreamingCaptureMode.Video,
                MemoryPreference = MediaCaptureMemoryPreference.Cpu,
            });
            cancellationToken.ThrowIfCancellationRequested();

            MediaFrameSource frameSource = capture.FrameSources[info.Id];
            MediaFrameFormat? best = null;
            long bestScore = long.MaxValue;
            foreach (MediaFrameFormat format in frameSource.SupportedFormats)
            {
                if (format.VideoFormat is null) continue;
                long distance = Math.Abs((long)format.VideoFormat.Width - 640) + Math.Abs((long)format.VideoFormat.Height - 480);
                bool nv12 = string.Equals(format.Subtype, MediaEncodingSubtypes.Nv12, StringComparison.OrdinalIgnoreCase);
                long score = distance * 2 + (nv12 ? 0 : 1);
                if (score < bestScore)
                {
                    best = format;
                    bestScore = score;
                }
            }
            if (best is not null) await frameSource.SetFormatAsync(best);

            int rotation = 0;
            if (frameSource.CurrentFormat.Properties.TryGetValue(VideoRotation, out object? stored) && stored is uint degrees)
            {
                rotation = (int)(degrees % 360);
            }

            reader = await capture.CreateFrameReaderAsync(frameSource);
            var busy = new StrongBox<int>(); // of this reader: one that stalls does not keep the next reader's pictures back
            onArrived = (sender, _) => OnFrameArrived(sender, run, rotation, busy);
            reader.FrameArrived += onArrived;
            lock (_gate)
            {
                _capture = capture;
                _reader = reader;
                _onArrived = onArrived;
            }
            MediaFrameReaderStartStatus status = await reader.StartAsync();
            if (status != MediaFrameReaderStartStatus.Success)
            {
                throw new IOException($"The camera did not start: {status}.");
            }
        }
        catch
        {
            if (reader is not null && onArrived is not null) reader.FrameArrived -= onArrived;
            reader?.Dispose();
            capture?.Dispose();
            lock (_gate)
            {
                _reader = null;
                _capture = null;
                _onArrived = null;
            }
            throw;
        }
    }

    public void Stop()
    {
        MediaFrameReader? reader;
        MediaCapture? capture;
        FrameArrived? onArrived;
        lock (_gate)
        {
            onArrived = _onArrived;
            _onArrived = null;
            reader = _reader;
            capture = _capture;
            _reader = null;
            _capture = null;
        }
        if (reader is not null)
        {
            if (onArrived is not null) reader.FrameArrived -= onArrived;
            reader.StopAsync().AsTask().GetAwaiter().GetResult();
            reader.Dispose();
        }
        capture?.Dispose();
    }

    private unsafe void OnFrameArrived(MediaFrameReader sender, long run, int rotation, StrongBox<int> busy)
    {
        DeviceInput.Item item = _input.Take(run); // first of all: what comes next may stall
        // One picture at a time: a frame that arrives while the last is pushed is dropped (the newest wins at the Core).
        if (Interlocked.Exchange(ref busy.Value, 1) != 0) return;
        try
        {
            using MediaFrameReference? reference = sender.TryAcquireLatestFrame();
            SoftwareBitmap? bitmap = reference?.VideoMediaFrame?.SoftwareBitmap;
            if (bitmap is null) return;
            SoftwareBitmap? converted = null;
            try
            {
                if (bitmap.BitmapPixelFormat != BitmapPixelFormat.Nv12 && bitmap.BitmapPixelFormat != BitmapPixelFormat.Bgra8)
                {
                    converted = SoftwareBitmap.Convert(bitmap, BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied);
                    bitmap = converted;
                }
                using BitmapBuffer buffer = bitmap.LockBuffer(BitmapBufferAccessMode.Read);
                using WinMemoryBufferReference memory = buffer.CreateReference();
                ((IMemoryBufferByteAccess)memory).GetBuffer(out byte* bytes, out uint capacity);
                BitmapPlaneDescription y = buffer.GetPlaneDescription(0);
                ReadOnlySpan<byte> plane0 = Plane(bytes, capacity, y);
                if (bitmap.BitmapPixelFormat == BitmapPixelFormat.Nv12)
                {
                    BitmapPlaneDescription uv = buffer.GetPlaneDescription(1);
                    _onFrame(item, PixelFormat.Nv12, bitmap.PixelWidth, bitmap.PixelHeight, plane0, y.Stride, Plane(bytes, capacity, uv), uv.Stride, rotation);
                }
                else
                {
                    _onFrame(item, PixelFormat.Bgra, bitmap.PixelWidth, bitmap.PixelHeight, plane0, y.Stride, default, 0, rotation);
                }
            }
            finally
            {
                converted?.Dispose();
            }
        }
        catch (PhoneException)
        {
            // The Core refused this picture (the camera is switched off, or the phone has stopped): the next one is tried.
        }
        finally
        {
            Volatile.Write(ref busy.Value, 0);
        }
    }

    private static unsafe ReadOnlySpan<byte> Plane(byte* bytes, uint capacity, BitmapPlaneDescription plane)
    {
        long start = plane.StartIndex;
        long length = Math.Min((long)plane.Stride * plane.Height, capacity - start);
        return new ReadOnlySpan<byte>(bytes + start, (int)Math.Max(length, 0));
    }
}
