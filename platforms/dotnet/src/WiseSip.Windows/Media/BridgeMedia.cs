using WiseSip;

namespace WiseSip.Windows;

/// <summary>
/// One audio device and one camera for every account of an <see cref="Accounts"/>: the policy of <see cref="MediaController"/>
/// over all the phones at once. The driver starts when the first call of any account becomes active and stops when the last call
/// of every account is over, so a second call (or a call taking the focus) never restarts it. The microphone goes to
/// <see cref="Accounts.PushAudio"/> (the owner of the driver calls <see cref="OnMicrophone"/> from the driver's capture
/// callback) and <see cref="Accounts.Speaker"/> goes to <see cref="IAudioDriver.Play"/>. It names no Windows type.
/// The camera runs exactly while some account has an active call with video and its phone has <see cref="Phone.IsCameraEnabled"/>:
/// switching the last one off stops the device, and switching one on starts it again. Its pictures (the owner calls
/// <see cref="OnPicture"/> from the camera's callback) go to every such call.
/// <see cref="MediaOptions.Automatic"/>: microphone, speaker and camera. <see cref="MediaOptions.Synthetic"/>: the speaker only
/// (the Core makes the tone and the pictures). <see cref="MediaOptions.Custom"/>: nothing. A refused microphone leaves the speaker running.
/// A removed account leaves what the devices need as its removal begins, and <see cref="Accounts.StopAsync"/> closes them for good.
/// From that moment nothing more is taken from a device that no call needs, also when its driver goes on (a buffer or picture that was
/// on its way to the Core still arrives). Its close begins then, each device on a thread of its own, before a phone is asked to
/// stop; no phone, stop or removal waits for it, so they may return before it has closed. A device that hangs, as it closes or
/// as it starts, holds up only its own next start: until it returns, later calls are without that device, and nothing is taken from it for
/// them. When a start returns after its call is over, the device closes, and opens again if a call needs it by then. Nothing
/// is taken from a device whose start failed.
/// A buffer or picture of one run of its device never goes to a later run, however long its callback stalls: its check and its push
/// are one step under a lock of its device, and a new run begins only under it. Only that next run waits for one that is being
/// pushed: no command takes the lock, and none drops what is in hand for another call. (The Core's stop of a phone waits for what is being
/// pushed to that phone, and the Bridge's stop for the microphone.) One in hand at a command may still go out in the same call. It may also
/// go out in another call, when calls overlap or follow each other: the device runs on from one to the other, or
/// the second is dialled or answered before the push of it is over. The Core goes by the time of the push. No <see cref="DeviceFailed"/> is told because of a stop or removal, only when a driver throws.
/// </summary>
public sealed class BridgeMedia
{
    private readonly Accounts _accounts;
    private readonly MediaController _controller;
    private readonly IAudioDriver _audio;
    private readonly object _gate = new();
    private readonly bool _pictures;
    private readonly DeviceInput _microphone;
    private readonly DeviceInput _camera;
    private volatile bool _done;

    /// <param name="audio">The microphone and speaker.</param>
    /// <param name="accounts">The accounts whose calls are followed.</param>
    /// <param name="media">Which devices run; the accounts themselves are made with the same, or with Custom for Automatic.</param>
    /// <param name="camera">The camera of <see cref="MediaOptions.Automatic"/>; null: the calls send no pictures of a device.</param>
    public BridgeMedia(IAudioDriver audio, Accounts accounts, MediaOptions media = MediaOptions.Automatic, ICameraDriver? camera = null)
        : this(audio, accounts, media, camera, new DeviceInput(), new DeviceInput())
    {
    }

    /// <summary>With the inputs that the drivers mark their items with.</summary>
    internal BridgeMedia(IAudioDriver audio, Accounts accounts, MediaOptions media, ICameraDriver? camera, DeviceInput microphoneInput, DeviceInput cameraInput)
    {
        ArgumentNullException.ThrowIfNull(audio);
        ArgumentNullException.ThrowIfNull(accounts);
        _audio = audio;
        _accounts = accounts;
        _microphone = microphoneInput;
        _camera = cameraInput;
        _controller = new MediaController(media, audio, camera ?? new NoCamera(), microphoneInput, cameraInput);
        _pictures = media == MediaOptions.Automatic;
        _controller.DeviceFailed += (device, error) => DeviceFailed?.Invoke(device, error);
        _accounts.CallsChanged += Refresh; // a call or the camera switch of any phone changed, or a phone came or went: no timer, no subscription to a phone or a call
        Refresh();
        _ = Task.Run(PumpSpeakerAsync);
    }

    /// <summary>
    /// "audio" or "camera": the device did not start, or its driver threw as it closed (it is not tried again, so it may stay open until
    /// the process ends); a close or a start that hangs is not told. "microphone": the Core refused a buffer that a call needed. "speaker": the
    /// driver threw as it played. With the reason; the calls are not touched. It is raised on the thread where it happened, the devices' at the same
    /// time too. No phone waits for a handler, also not for one that waits for <see cref="Accounts.StopAsync"/>.
    /// </summary>
    public event Action<string, Exception>? DeviceFailed;

