namespace WiseSip
{
    /// <summary>
    /// 20 ms of the audio a call received: mono, signed 16-bit, at <see cref="SampleRate"/> (48000 Hz in this package).
    /// The samples are a copy that belongs to the receiver.
    /// </summary>
    public readonly record struct AudioFrame(ReadOnlyMemory<short> Samples, int SampleRate);
}
