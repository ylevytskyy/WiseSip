namespace WiseSip.Windows;

/// <summary>The microphone refused: the user or the system denied access to it.</summary>
public sealed class MicrophoneAccessDeniedException : Exception
{
    public MicrophoneAccessDeniedException() : base("Access to the microphone was denied.")
    {
    }
}

/// <summary>The speaker and the microphone of one phone. This interface names no Windows type: the policy that runs it is tested without Windows.</summary>
public interface IAudioDriver
{
    /// <summary>Starts the speaker, and the microphone when <paramref name="microphone"/> is true.</summary>
    /// <exception cref="MicrophoneAccessDeniedException">The microphone was asked for and refused.</exception>
    Task StartAsync(bool microphone, CancellationToken cancellationToken = default);

    /// <summary>Stops the devices; safe to call when they run no more.</summary>
    void Stop();

    /// <summary>Plays signed 16-bit mono samples that arrived from the call; dropped while the speaker does not run.</summary>
    void Play(ReadOnlyMemory<short> samples, int sampleRate);
}

/// <summary>The camera of one phone. Its pictures go where its owner made it send them.</summary>
public interface ICameraDriver
{
    Task StartAsync(CancellationToken cancellationToken = default);

    /// <summary>Stops the camera; safe to call when it runs no more.</summary>
    void Stop();
}

/// <summary>Where captured microphone audio goes: signed 16-bit, interleaved, at the rate and channel count of the audio graph.</summary>
public delegate void AudioCaptured(ReadOnlySpan<short> samples, int sampleRate, int channels);

/// <summary>Where the camera's pictures go: one or two planes of <paramref name="format"/> with their strides, and the degrees clockwise that turn them upright.</summary>
public delegate void CameraFrameCaptured(
    PixelFormat format, int width, int height, ReadOnlySpan<byte> plane0, int stride0, ReadOnlySpan<byte> plane1, int stride1, int rotation);

/// <summary><see cref="AudioCaptured"/> of a driver that marks each buffer as its callback begins.</summary>
internal delegate void AudioItemCaptured(DeviceInput.Item item, ReadOnlySpan<short> samples, int sampleRate, int channels);

/// <summary><see cref="CameraFrameCaptured"/> of a driver that marks each picture as its callback begins.</summary>
internal delegate void PictureItemCaptured(DeviceInput.Item item,
    PixelFormat format, int width, int height, ReadOnlySpan<byte> plane0, int stride0, ReadOnlySpan<byte> plane1, int stride1, int rotation);
