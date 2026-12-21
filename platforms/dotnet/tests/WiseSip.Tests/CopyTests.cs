using WiseSip.Internal;
using WiseSip.Native;
using Xunit;

namespace WiseSip.Tests;

/// <summary>A value the Core sends and this package does not know is "unknown", never a raw cast (the header's versioning rule).</summary>
public sealed unsafe class CopyTests
{
    private static CoreEvent Copy(int kind, int change, int state, int direction, int end)
    {
        var registration = new WsRegistration { struct_size = (uint)sizeof(WsRegistration), state = 2, expires_s = 300 };
        var call = new WsCallInfo { struct_size = (uint)sizeof(WsCallInfo), id = 7, direction = direction, state = state, end = end };
        var ev = new WsEvent { struct_size = (uint)sizeof(WsEvent), kind = kind, change = change, registration = &registration, call = &call };
        return CoreBridge.Copy(&ev);
    }

    [Fact]
    public void An_end_reason_a_state_a_direction_or_a_kind_the_package_does_not_know_is_mapped_to_a_fallback()
    {
        // End reason: Unknown, the call itself is kept.
        CoreEvent ended = Copy(kind: 2, change: 9, state: 5, direction: 1, end: 19);
        Assert.Equal(CallEndKind.Unknown, ended.Call!.End!.Kind);
        Assert.Equal(CallState.Ended, ended.Call.State);

        // A known end reason still maps to itself.
        Assert.Equal(CallEndKind.PhoneStopped, Copy(2, 9, 5, 1, 18).Call!.End!.Kind);

        // State and direction have no Unknown: the call is left out, the event keeps its registration.
        foreach (CoreEvent ev in new[] { Copy(2, 1, 99, 1, 0), Copy(2, 1, 3, 99, 0) })
        {
            Assert.Null(ev.Call);
            Assert.Equal(CoreEventKind.Registration, ev.Kind);
            Assert.Equal(CoreChange.None, ev.Change);
            Assert.Equal(RegistrationState.Registered, ev.Registration.State);
        }

        // An event kind of a newer Core: only its registration is read.
        CoreEvent unknownKind = Copy(kind: 42, change: 1, state: 3, direction: 2, end: 0);
        Assert.Equal(CoreEventKind.Registration, unknownKind.Kind);
        Assert.Null(unknownKind.Call);
    }

    [Theory]
    [InlineData(NativeConstants.WS_EVENT_MESSAGE_SENT)]
    [InlineData(NativeConstants.WS_EVENT_MESSAGE_FAILED)]
    [InlineData(NativeConstants.WS_EVENT_MESSAGE_RECEIVED)]
    public void A_message_event_is_read_for_its_registration_only(int kind)
    {
        // The message kinds have no API here yet (the messenger's M3): the event keeps its registration and nothing else.
        var registration = new WsRegistration { struct_size = (uint)sizeof(WsRegistration), state = 2, expires_s = 300 };
        var ev = new WsEvent { struct_size = (uint)sizeof(WsEvent), kind = kind, registration = &registration, message_id = 7, message_status = 200 };
        CoreEvent copy = CoreBridge.Copy(&ev);
        Assert.Equal(CoreEventKind.Registration, copy.Kind);
        Assert.Null(copy.Call);
        Assert.Equal(RegistrationState.Registered, copy.Registration.State);
    }
}
