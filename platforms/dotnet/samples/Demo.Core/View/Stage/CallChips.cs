namespace Demo.Core.View.Stage;

/// <summary>The palette members a chip can be tinted with; the view maps the name to the theme's colour.</summary>
public enum PaletteTone { Violet, Cyan, Green, Red, Amber, Secondary }

public static class CallChips
{
    /// <summary>The words (l10n key) and tint of a call's chip (Swift CallRow.statusChip; CallRow.tsx:14-27).</summary>
    public static (string Key, PaletteTone Tone) StatusChip(CallRowView row) => row.Phase switch
    {
        CallPhase.Dialing => ("callsStatusDialing", PaletteTone.Cyan),
        CallPhase.RingingOut => ("callsStatusRinging", PaletteTone.Cyan),
        CallPhase.Incoming => ("callsStatusIncoming", PaletteTone.Green),
        _ when row.Mode == CallMode.Held => ("callsModeHeld", PaletteTone.Amber),
        _ when row.RemoteHeld => ("callsStatusRemoteHeld", PaletteTone.Amber),
        _ when row.Mode == CallMode.Merged => ("callsModeMerged", PaletteTone.Violet),
        _ => ("callsModePrivate", PaletteTone.Green),
    };
}
