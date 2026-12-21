namespace WiseSip.Windows;

/// <summary>
/// What is taken from one device. Each item (a buffer or a picture) is marked as its callback begins, and whoever pushes it checks the
/// mark and pushes in one step under <see cref="Gate"/>, which is held for nothing else that takes time. A run of the device begins
/// only under it, and ends at any time, without it. So only the next run of this device waits for an item that is being pushed. No
/// command may take it, nor any lock that a command needs be held while it is waited for; no item is dropped but with its run.
/// </summary>
internal sealed class DeviceInput
{
    private long _run; // the run that is taken from, 0: none
    private long _runs;

    /// <summary>What an item is of: the run of its device.</summary>
    internal readonly record struct Item(long Run);

    /// <summary>The check of an item and its push are one step under it, and a run begins under it.</summary>
    public object Gate { get; } = new();

    /// <summary>The run that is taken from, 0 when none is. A driver reads it as it starts.</summary>
    public long Run => Interlocked.Read(ref _run);

    /// <summary>Marks an item of a driver that does not know its run: of the one that is taken from now.</summary>
    public Item Take() => Take(Run);

    /// <summary>Marks an item of a run, as its callback begins.</summary>
    public Item Take(long run) => new(run);

    /// <summary>The item may be pushed; only under <see cref="Gate"/>, with the push.</summary>
    public bool IsCurrent(Item item) => item.Run != 0 && item.Run == Run;

    /// <summary>A new run begins (<see cref="Gate"/> is held).</summary>
    public void Begin() => Interlocked.Exchange(ref _run, ++_runs);

    /// <summary>Nothing more is taken. An item that was checked before may still be pushed: this does not wait for it.</summary>
    public void End() => Interlocked.Exchange(ref _run, 0);
}
