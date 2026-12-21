using System.Runtime.CompilerServices;
using WiseSip;

[assembly: InternalsVisibleTo("WiseSip.Windows.Tests")]

namespace WiseSip.Windows;

/// <summary>Makes an <see cref="Accounts"/> whose microphone, speaker and camera are those of this Windows machine.</summary>
public static class WindowsAccounts
{
#if WINDOWS
    /// <summary>
    /// Starts the Bridge like <see cref="Accounts(MediaOptions, int)"/>. With <see cref="MediaOptions.Automatic"/> one
    /// microphone and speaker (<see cref="BridgeMedia"/>) run from the first active call of any account to the last, and one
    /// camera while any of them has video and its phone <see cref="Phone.IsCameraEnabled"/>, its pictures going to each such call; with
    /// <see cref="MediaOptions.Synthetic"/> the speaker only; with <see cref="MediaOptions.Custom"/> nothing (the app pushes
    /// and reads). <see cref="Accounts.StopAsync"/> begins to close the devices, and <see cref="Accounts.RemoveAsync"/> those that no
    /// other active call needs, before a phone is asked to stop; from then on nothing is taken from them. Neither waits for a device
    /// to close. One that hangs, as it closes or as it starts, holds up only its own next start: later calls are without it until
    /// it returns (after a late start it closes, and opens again if a call needs it by then). One that throws as it closes is not
    /// tried again. Either may stay open until the process ends, and the app is not told (<see cref="BridgeMedia.DeviceFailed"/> is, of what throws).
    /// </summary>
    public static Accounts Create(MediaOptions media = MediaOptions.Automatic, int microphoneToneHz = 0)
    {
        // Automatic means the app's own devices here: the Core is told Custom, as the Accounts have none.
        var accounts = new Accounts(media == MediaOptions.Synthetic ? MediaOptions.Synthetic : MediaOptions.Custom, microphoneToneHz);
        return Run(accounts, media, static (input, captured) => new AudioIo(input, captured), static (input, captured) => new CameraCapture(input, captured));
    }
#endif

    /// <summary>Runs the devices that the two make for <paramref name="accounts"/>; it names no Windows type, so it is tested with fake drivers.</summary>
    internal static Accounts Run(Accounts accounts, MediaOptions media,
        Func<DeviceInput, AudioItemCaptured, IAudioDriver> audio, Func<DeviceInput, PictureItemCaptured, ICameraDriver> camera)
    {
        if (media == MediaOptions.Custom) return accounts;

        BridgeMedia? bridge = null;
        DeviceInput microphoneInput = new(), cameraInput = new();
        IAudioDriver audioDriver = audio(microphoneInput, (item, samples, rate, channels) => bridge?.OnMicrophone(item, samples, rate, channels));
        ICameraDriver cameraDriver = camera(cameraInput, (item, format, width, height, plane0, stride0, plane1, stride1, rotation) =>
            bridge?.OnPicture(item, format, width, height, plane0, stride0, plane1, stride1, rotation));
        bridge = new BridgeMedia(audioDriver, accounts, media, cameraDriver, microphoneInput, cameraInput);
        return accounts;
    }
}
