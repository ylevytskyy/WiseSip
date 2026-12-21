using Demo.Core.Phone;
using Xunit;

namespace Demo.Tests.Native;

[Trait("Category", "Native")]
public class RealCallTests
{
    [Fact(DisplayName = "1004 calls 1005 with video: both become active, audio flows, hang-up ends both")]
    public async Task RealCall()
    {
        NativeSupport.RequireMac();
        var phone = NativeSupport.NewPhone();
        try
        {
            await Body(phone);
        }
        finally
        {
            await phone.Stop(); // unregisters on every path, so a failure leaves no stale contact on the PBX
        }
    }

    private static async Task Body(Demo.Native.WiseSipAccountsPhone phone)
    {
        var events = new NativeSupport.Events(phone);
        await phone.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
        var caller = await phone.Add(NativeSupport.Fake("1004"));
        var callee = await phone.Add(NativeSupport.Fake("1005"));
        await events.Next<PhoneEvent.RegistrationEvent>(e => e.Account == caller && e.Registration is Registration.Registered, 10, "Registered of 1004");
        await events.Next<PhoneEvent.RegistrationEvent>(e => e.Account == callee && e.Registration is Registration.Registered, 10, "Registered of 1005");

        var outgoing = await phone.StartCall(caller, "1005", true);
        var incoming = await events.Next<PhoneEvent.IncomingEvent>(e => e.Account == callee, 15, "the incoming call on 1005");
        await phone.Answer(incoming.Call.Id, true);
        await events.Next<PhoneEvent.CallEvent>(e => e.Call.Id == outgoing && e.Call.State == CallState.Active, 15, "1004 active");
        await events.Next<PhoneEvent.CallEvent>(e => e.Call.Id == incoming.Call.Id && e.Call.State == CallState.Active, 15, "1005 active");

        // The Bridge gives the microphone to one call and holds the other: merging makes both legs send audio.
        await phone.Merge([outgoing, incoming.Call.Id]);

        var end = DateTime.UtcNow.AddSeconds(20);
        long audio = 0;
        while (DateTime.UtcNow < end && audio < 50)
        {
            audio = (await phone.Stats(outgoing))?.AudioRtpReceived ?? 0;
            await Task.Delay(250, TestContext.Current.CancellationToken);
        }
        Assert.True(audio >= 50, "audio packets received by 1004 within 20 s: " + audio + " (the PBX media must reach the host: scripts/run-pbx.sh) calls=" + string.Join(" | ", (await phone.Calls()).Select(c => c.Id + " " + c.State + " hold=" + c.IsOnHold + "/" + c.IsRemoteOnHold + " " + c.Mode)) + " out=" + await phone.Stats(outgoing) + " in=" + await phone.Stats(incoming.Call.Id));

        await phone.HangUp(outgoing);
        var ended1 = await events.Next<PhoneEvent.CallEvent>(e => e.Call.Id == outgoing && e.Call.State == CallState.Ended, 10, "1004 ended");
        var ended2 = await events.Next<PhoneEvent.CallEvent>(e => e.Call.Id == incoming.Call.Id && e.Call.State == CallState.Ended, 10, "1005 ended");
        Assert.Equal(CallEndKind.LocalHangup, ended1.Call.End?.Kind);
        Assert.Equal(CallEndKind.RemoteHangup, ended2.Call.End?.Kind);
        Assert.Null(await phone.Stop());
    }
}
