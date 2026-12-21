using Demo.Core;
using Demo.Core.Phone;
using Demo.Native;
using Xunit;
using Sdk = WiseSip;

namespace Demo.Tests.Native;

public class SdkMappingTests
{
    // The same-name rule: the model's enums were taken from the SDK's, so a member the SDK adds shows here first.
    public static TheoryData<Sdk.CallEndKind> EndKinds() => new(Enum.GetValues<Sdk.CallEndKind>());
    public static TheoryData<Sdk.CallState> States() => new(Enum.GetValues<Sdk.CallState>());
    public static TheoryData<Sdk.LegMode> Modes() => new(Enum.GetValues<Sdk.LegMode>());
    public static TheoryData<Sdk.CallDirection> Directions() => new(Enum.GetValues<Sdk.CallDirection>());
    public static TheoryData<Sdk.RegistrationState> RegistrationStates() => new(Enum.GetValues<Sdk.RegistrationState>());
    public static TheoryData<Sdk.PhoneError> SdkErrors() => new(Enum.GetValues<Sdk.PhoneError>().Where(e => e != Sdk.PhoneError.Unknown).ToArray());
    public static TheoryData<PhoneError> CoreErrors() => new(Enum.GetValues<PhoneError>().Where(e => e != PhoneError.AbiMismatch).ToArray());

    [Theory(DisplayName = "every SDK CallEndKind maps to the member of the same name")]
    [MemberData(nameof(EndKinds))]
    public void EndKindMaps(Sdk.CallEndKind kind) =>
        Assert.Equal(Enum.Parse<CallEndKind>(kind.ToString()), SdkMapping.EndKind(kind));

    [Theory(DisplayName = "every SDK CallState maps to the member of the same name")]
    [MemberData(nameof(States))]
    public void StateMaps(Sdk.CallState state) =>
        Assert.Equal(Enum.Parse<CallState>(state.ToString()), SdkMapping.State(state));

    [Theory(DisplayName = "every SDK LegMode maps to the CallMode of the same name")]
    [MemberData(nameof(Modes))]
    public void ModeMaps(Sdk.LegMode mode) =>
        Assert.Equal(Enum.Parse<CallMode>(mode.ToString()), SdkMapping.Mode(mode));

    [Theory(DisplayName = "every SDK CallDirection maps to the Direction of the same name")]
    [MemberData(nameof(Directions))]
    public void DirectionMaps(Sdk.CallDirection direction) =>
        Assert.Equal(Enum.Parse<Direction>(direction.ToString()), SdkMapping.Direction(direction));

    [Theory(DisplayName = "every SDK PhoneError but Unknown maps to the member of the same name")]
    [MemberData(nameof(SdkErrors))]
    public void ErrorMaps(Sdk.PhoneError error) =>
        Assert.Equal(Enum.Parse<PhoneError>(error.ToString()), SdkMapping.Error(error));

    [Fact(DisplayName = "an SDK PhoneError the model does not know maps to Unsupported")]
    public void UnknownErrorIsUnsupported() =>
        Assert.Equal(PhoneError.Unsupported, SdkMapping.Error(Sdk.PhoneError.Unknown));

    [Theory(DisplayName = "every model PhoneError but AbiMismatch maps back to the SDK member of the same name")]
    [MemberData(nameof(CoreErrors))]
    public void ErrorMapsBack(PhoneError error) =>
        Assert.Equal(Enum.Parse<Sdk.PhoneError>(error.ToString()), SdkMapping.ToSdk(error));

    [Fact(DisplayName = "AbiMismatch has no SDK member and maps back to Unknown")]
    public void AbiMismatchMapsToUnknown() =>
        Assert.Equal(Sdk.PhoneError.Unknown, SdkMapping.ToSdk(PhoneError.AbiMismatch));