    /// <summary>A captured microphone buffer (signed 16-bit, interleaved): it goes to <see cref="Accounts.PushAudio"/> while an active call needs the microphone, else it is dropped. It is of the run of the moment of this call: make it as the device's callback begins. Safe from any thread.</summary>
    public void OnMicrophone(ReadOnlySpan<short> samples, int sampleRate, int channels) =>
        OnMicrophone(_microphone.Take(), samples, sampleRate, channels);

    internal void OnMicrophone(DeviceInput.Item item, ReadOnlySpan<short> samples, int sampleRate, int channels)
    {
        PhoneException? refused = null;
        lock (_microphone.Gate)
        {
            if (!TakesMicrophone(item)) return;
            try
            {
                _accounts.PushAudio(samples, sampleRate, channels);
            }
            catch (PhoneException) when (!TakesMicrophone(item))
            {
                // A last buffer, as a stop, a removal or the end of the last call began: no device has failed.
            }
            catch (PhoneException ex)
            {
                refused = ex;
            }
        }
        if (refused is not null) DeviceFailed?.Invoke("microphone", refused); // not under the gate: the app's code runs
    }

    /// <summary>
    /// A captured picture, as <see cref="Phone.PushVideo(PixelFormat, int, int, ReadOnlySpan{byte}, int, ReadOnlySpan{byte}, int, ReadOnlySpan{byte}, int, int)"/>
    /// takes it (one or two planes): it goes to every active call with video whose phone has its camera on. It is
    /// of the run of the moment of this call, as a buffer of <see cref="OnMicrophone(ReadOnlySpan{short}, int, int)"/> is. Safe from any thread.
    /// </summary>
    public void OnPicture(
        PixelFormat format, int width, int height, ReadOnlySpan<byte> plane0, int stride0, ReadOnlySpan<byte> plane1, int stride1, int rotation) =>
        OnPicture(_camera.Take(), format, width, height, plane0, stride0, plane1, stride1, rotation);

    internal void OnPicture(DeviceInput.Item item,
        PixelFormat format, int width, int height, ReadOnlySpan<byte> plane0, int stride0, ReadOnlySpan<byte> plane1, int stride1, int rotation)
    {
        if (!_pictures) return;
        foreach (Phone phone in _accounts.Phones)
        {
            lock (_camera.Gate) // for one phone at a time, and checked again for each
            {
                if (_done || _accounts.IsStopping || !_camera.IsCurrent(item)) return;
                if (!SendsPictures(phone) || !_accounts.Phones.Contains(phone)) continue; // removed since the loop began
                try
                {
                    phone.PushVideo(format, width, height, plane0, stride0, plane1, stride1, default, 0, rotation);
                }
                catch (PhoneException)
                {
                    // This phone took no picture (its camera was switched off or it stopped meanwhile): the others get it, and the next is tried.
                }
            }
        }
    }

    /// <summary>Completes when every start and close of the drivers that was begun has returned and been settled (for the tests and for a clean exit); never while a driver hangs.</summary>
    public Task IdleAsync() => _controller.IdleAsync();

    /// <summary>Begins to close the devices, for good, and waits for neither; nothing more is taken from them.</summary>
    public void StopAll()
    {
        _done = true;
        _accounts.CallsChanged -= Refresh;
        lock (_gate) _controller.StopAll(); // a Refresh that has begun ends first, so it does not start a device after this
    }

    // Read for each buffer, not told by Refresh: it holds from the moment a stop or a removal begins.
    private bool TakesMicrophone(DeviceInput.Item item) =>
        !_done && !_accounts.IsStopping && _microphone.IsCurrent(item) && _accounts.Phones.Any(IsLive);

    private static bool IsLive(Phone phone) => phone.Calls.Any(phone.IsLive);

    private static bool SendsPictures(Phone phone) =>
        phone.IsCameraEnabled && phone.Calls.LastOrDefault(phone.IsLive) is { HasVideo: true }; // not ActiveCall, whose end may have been seen and not applied

    // Tells the controller whether any call of any account is active, and whether any call sends pictures; none is, once the accounts stop.
    private void Refresh()
    {
        lock (_gate)
        {
            if (_done) return;
            IReadOnlyList<Phone> phones = _accounts.IsStopping ? Array.Empty<Phone>() : _accounts.Phones;
            bool live = phones.Any(IsLive);
            _controller.Update(live ? 1UL : null, phones.Any(SendsPictures), true);
        }
    }

    private async Task PumpSpeakerAsync()
    {
        try
        {
            await foreach (AudioFrame frame in _accounts.Speaker.ConfigureAwait(false))
            {
                _audio.Play(frame.Samples, frame.SampleRate);
            }
        }
        catch (Exception ex)
        {
            DeviceFailed?.Invoke("speaker", ex);
        }
        finally
        {
            StopAll();
        }
    }

    private sealed class NoCamera : ICameraDriver
    {
        public Task StartAsync(CancellationToken cancellationToken = default) => Task.CompletedTask;

        public void Stop()
        {
        }
    }
}
