using Demo.Core.Phone;
using Xunit;

namespace Demo.Core.Tests.Phone;

// New tests, written from the contract of SystemClock (real timers, callbacks posted to the given context).
public class SystemClockTests
{
    private static readonly TimeSpan Wait = TimeSpan.FromSeconds(5);

    /// <summary>Queues posts; nothing runs until Pump().</summary>
    private sealed class QueueContext : SynchronizationContext
    {
        private readonly Queue<(SendOrPostCallback Callback, object? State)> _queue = new();
        public ManualResetEventSlim Posted { get; } = new(false);
        public int Pending { get { lock (_queue) return _queue.Count; } }

        public override void Post(SendOrPostCallback d, object? state)
        {
            lock (_queue) _queue.Enqueue((d, state));
            Posted.Set();
        }

        public void Pump()
        {
            for (; ; )
            {
                (SendOrPostCallback Callback, object? State) item;
                lock (_queue)
                {
                    if (_queue.Count == 0) return;
                    item = _queue.Dequeue();
                }
                item.Callback(item.State);
            }
        }
    }

    [Fact(DisplayName = "posts the callback of a timer to the given context and runs it once when the context pumps")]
    public void PostsToTheGivenContextAndRunsOnce()
    {
        var context = new QueueContext();
        var clock = new SystemClock(context);
        var ran = 0;
        clock.SetTimeout(() => ran++, 20);
        Assert.True(context.Posted.Wait(Wait, TestContext.Current.CancellationToken));
        Assert.Equal(0, ran);
        context.Pump();
        context.Pump();
        Assert.Equal(1, ran);
    }

    [Fact(DisplayName = "never runs a callback cleared after its timer posted it and before the context pumped")]
    public void ClearAfterThePostNeverRuns()
    {
        var context = new QueueContext();
        var clock = new SystemClock(context);
        var ran = 0;
        var handle = clock.SetTimeout(() => ran++, 20);
        Assert.True(context.Posted.Wait(Wait, TestContext.Current.CancellationToken));
        Assert.Equal(1, context.Pending);
        clock.ClearTimeout(handle);
        context.Pump();
        Assert.Equal(0, ran);
    }

    [Fact(DisplayName = "never runs a callback cleared before its timer fired")]
    public void ClearBeforeTheTimerFiredNeverRuns()
    {
        var context = new QueueContext();
        var clock = new SystemClock(context);
        var ran = 0;
        var handle = clock.SetTimeout(() => ran++, 100);
        clock.ClearTimeout(handle);
        Assert.False(context.Posted.Wait(TimeSpan.FromMilliseconds(250), TestContext.Current.CancellationToken));
        context.Pump();
        Assert.Equal(0, ran);
    }

    [Fact(DisplayName = "runs the callback on the timer thread when there is no context")]
    public void RunsDirectlyWithoutAContext()
    {
        var clock = new SystemClock(null);
        using var done = new ManualResetEventSlim(false);
        var ran = 0;
        clock.SetTimeout(() => { ran++; done.Set(); }, 20);
        Assert.True(done.Wait(Wait, TestContext.Current.CancellationToken));
        Assert.Equal(1, ran);
    }
}