    [Theory(DisplayName = "every SDK RegistrationState maps to the Registration record of the same name")]
    [MemberData(nameof(RegistrationStates))]
    public void RegistrationMaps(Sdk.RegistrationState state)
    {
        var mapped = SdkMapping.Registration(new Sdk.Registration(state, 403, 300, "why"));
        Assert.Equal(state.ToString(), mapped.GetType().Name);
    }

    [Fact(DisplayName = "a registered SDK registration carries its expiry in seconds")]
    public void RegisteredCarriesExpiry() =>
        Assert.Equal(new Registration.Registered(300), SdkMapping.Registration(new Sdk.Registration(Sdk.RegistrationState.Registered, null, 300, "")));

    [Fact(DisplayName = "a failed SDK registration carries the registrar's status and reason")]
    public void FailedCarriesStatus() =>
        Assert.Equal(new Registration.Failed(403, "Forbidden"), SdkMapping.Registration(new Sdk.Registration(Sdk.RegistrationState.Failed, 403, 0, "Forbidden")));

    [Fact(DisplayName = "a lost SDK registration carries its reason")]
    public void LostCarriesReason() =>
        Assert.Equal(new Registration.Lost("timeout"), SdkMapping.Registration(new Sdk.Registration(Sdk.RegistrationState.Lost, null, 0, "timeout")));

    [Fact(DisplayName = "an SDK call end keeps its kind, status, reason and report")]
    public void EndKeepsFields() =>
        Assert.Equal(new CallEnd(CallEndKind.Busy, 486, "Busy Here", "rep"), SdkMapping.End(new Sdk.CallEnd(Sdk.CallEndKind.Busy, 486, "Busy Here", "rep")));

    [Fact(DisplayName = "SDK stats convert counters to long and the duration to milliseconds")]
    public void StatsConvert()
    {
        var s = SdkMapping.Stats(new Sdk.CallStats(true, TimeSpan.FromMilliseconds(1500), 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11));
        Assert.Equal(new CallStats(true, 1500, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11), s);
    }

    [Fact(DisplayName = "a call id is the phone key, a hash and the SDK id")]
    public void CallIdFormat() =>
        Assert.Equal("1004@127.0.0.1#7", SdkMapping.CallId("1004@127.0.0.1", 7));

    [Fact(DisplayName = "an account maps to the SDK and back unchanged")]
    public void AccountRoundTrips()
    {
        var a = new Account("1004", "fake-password-for-tests", "127.0.0.1", 5070, Transport.Tcp, "proxy.example");
        var sdk = SdkMapping.ToSdk(a);
        Assert.True(sdk.User == "1004" && sdk.Domain == "127.0.0.1" && sdk.Port == 5070 && sdk.Transport == Sdk.Transport.Tcp && sdk.OutboundProxy == "proxy.example", "the SDK account has the fields of the model account");
        Assert.True(sdk.Password == a.Password, "the password is carried");
        Assert.True(SdkMapping.FromSdk(sdk) == a, "the round trip returns the same account");
    }

    [Fact(DisplayName = "a registration event names the account by its phone key")]
    public void RegistrationEventNamesPhone()
    {
        var sdk = new Sdk.Account("1004", "fake-password-for-tests", "127.0.0.1", 5070, Sdk.Transport.Udp);
        var ev = SdkMapping.Event(new Sdk.AccountEvent(sdk, Sdk.AccountEventKind.Registration, Registration: new Sdk.Registration(Sdk.RegistrationState.Registered, null, 60, "")));
        Assert.Equal(new PhoneEvent.RegistrationEvent("1004@127.0.0.1", new Registration.Registered(60)), ev);
    }

    [Fact(DisplayName = "off Windows both media modes become Synthetic")]
    public void MediaIsSyntheticOffWindows()
    {
        Assert.SkipWhen(OperatingSystem.IsWindows(), "Windows keeps the requested mode");
        Assert.Equal(MediaMode.Synthetic, AccountsFactory.EffectiveMedia(MediaMode.Automatic));
        Assert.Equal(MediaMode.Synthetic, AccountsFactory.EffectiveMedia(MediaMode.Synthetic));
    }
}
