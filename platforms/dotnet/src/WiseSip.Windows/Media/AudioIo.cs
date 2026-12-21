using System.Runtime.InteropServices;
using Windows.Media.Audio;
using Windows.Media.Capture;
using Windows.Media.MediaProperties;
using Windows.Media.Render;
using WinAudioFrame = Windows.Media.AudioFrame;
using WinAudioBufferAccessMode = Windows.Media.AudioBufferAccessMode;
using WinAudioBuffer = Windows.Media.AudioBuffer;
using WinMemoryBufferReference = Windows.Foundation.IMemoryBufferReference;
using QuantumStarted = Windows.Foundation.TypedEventHandler<Windows.Media.Audio.AudioGraph, object>;

namespace WiseSip.Windows;

/// <summary>
/// The microphone and the speaker, through one AudioGraph of the communications category. The microphone is a device
/// input node into a frame output node (read at each quantum and pushed at the graph's rate); the speaker is a frame
/// input node (fed at <see cref="PlaybackRate"/>, as the calls' audio comes) into the device output node.
/// Written from Microsoft's documentation of Windows.Media.Audio; it has not been compiled or run (no Windows
/// machine in reach when it was written).
/// </summary>
public sealed class AudioIo : IAudioDriver
{
    /// <summary>The rate of the audio that calls deliver (<c>Call.AudioFrames</c>).</summary>
    public const int PlaybackRate = 48000;

    // The speaker keeps at most this much waiting; the oldest goes first.
    private const int MaxQueuedSamples = PlaybackRate / 5;

    private readonly DeviceInput _input;
    private readonly AudioItemCaptured _onMicrophone;
    private readonly object _gate = new();
    private readonly Queue<float> _playback = new();
    private AudioGraph? _graph;
    private AudioFrameInputNode? _speaker;
    private AudioFrameOutputNode? _microphone;
    private QuantumStarted? _onQuantum;
    private int _captureRate;
    private int _captureChannels;
    private bool _running;

    public AudioIo(AudioCaptured onMicrophone)
    {
        ArgumentNullException.ThrowIfNull(onMicrophone);
        _input = new DeviceInput();
        _onMicrophone = (_, samples, rate, channels) => onMicrophone(samples, rate, channels);
    }

    /// <summary>Marks each buffer with the run that its graph was started for.</summary>
    internal AudioIo(DeviceInput input, AudioItemCaptured onMicrophone)
    {
        _input = input;
        _onMicrophone = onMicrophone;
    }

    public async Task StartAsync(bool microphone, CancellationToken cancellationToken = default)
    {
        long run = _input.Run; // a callback of this graph is of this run, however late it comes
        Stop();
        AudioGraph? graph = null;
        try
        {
            var settings = new AudioGraphSettings(AudioRenderCategory.Communications);
            CreateAudioGraphResult made = await AudioGraph.CreateAsync(settings);
            if (made.Status != AudioGraphCreationStatus.Success)
            {
                throw new IOException($"The audio graph could not be made: {made.Status}.");
            }
            graph = made.Graph;

            CreateAudioDeviceOutputNodeResult output = await graph.CreateDeviceOutputNodeAsync();
            if (output.Status != AudioDeviceNodeCreationStatus.Success)
            {
                throw new IOException($"The speaker could not be opened: {output.Status}.");
            }

            // The calls' audio is mono 16-bit at 48000; the graph mixes it to its own format.
            AudioEncodingProperties playback = AudioEncodingProperties.CreatePcm(PlaybackRate, 1, 32);
            playback.Subtype = MediaEncodingSubtypes.Float;
            AudioFrameInputNode speaker = graph.CreateFrameInputNode(playback);
            speaker.AddOutgoingConnection(output.DeviceOutputNode);
            speaker.QuantumStarted += OnSpeakerQuantum;

            AudioFrameOutputNode? mic = null;
            QuantumStarted? onQuantum = null;
            if (microphone)
            {
                CreateAudioDeviceInputNodeResult input = await graph.CreateDeviceInputNodeAsync(MediaCategory.Communications);
                if (input.Status == AudioDeviceNodeCreationStatus.AccessDenied) throw new MicrophoneAccessDeniedException();
                if (input.Status != AudioDeviceNodeCreationStatus.Success)
                {
                    throw new IOException($"The microphone could not be opened: {input.Status}.");
                }
                AudioFrameOutputNode node = mic = graph.CreateFrameOutputNode();
                input.DeviceInputNode.AddOutgoingConnection(mic);
                onQuantum = (_, _) => OnGraphQuantum(run, node);
                graph.QuantumStarted += onQuantum;
            }

            cancellationToken.ThrowIfCancellationRequested();
            lock (_gate)
            {
                _graph = graph;
                _speaker = speaker;
                _microphone = mic;
                _onQuantum = onQuantum;
                _captureRate = (int)graph.EncodingProperties.SampleRate;
                _captureChannels = (int)graph.EncodingProperties.ChannelCount;
                _playback.Clear();
                _running = true;
            }
            graph.Start();
        }
        catch
        {
            graph?.Dispose();
            lock (_gate) _running = false;
            throw;
        }
    }

