using WiseSip.Internal;
using WiseSip.Tests;
using Xunit;

namespace WiseSip.Windows.Tests;

public sealed class IncomingCallToastsTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    private static async Task Eventually(Func<bool> condition, string what)
    {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (clock.Elapsed > Patience) throw new Xunit.Sdk.XunitException($"timed out after {Patience.TotalSeconds:0} s waiting for: {what}");
            await Task.Delay(5);
        }
    }

    private sealed class FakeSender : IToastSender
    {
        private readonly object _gate = new();
        private readonly List<IncomingCallToast> _shown = new();
        private readonly List<string> _removed = new();

        public IReadOnlyList<IncomingCallToast> Shown { get { lock (_gate) return _shown.ToArray(); } }
        public IReadOnlyList<string> Removed { get { lock (_gate) return _removed.ToArray(); } }

        public event Action<ToastInvocation>? Invoked;

        // Every Show and Remove in the order they took effect: a toast exists from the moment Show returns.
        public IReadOnlyList<string> Log { get { lock (_gate) return _log.ToArray(); } }

        private readonly List<string> _log = new();

        /// <summary>When set, Show waits for it (after it has signalled <see cref="ShowEntered"/>): a slow notification platform.</summary>
        public ManualResetEventSlim? HoldShow;

        public readonly ManualResetEventSlim ShowEntered = new();

        public void Show(IncomingCallToast toast)
        {
            ShowEntered.Set();
            HoldShow?.Wait(TimeSpan.FromSeconds(20));
            lock (_gate) { _shown.Add(toast); _log.Add("show"); }
        }

        public void Remove(string id) { lock (_gate) { _removed.Add(id); _log.Add("remove"); } }
        public void Press(string id, ToastAction action) => Invoked?.Invoke(new ToastInvocation(id, action));
    }

    [Fact]
    public async Task An_incoming_call_shows_one_toast_Answer_reaches_the_core_and_the_end_removes_it()
    {
        var core = new FakeCore();
        await using var phone = new Phone(core, MediaOptions.Custom);
        var sender = new FakeSender();
        using IncomingCallToasts toasts = phone.EnableIncomingCallToasts(sender);

        CallSnapshot ringing = FakeCore.Incoming(1, "sip:2001@127.0.0.1");
        core.SendCall(CoreChange.Created, ringing);
        await Eventually(() => sender.Shown.Count > 0, "a toast");
        await Task.Delay(100);
        IncomingCallToast toast = Assert.Single(sender.Shown);
        Assert.Equal("2001", toast.Caller);

        sender.Press(toast.Id, ToastAction.Answer);
        Assert.Contains("answer:1:False", core.Commands);

        core.SendCall(CoreChange.Ended, FakeCore.Ended(ringing, CallEndKind.Missed));
        await Eventually(() => sender.Removed.Count > 0, "the toast removed");
        Assert.Equal(new[] { toast.Id }, sender.Removed);
    }

    [Fact]
    public async Task A_call_that_ends_while_its_toast_is_being_shown_leaves_no_toast()
    {
        var core = new FakeCore();
        await using var phone = new Phone(core, MediaOptions.Custom);
        var sender = new FakeSender { HoldShow = new ManualResetEventSlim() };
        using IncomingCallToasts toasts = phone.EnableIncomingCallToasts(sender);

        CallSnapshot ringing = FakeCore.Incoming(1);
        core.SendCall(CoreChange.Created, ringing);
        await Eventually(() => sender.ShowEntered.IsSet, "Show has begun");
        core.SendCall(CoreChange.Ended, FakeCore.Ended(ringing, CallEndKind.Missed));
        await Eventually(() => phone.Calls.Count == 0 || phone.Calls[0].State == CallState.Ended, "the call has ended");
        await Task.Delay(100);
        sender.HoldShow.Set();
        await Eventually(() => sender.Shown.Count > 0, "Show has returned");
        await Task.Delay(300);

        Assert.Equal(new[] { "show", "remove" }, sender.Log);
    }

    [Fact]
    public async Task Dispose_while_a_toast_is_being_shown_removes_it_after_it_has_appeared()
    {
        var core = new FakeCore();
        await using var phone = new Phone(core, MediaOptions.Custom);
        var sender = new FakeSender { HoldShow = new ManualResetEventSlim() };
        IncomingCallToasts toasts = phone.EnableIncomingCallToasts(sender);

        core.SendCall(CoreChange.Created, FakeCore.Incoming(1));
        await Eventually(() => sender.ShowEntered.IsSet, "Show has begun");
        Task disposing = Task.Run(toasts.Dispose);
        await Task.Delay(200);
        sender.HoldShow.Set();
        await disposing;
        await Eventually(() => sender.Shown.Count > 0, "Show has returned");
        await Task.Delay(300);

        Assert.Equal(new[] { "show", "remove" }, sender.Log);
    }

    [Fact]
    public async Task Decline_reaches_the_core()
    {
        var core = new FakeCore();
        await using var phone = new Phone(core, MediaOptions.Custom);
        var sender = new FakeSender();
        using IncomingCallToasts toasts = phone.EnableIncomingCallToasts(sender);

        core.SendCall(CoreChange.Created, FakeCore.Incoming(1));
        await Eventually(() => sender.Shown.Count > 0, "a toast");
        sender.Press(sender.Shown[0].Id, ToastAction.Decline);

        Assert.Contains("decline:1", core.Commands);
    }
}
