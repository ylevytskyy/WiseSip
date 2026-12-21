using Xunit;
using Demo.Core;
using Demo.Core.View;
using Demo.Core.View.Stage;

namespace Demo.Core.Tests.View.Stage;

public class CallChipsTests
{
    private static CallRowView Row(CallPhase phase, CallMode mode = CallMode.Idle, bool remoteHeld = false) =>
        new("c1", "1001", "1003", Direction.Outgoing, phase, mode, remoteHeld, false, null, null, []);

    // describe: statusChip (CallRow.tsx:14-27)
    [Fact(DisplayName = "a dialing call says Calling in cyan (CallRow.tsx:17)")]
    public void Dialing() => Assert.Equal(("callsStatusDialing", PaletteTone.Cyan), CallChips.StatusChip(Row(CallPhase.Dialing)));

    [Fact(DisplayName = "a ringing call says Ringing in cyan (CallRow.tsx:18)")]
    public void RingingOut() => Assert.Equal(("callsStatusRinging", PaletteTone.Cyan), CallChips.StatusChip(Row(CallPhase.RingingOut)));

    [Fact(DisplayName = "an incoming call says Incoming in green (CallRow.tsx:19; incoming.png)")]
    public void Incoming() => Assert.Equal(("callsStatusIncoming", PaletteTone.Green), CallChips.StatusChip(Row(CallPhase.Incoming)));

    [Fact(DisplayName = "an active call on hold says On hold in amber (CallRow.tsx:21; hold.png)")]
    public void Held() => Assert.Equal(("callsModeHeld", PaletteTone.Amber), CallChips.StatusChip(Row(CallPhase.Active, CallMode.Held)));

    [Fact(DisplayName = "an active call held by the far end says its remote-held text in amber (CallRow.tsx:22)")]
    public void RemoteHeld() => Assert.Equal(("callsStatusRemoteHeld", PaletteTone.Amber), CallChips.StatusChip(Row(CallPhase.Active, CallMode.Private, remoteHeld: true)));

    [Fact(DisplayName = "an active merged call says In conference in violet (CallRow.tsx:23; merged.png)")]
    public void Merged() => Assert.Equal(("callsModeMerged", PaletteTone.Violet), CallChips.StatusChip(Row(CallPhase.Active, CallMode.Merged)));

    [Fact(DisplayName = "an active private call says Private in green (CallRow.tsx:24; two-calls.png)")]
    public void Private() => Assert.Equal(("callsModePrivate", PaletteTone.Green), CallChips.StatusChip(Row(CallPhase.Active, CallMode.Private)));

    [Fact(DisplayName = "our hold wins over the far end's hold and over merged (CallRow.tsx:21-23 order)")]
    public void Precedence()
    {
        Assert.Equal("callsModeHeld", CallChips.StatusChip(Row(CallPhase.Active, CallMode.Held, remoteHeld: true)).Key);
        Assert.Equal("callsStatusRemoteHeld", CallChips.StatusChip(Row(CallPhase.Active, CallMode.Merged, remoteHeld: true)).Key);
    }
}
