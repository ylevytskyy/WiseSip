using Demo.Core.Phone;
using Sdk = WiseSip;

namespace Demo.Native;

/// <summary>Which media the SDK's Accounts gets: the platform's devices only on Windows; everywhere else the synthetic source.</summary>
internal static class AccountsFactory
{
    public static MediaMode EffectiveMedia(MediaMode requested) => OperatingSystem.IsWindows() ? requested : MediaMode.Synthetic;

    public static Sdk.Accounts Create(MediaMode requested)
    {
#if WINDOWS
        return WiseSip.Windows.WindowsAccounts.Create(EffectiveMedia(requested) == MediaMode.Automatic ? Sdk.MediaOptions.Automatic : Sdk.MediaOptions.Synthetic);
#else
        _ = EffectiveMedia(requested);
        return new Sdk.Accounts(Sdk.MediaOptions.Synthetic);
#endif
    }
}
