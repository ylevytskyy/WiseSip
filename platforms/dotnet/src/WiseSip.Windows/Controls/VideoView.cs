using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Graphics.Imaging;

namespace WiseSip.Windows;

/// <summary>
/// Shows the newest picture of a call's video. Set <see cref="Call"/>; the view reads <see cref="Call.VideoFrames"/> on the
/// UI thread, copies each frame as BGRA into a <see cref="SoftwareBitmap"/> and gives it to a <see cref="SoftwareBitmapSource"/>.
/// Written from the documentation of SoftwareBitmapSource and never compiled or run.
/// </summary>
public sealed partial class VideoView : UserControl
{
    public static readonly DependencyProperty CallProperty = DependencyProperty.Register(
        nameof(Call), typeof(Call), typeof(VideoView), new PropertyMetadata(null, (d, _) => ((VideoView)d).Restart()));

    private readonly SoftwareBitmapSource _source = new();
    private CancellationTokenSource? _cancel;

    public VideoView()
    {
        Content = new Image { Source = _source, Stretch = Stretch.UniformToFill };
        Unloaded += (_, _) => Stop();
        Loaded += (_, _) => Restart();
    }

    public Call? Call
    {
        get => (Call?)GetValue(CallProperty);
        set => SetValue(CallProperty, value);
    }

    private void Stop()
    {
        _cancel?.Cancel();
        _cancel = null;
    }

    private void Restart()
    {
        Stop();
        if (Call is not { } call || !IsLoaded) return;
        _cancel = new CancellationTokenSource();
        _ = Pump(call, _cancel.Token);
    }

    private async Task Pump(Call call, CancellationToken cancel)
    {
        try
        {
            await foreach (VideoFrame frame in call.VideoFrames.WithCancellation(cancel))
            {
                using (frame) // the reader disposes each frame it takes
                {
                    int stride = frame.Width * 4;
                    byte[] pixels = new byte[stride * frame.Height];
                    frame.CopyTo(pixels, PixelFormat.Bgra, stride);
                    using SoftwareBitmap bitmap = SoftwareBitmap.CreateCopyFromBuffer(
                        pixels.AsBuffer(), BitmapPixelFormat.Bgra8, frame.Width, frame.Height, BitmapAlphaMode.Premultiplied);
                    await _source.SetBitmapAsync(bitmap); // continues on the UI thread
                }
            }
        }
        catch (OperationCanceledException)
        {
        }
    }
}