    public void Stop()
    {
        AudioGraph? graph;
        QuantumStarted? onQuantum;
        lock (_gate)
        {
            _running = false;
            graph = _graph;
            onQuantum = _onQuantum;
            _onQuantum = null;
            _graph = null;
            _speaker = null;
            _microphone = null;
            _playback.Clear();
        }
        if (graph is null) return;
        if (onQuantum is not null) graph.QuantumStarted -= onQuantum;
        graph.Stop();
        graph.Dispose(); // closes every node of the graph
    }

    public void Play(ReadOnlyMemory<short> samples, int sampleRate)
    {
        if (sampleRate <= 0) return;
        ReadOnlySpan<short> source = samples.Span;
        lock (_gate)
        {
            if (!_running) return;
            // A rate other than 48000 is brought to it by taking the nearest sample (calls deliver 48000).
            int count = sampleRate == PlaybackRate ? source.Length : (int)((long)source.Length * PlaybackRate / sampleRate);
            for (int i = 0; i < count; i++)
            {
                int at = sampleRate == PlaybackRate ? i : (int)((long)i * sampleRate / PlaybackRate);
                _playback.Enqueue(source[at] / 32768f);
            }
            while (_playback.Count > MaxQueuedSamples) _playback.Dequeue();
        }
    }

    // The graph needs RequiredSamples more for the next quantum: what is queued, then silence.
    private unsafe void OnSpeakerQuantum(AudioFrameInputNode sender, FrameInputNodeQuantumStartedEventArgs args)
    {
        uint needed = (uint)args.RequiredSamples;
        if (needed == 0) return;
        var frame = new WinAudioFrame(needed * sizeof(float));
        using (WinAudioBuffer buffer = frame.LockBuffer(WinAudioBufferAccessMode.Write))
        using (WinMemoryBufferReference reference = buffer.CreateReference())
        {
            ((IMemoryBufferByteAccess)reference).GetBuffer(out byte* bytes, out uint capacity);
            var floats = new Span<float>(bytes, (int)(capacity / sizeof(float)));
            lock (_gate)
            {
                for (int i = 0; i < floats.Length && i < needed; i++)
                {
                    floats[i] = _playback.Count > 0 ? _playback.Dequeue() : 0f;
                }
            }
        }
        sender.AddFrame(frame);
    }

    // Once a quantum: the microphone's frame, as 16-bit samples at the graph's rate.
    private unsafe void OnGraphQuantum(long run, AudioFrameOutputNode mic)
    {
        DeviceInput.Item item = _input.Take(run); // first of all: what comes next may stall
        int rate;
        int channels;
        lock (_gate)
        {
            if (!_running || !ReferenceEquals(mic, _microphone)) return; // of a graph that has stopped
            rate = _captureRate;
            channels = _captureChannels;
        }
        using WinAudioFrame frame = mic.GetFrame();
        using WinAudioBuffer buffer = frame.LockBuffer(WinAudioBufferAccessMode.Read);
        using WinMemoryBufferReference reference = buffer.CreateReference();
        ((IMemoryBufferByteAccess)reference).GetBuffer(out byte* bytes, out uint capacity);
        int length = (int)Math.Min(buffer.Length, capacity) / sizeof(float);
        length -= length % Math.Max(channels, 1);
        if (length <= 0) return;
        var floats = new ReadOnlySpan<float>(bytes, length);
        short[] pcm = new short[length];
        for (int i = 0; i < length; i++)
        {
            pcm[i] = (short)Math.Clamp((int)Math.Round(floats[i] * 32767f), short.MinValue, short.MaxValue);
        }
        try
        {
            _onMicrophone(item, pcm, rate, channels);
        }
        catch (PhoneException)
        {
            // The Core refused this chunk (a rate it does not take, or the phone has stopped): the next one is tried.
        }
    }
}

/// <summary>The COM interface that gives the memory behind an <c>IMemoryBufferReference</c> (as in Microsoft's audio graph article).</summary>
[ComImport]
[Guid("5B0D3235-4DBA-4D44-865E-8F1D0E4FD04D")]
[InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
internal unsafe interface IMemoryBufferByteAccess
{
    void GetBuffer(out byte* buffer, out uint capacity);
}
