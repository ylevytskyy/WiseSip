using WiseSip;

namespace WiseSip.Windows;

/// <summary>
/// Starts and stops the devices of one phone as its call changes: the policy of the Swift SDK's MediaController, over
/// <see cref="IAudioDriver"/> and <see cref="ICameraDriver"/>, with no Windows type in it.
/// <see cref="MediaOptions.Automatic"/>: the microphone and the speaker while a call is active, the camera while that
/// call has video and the camera is enabled. <see cref="MediaOptions.Synthetic"/>: the speaker only (the Core makes
/// the tone and the pictures). <see cref="MediaOptions.Custom"/>: nothing. A refused microphone leaves the call up
/// (the speaker still plays); a camera that will not start sends nothing. Starting a device is asynchronous (it may ask
/// the user), so each device has a runner that settles a start that ends after its call has. A close is asynchronous too:
/// it runs on a thread of its own, so a driver that is slow, hangs or throws holds up nothing but the next start of its device.
/// A start that hangs does the same: later calls are without that device until it returns. If its call is over by then, the device
/// closes, and opens again if another call needs it.
/// </summary>
public sealed class MediaController
{
    private readonly Runner? _audio;
    private readonly Runner? _camera;

    public MediaController(MediaOptions mode, IAudioDriver audio, ICameraDriver camera)
        : this(mode, audio, camera, new DeviceInput(), new DeviceInput())
    {
    }

    /// <summary>With the inputs whose runs it begins and ends. That of a device that it does not run has one run for good.</summary>
    internal MediaController(MediaOptions mode, IAudioDriver audio, ICameraDriver camera, DeviceInput microphoneInput, DeviceInput cameraInput)
    {
        ArgumentNullException.ThrowIfNull(audio);
        ArgumentNullException.ThrowIfNull(camera);
        if (mode == MediaOptions.Custom)
        {
            lock (microphoneInput.Gate) microphoneInput.Begin();
            return;
        }
        bool microphone = mode == MediaOptions.Automatic;
        _audio = new Runner(
            "audio",
            async () =>
            {
                try
                {
                    await audio.StartAsync(microphone).ConfigureAwait(false);
                    return true;
                }
                catch (MicrophoneAccessDeniedException)
                {
                    // Silence goes out; the remote is still heard.
                    try
                    {
                        await audio.StartAsync(false).ConfigureAwait(false);
                        return true;
                    }
                    catch (Exception ex)
                    {
                        Failed("audio", ex);
                        return false;
                    }
                }
                catch (Exception ex)
                {
                    Failed("audio", ex);
                    return false;
                }
            },
            audio.Stop,
            Failed,
            microphoneInput);
        if (mode != MediaOptions.Automatic) return;
        _camera = new Runner(
            "camera",
            async () =>
            {
                try
                {
                    await camera.StartAsync().ConfigureAwait(false);
                    return true;
                }
                catch (Exception ex)
                {
                    Failed("camera", ex);
                    return false;
                }
            },
            camera.Stop,
            Failed,
            cameraInput);
    }

    /// <summary>
    /// A device did not start, or threw as it closed: its name and why. The call is not touched. A failed close is not tried again
    /// (the drivers have let go of the device by then), so that device may stay open until the process ends. A close or a start
    /// that hangs is not told. A handler holds up nothing but that device's next start.
    /// </summary>
    public event Action<string, Exception>? DeviceFailed;

    private void Failed(string device, Exception error)
    {
        try
        {
            DeviceFailed?.Invoke(device, error);
        }
        catch (Exception handlerError)
        {
            // The app's handler threw: that must not fault the task chain of the runner, or no device would start again.
            System.Diagnostics.Trace.TraceError($"WiseSip: the DeviceFailed handler threw for {device}: {handlerError}");
        }
    }

    /// <param name="liveCall">The id of the call that is active, if any.</param>
    /// <param name="video">That call has video.</param>
    /// <param name="cameraEnabled">The phone's <c>IsCameraEnabled</c>.</param>
    public void Update(ulong? liveCall, bool video, bool cameraEnabled)
    {
        bool live = liveCall.HasValue;
        _audio?.Want(live);
        _camera?.Want(live && video && cameraEnabled);
    }

    /// <summary>Begins to close both devices and waits for neither (see <see cref="IdleAsync"/>).</summary>
    public void StopAll() => Update(null, false, false);

    /// <summary>Completes when every start and close that was begun has returned and been settled (for the tests and for a clean exit); never while a driver hangs.</summary>
    public Task IdleAsync() => Task.WhenAll(_audio?.IdleAsync() ?? Task.CompletedTask, _camera?.IdleAsync() ?? Task.CompletedTask);

    /// <summary>
    /// One device. Its starts and closes run one after another, off the caller's thread: a start waits for the close before it, and
    /// does nothing when the device is no longer wanted by then. A start that returns after the device was no longer wanted
    /// is closed, a close before the start has returned is left to it.
    /// </summary>
    private sealed class Runner
    {
        private readonly string _name;
        private readonly Func<Task<bool>> _start;
        private readonly Action _stop;
        private readonly Action<string, Exception> _failed;
        private readonly object _gate = new();
        private bool _wanted;
        private bool _running;
        private readonly DeviceInput _input; // its run lasts from the start for a call until the device is no longer wanted
        private int _epoch;
        private Task _previous = Task.CompletedTask;

        public Runner(string name, Func<Task<bool>> start, Action stop, Action<string, Exception> failed, DeviceInput input)
        {
            _input = input;
            _name = name;
            _start = start;
            _stop = stop;
            _failed = failed;
        }

        public Task IdleAsync()
        {
            lock (_gate) return _previous;
        }

        public void Want(bool next)
        {
            // Nothing of the driver runs under the gate. A start that a quick Want(true) begins comes after this close, so the
            // close never reaches the graph that start makes.
            lock (_gate)
            {
                if (next == _wanted) return;
                _wanted = next;
                _epoch++;
                if (next)
                {
                    Launch();
                    return;
                }
                _input.End(); // without its gate: an item that is being pushed holds up no end
                if (_running)
                {
                    _running = false;
                    _previous = CloseAfterAsync(_previous); // what is before it has run: it begins now
                }
            }
        }

        // Called with the gate held. The starts run one after another, so a device never starts twice at once.
        private void Launch()
        {
            int mine = _epoch;
            Task before = _previous;
            _previous = Task.Run(async () =>
            {
                await before.ConfigureAwait(false);
                lock (_input.Gate) // first, as Want waits for _gate: only this start waits for an item that is being pushed
                {
                    lock (_gate)
                    {
                        if (_epoch != mine) return; // not wanted any more, after a close that took long
                        _input.Begin();
                    }
                }
                bool started = await _start().ConfigureAwait(false);
                bool keep;
                lock (_gate)
                {
                    keep = _epoch == mine;
                    if (keep) _running = started;
                    if (keep && !started) _input.End();
                }
                if (started && !keep) await CloseAsync().ConfigureAwait(false);
            });
        }

        private async Task CloseAfterAsync(Task before)
        {
            await before.ConfigureAwait(false);
            await CloseAsync().ConfigureAwait(false);
        }

        // On a thread of its own: the driver may never return, and the pool may be busy.
        private Task CloseAsync() =>
            Task.Factory.StartNew(Close, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);

        private void Close()
        {
            try
            {
                _stop();
            }
            catch (Exception ex)
            {
                _failed(_name, ex);
            }
        }
    }
}
