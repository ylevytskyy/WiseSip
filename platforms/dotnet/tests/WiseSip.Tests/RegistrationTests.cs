using WiseSip.Internal;
using Xunit;

namespace WiseSip.Tests;

/// <summary>The .NET part of B32: a refused registration carries its status and reason, a cancelled wait stops at once.</summary>
public sealed class RegistrationTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);
    private static readonly TimeSpan AtOnce = TimeSpan.FromSeconds(1);

    [Fact]
    public async Task A_refused_registration_throws_RegistrationException_carrying_the_status_and_the_reason()
    {
        TestServer server = TestServer.FromEnvironment();
        using var limit = new CancellationTokenSource(Patience);
        var refused = new Account("9999", "wrong", server.Host, server.Port);

        var failure = await Assert.ThrowsAsync<RegistrationException>(() => Phone.RegisterAsync(refused, MediaOptions.Synthetic, limit.Token));

        Assert.Equal(RegistrationState.Failed, failure.Registration.State);
        Assert.NotNull(failure.Registration.SipStatus);
        Assert.InRange(failure.Registration.SipStatus!.Value, 400, 699);
        Assert.False(string.IsNullOrWhiteSpace(failure.Registration.Reason), "the reason of the refusal is empty");
    }

    [Fact]
    public async Task A_cancelled_RegisterAsync_stops_at_once_with_OperationCanceledException()
    {
        TestServer server = TestServer.FromEnvironment();
        using var cancelled = new CancellationTokenSource();
        cancelled.Cancel();
        var account = new Account("9999", "wrong", server.Host, server.Port);

        Task<Phone> register = Phone.RegisterAsync(account, MediaOptions.Synthetic, cancelled.Token);

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => register.WaitAsync(Patience));
        Assert.True(register.IsCanceled);
    }

    [Fact]
    public async Task A_cancelled_WaitConnectedAsync_and_WaitEndedAsync_stop_at_once_and_leave_the_call_running()
    {
        var fake = new FakeCore();
        await using var phone = new Phone(fake, MediaOptions.Custom);
        fake.SendRegistration(FakeCore.Registered);
        Call call = phone.StartCall("2003");
        fake.SendCall(CoreChange.Created, FakeCore.Outgoing(1));

        using var cts = new CancellationTokenSource();
        Task connected = call.WaitConnectedAsync(cts.Token);
        Task<CallEnd> ended = call.WaitEndedAsync(cts.Token);
        Assert.False(connected.IsCompleted);
        Assert.False(ended.IsCompleted);
        cts.Cancel();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => connected.WaitAsync(AtOnce));
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => ended.WaitAsync(AtOnce));
        Assert.True(connected.IsCanceled);
        Assert.True(ended.IsCanceled);
        Assert.DoesNotContain("hang_up", fake.Commands.Select(c => c.Split(':')[0])); // cancelling a wait is not a hang-up

        // The call itself is untouched: a later wait still sees how it ends.
        Task<CallEnd> later = call.WaitEndedAsync();
        fake.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Outgoing(1), CallEndKind.Declined, 603));
        Assert.Equal(CallEndKind.Declined, (await later.WaitAsync(Patience)).Kind);
    }
}
