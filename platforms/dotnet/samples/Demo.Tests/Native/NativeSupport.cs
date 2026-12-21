using Demo.Core;
using Demo.Core.Phone;
using Demo.Native;
using Xunit;
using Sdk = WiseSip;

namespace Demo.Tests.Native;

/// <summary>What the Native tests share: OS check, loud failures, an event collector with deadlines.</summary>
internal static class NativeSupport
{
    public const string Domain = "127.0.0.1";
    public const int Port = 5070;

    public static void RequireMac() =>
        Assert.SkipUnless(OperatingSystem.IsMacOS() && System.Runtime.InteropServices.RuntimeInformation.ProcessArchitecture == System.Runtime.InteropServices.Architecture.Arm64,
            "the native library of this milestone is osx-arm64");

    /// <summary>The phone over a real Accounts; a missing library fails with the fix.</summary>
    public static WiseSipAccountsPhone NewPhone()
    {
        try
        {
            return new WiseSipAccountsPhone(AccountsFactory.Create, null);
        }
        catch (Exception e) when (e is not Xunit.Sdk.XunitException)
        {
            throw new Xunit.Sdk.XunitException("the native library did not load; build it: scripts/build-dotnet-native-macos.sh (" + e.GetType().Name + ")");
        }
    }

    public static Account Fake(string user) => new(user, "test" + user, Domain, Port, Transport.Udp, null);

    public sealed class Events
    {
        private readonly object _gate = new();
        private readonly List<PhoneEvent> _all = [];

        public Events(IWiseSipPhone phone) => phone.Subscribe(e => { lock (_gate) _all.Add(e); });

        public IReadOnlyList<PhoneEvent> Snapshot() { lock (_gate) return _all.ToList(); }

        public async Task<T> Next<T>(Func<T, bool> where, double seconds, string what) where T : PhoneEvent
        {
            var end = DateTime.UtcNow.AddSeconds(seconds);
            while (DateTime.UtcNow < end)
            {
                var hit = Snapshot().OfType<T>().FirstOrDefault(where);
                if (hit is not null) return hit;
                await Task.Delay(50, TestContext.Current.CancellationToken);
            }
            throw new Xunit.Sdk.XunitException($"timeout after {seconds} s waiting for {what}; the PBX must be up (start it: scripts/run-pbx.sh)");
        }
    }
}
