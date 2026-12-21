namespace Demo.Core.Phone;

/// <summary>The single time seam of the Core (TS Clock, phone/simulated.ts:26).</summary>
public interface IClock
{
    double Now();
    object SetTimeout(Action callback, double ms);
    void ClearTimeout(object handle);
}

/// <summary>Real time. Callbacks are posted to the given SynchronizationContext; with none they run on the timer thread.</summary>
public sealed class SystemClock(SynchronizationContext? context) : IClock
{
    private readonly SynchronizationContext? _context = context;

    public double Now() => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();

    private sealed class Handle
    {
        public Timer? Timer;
        public volatile bool Cancelled;
    }

    public object SetTimeout(Action callback, double ms)
    {
        var delay = TimeSpan.FromMilliseconds(Math.Max(0, ms));
        var handle = new Handle();
        // The flag is checked again inside the posted callback: a timer that already fired and posted must still not run.
        void Run()
        {
            if (!handle.Cancelled) callback();
        }
        handle.Timer = new Timer(_ =>
        {
            handle.Timer?.Dispose();
            if (handle.Cancelled) return;
            if (_context is null) Run();
            else _context.Post(_ => Run(), null);
        }, null, Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        handle.Timer.Change(delay, Timeout.InfiniteTimeSpan);
        return handle;
    }

    public void ClearTimeout(object handle)
    {
        if (handle is not Handle h) return;
        h.Cancelled = true;
        h.Timer?.Dispose();
    }
}

/// <summary>A clock that moves only by Advance(); timers that fall due run in time order, also those they start.</summary>
public sealed class ManualClock : IClock
{
    private sealed record Timer(long Handle, double At, Action Callback);

    private double _time;
    private long _sequence;
    private List<Timer> _timers = [];

    public ManualClock(double start = 0) => _time = start;

    public double Now() => _time;

    public object SetTimeout(Action callback, double ms)
    {
        var handle = ++_sequence;
        _timers.Add(new Timer(handle, _time + Math.Max(0, ms), callback));
        return handle;
    }

    public void ClearTimeout(object handle) => _timers = _timers.Where(t => !Equals(t.Handle, handle)).ToList();

    public void Advance(double ms)
    {
        var target = _time + ms;
        for (; ; )
        {
            Timer? next = null;
            foreach (var timer in _timers)
            {
                if (timer.At <= target && (next is null || timer.At < next.At || (timer.At == next.At && timer.Handle < next.Handle))) next = timer;
            }
            if (next is null) break;
            _timers = _timers.Where(t => t != next).ToList();
            _time = Math.Max(_time, next.At);
            next.Callback();
        }
        _time = target;
    }
}
