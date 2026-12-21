using System.Globalization;

namespace Demo.Core.Model;

/// <summary>
/// Says "DOTNET_CALL decoded=&lt;pictures&gt; audio_frames=&lt;packets&gt;" once per call, when the call's counters show media received (30 pictures
/// decoded, 100 audio packets received): the line an automated run looks for (port of logCallCounters, phone/native.ts). What the far
/// end received is asserted from its own log, not here. Named CallCountersLog because Demo.Core.View.CallCounters is the view record.
/// </summary>
public static class CallCountersLog
{
    public const int MinDecoded = 30, MinAudioFrames = 100;

    /// <summary>Starts watching the model; the returned action stops it.</summary>
    public static Action Attach(PhoneModel model, Action<string> sink)
    {
        var reported = false;
        return model.Subscribe(() =>
        {
            var counters = model.Stats;
            if (!model.IsCallActive) reported = false;
            else if (!reported && counters is not null && counters.VideoFramesDecoded >= MinDecoded && counters.AudioRtpReceived >= MinAudioFrames)
            {
                reported = true;
                sink("DOTNET_CALL decoded=" + counters.VideoFramesDecoded.ToString(CultureInfo.InvariantCulture)
                    + " audio_frames=" + counters.AudioRtpReceived.ToString(CultureInfo.InvariantCulture));
            }
        });
    }
}
