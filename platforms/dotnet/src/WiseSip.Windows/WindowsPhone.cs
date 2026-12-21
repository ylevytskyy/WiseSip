using WiseSip;

namespace WiseSip.Windows;

/// <summary>Makes phones whose microphone, speaker and camera are those of this Windows machine.</summary>
public static class WindowsPhone
{
#if WINDOWS
    /// <summary>
    /// Starts a phone like <see cref="Phone(Account, MediaOptions)"/>. With <see cref="MediaOptions.Automatic"/> the
    /// microphone and the speaker run while a call is active and the camera while it has video and
    /// <see cref="Phone.IsCameraEnabled"/> holds; with <see cref="MediaOptions.Synthetic"/> the speaker only; with
    /// <see cref="MediaOptions.Custom"/> nothing (the app pushes). The devices begin to close when the Core tells
    /// the end of the call, and as <see cref="Phone.StopAsync"/> is called, before the Core is asked to stop. From then on nothing is taken from them,
    /// and neither waits for them to close. They do not need the <see cref="SynchronizationContext"/> that the phone was made on: they
    /// close, also at a switch of <see cref="Phone.IsCameraEnabled"/>, when that context has ended, throws, drops posts or blocks. The
    /// notices for the app (<see cref="Phone.PropertyChanged"/>) still go there. A device opens when the phone has applied the
    /// answer: a context that blocks in an earlier notice, or a handler that does on a phone without one, holds that up.
    /// </summary>
    public static Phone Create(Account account, MediaOptions media = MediaOptions.Automatic)
    {
        ArgumentNullException.ThrowIfNull(account);
        if (media == MediaOptions.Custom) return new Phone(account, MediaOptions.Custom);

        // Automatic means the app's own devices here: the Core is told Custom, as the Phone itself has none.
        var phone = new Phone(account, media == MediaOptions.Synthetic ? MediaOptions.Synthetic : MediaOptions.Custom);
        Run(phone, media, static (input, captured) => new AudioIo(input, captured), static (input, captured) => new CameraCapture(input, captured));
        return phone;
    }
#endif

    /// <summary>
    /// Runs the devices that the two make for <paramref name="phone"/>; it names no Windows type, so it is tested with fake drivers. What
    /// one run of a device gives never goes to a later run: the check and the push are one step, as in <see cref="BridgeMedia"/>.
    /// </summary>
    internal static MediaController Run(Phone phone, MediaOptions media,
        Func<DeviceInput, AudioItemCaptured, IAudioDriver> audio, Func<DeviceInput, PictureItemCaptured, ICameraDriver> camera)
    {
        DeviceInput microphoneInput = new(), cameraInput = new();
        IAudioDriver audioDriver = audio(microphoneInput, (item, samples, rate, channels) =>
        {
            lock (microphoneInput.Gate)
            {
                if (microphoneInput.IsCurrent(item)) phone.PushAudio(samples, rate, channels);
            }
        });
        ICameraDriver cameraDriver = camera(cameraInput, (item, format, width, height, plane0, stride0, plane1, stride1, rotation) =>
        {
            lock (cameraInput.Gate)
            {
                if (cameraInput.IsCurrent(item)) phone.PushVideo(format, width, height, plane0, stride0, plane1, stride1, default, 0, rotation);
            }
        });
        var controller = new MediaController(media, audioDriver, cameraDriver, microphoneInput, cameraInput);
        _ = new Binding(phone, controller, audioDriver);
        return controller;
    }

    // Follows the phone and its active call, and keeps the devices as the controller's policy wants them. The phone
    // holds this through its MediaChanged subscription, which needs no context, so it lives as long as the phone does.
    private sealed class Binding
    {
        private readonly Phone _phone;
        private readonly MediaController _controller;
        private readonly IAudioDriver _audio;
        private readonly object _gate = new();
        private CancellationTokenSource? _speaker;
        private Call? _pumped;

        public Binding(Phone phone, MediaController controller, IAudioDriver audio)
        {
            _phone = phone;
            _controller = controller;
            _audio = audio;
            phone.MediaChanged += Refresh;
            Refresh();
        }

        private void Refresh()
        {
            lock (_gate)
            {
                Call? live = _phone.Calls.LastOrDefault(_phone.IsLive); // not ActiveCall, whose end may have been seen and not applied
                _controller.Update(live?.Id, live is { HasVideo: true }, _phone.IsCameraEnabled);
                PumpSpeaker(live);
            }
        }

        // The audio of the live call goes to the speaker, from the moment the call is active to its end.
        private void PumpSpeaker(Call? live)
        {
            if (ReferenceEquals(live, _pumped)) return;
            _speaker?.Cancel();
            _speaker = null;
            _pumped = live;
            if (live is null) return;
            var cts = new CancellationTokenSource();
            _speaker = cts;
            _ = Task.Run(async () =>
            {
                try
                {
                    await foreach (AudioFrame frame in live.AudioFrames.WithCancellation(cts.Token).ConfigureAwait(false))
                    {
                        _audio.Play(frame.Samples, frame.SampleRate);
                    }
                }
                catch (OperationCanceledException)
                {
                }
            });
        }
    }
}
