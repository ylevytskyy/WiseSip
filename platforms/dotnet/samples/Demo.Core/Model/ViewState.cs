using Demo.Core.Kit;
using Demo.Core.View;

namespace Demo.Core.Model;

/// <summary>What the views read, as one plain value (View.ViewState) read off the model. Port of model/viewState.ts.</summary>
public static class ViewStateMapper
{
    private static string TransportLabel(Transport transport) => transport == Transport.Tcp ? "TCP" : "UDP";

    /// <summary>Whole seconds since since on the model's clock; null while there is no such moment.</summary>
    private static int? Elapsed(PhoneModel model, DateTimeOffset? since) =>
        since is { } s ? (int)Math.Max(0, Math.Floor((model.Clock.Now() - s.ToUnixTimeMilliseconds()) / 1000)) : null;

    /// <summary>The running call in numbers; null when no call is active or the first poll has not come.</summary>
    private static StatsView? StatsViewOf(PhoneModel model)
    {
        var s = model.Stats;
        if (model.Status.Call is not CallState.Active || s is null) return null;
        var loss = model.StatsHistory.TotalLossPercent;
        return new StatsView(
            model.StatsHistory.Rates.Select(r => new RatePoint(r.Second, r.VideoKbitOut, r.FpsIn, r.FpsOut, r.AudioPacketsIn, r.LossPercent)).ToList(),
            loss,
            new CallCounters(
                s.AudioRtpSent, s.AudioRtpReceived, s.AudioRtpLost, s.VideoRtpSent, s.VideoRtpReceived, s.VideoFramesEncoded,
                s.VideoFramesDecoded, s.VideoKeyframesSent, s.VideoPliSent, s.VideoPliReceived, s.VideoBytesSent));
    }

    /// <summary>The sheet of the account editor: every saved profile with its switch and what its account is doing.</summary>
    private static AccountEditorView AccountEditorViewOf(PhoneModel model) => new(
        model.IsEphemeralCLISession,
        model.AccountStore.Profiles.Select(p => new EditorProfileView(
            p.Id,
            AccountProfiles.ProfileDisplayName(p),
            $"{p.User}@{p.Domain}:{p.Port.ToString(System.Globalization.CultureInfo.InvariantCulture)} · {TransportLabel(p.Transport)}",
            model.AccountStore.IsSwitchedOn(p.Id),
            model.Registration(p.Id),
            model.Sessions.Any(s => s.ProfileId == p.Id && s.HasCall),
            model.CanModifyProfile(p.Id),
            p)).ToList());

    /// <summary>The phone's id of the call of this account on the board; none for a preview call, which has no phone.</summary>
    private static string? CallIdOf(PhoneModel model, string key) =>
        model.Sessions.FirstOrDefault(s => s.Key == key)?.CurrentCall?.Id is { Length: > 0 } id ? id : null;

    public static ViewState ToViewState(PhoneModel model)
    {
        var status = model.Status;
        var dial = model.DialSession;
        var listed = model.ListedSessions;
        var accounts = listed.Select(s => new AccountView(
            s.Key,
            s.Label,
            s.Account.User,
            s.Account.Domain,
            s.Account.Port,
            s.Account.Transport,
            $"{s.Account.User} · {TransportLabel(s.Account.Transport)}",
            s.Status.Registration,
            s.RegisteredAt is { } at ? PhoneModel.Time(at) : null)).ToList();
        var current = model.FocusSession?.History.Current;
        var stats = StatsViewOf(model);
        var fromKey = dial is not null && listed.Any(s => s.Key == dial.Key) ? dial.Key : listed.FirstOrDefault()?.Key;

        // The sign-in form's profile picker (Swift SignInCard: hidden in a command-line session) and its "none switched on" note.
        var profiles = model.IsEphemeralCLISession ? [] : model.AccountStore.Profiles;
        var selected = profiles.FirstOrDefault(p => p.User == model.User && p.Domain == model.Server);

        var focus = model.FocusSession;
        return new ViewState(
            new ViewState.WindowState(model.ShowSidebar, model.ShowInspector),
            status.Registration,
            model.IsRegistered,
            accounts,
            new SignInView(
                model.User,
                model.Password,
                model.Server,
                model.PortText,
                model.Tcp,
                model.IsRegistering,
                model.CanRegister && !model.IsRegistering,
                status.Registration is RegistrationState.Failed failed ? failed.Reason : null,
                profiles.Select(p => new SignInProfileView(p.Id, AccountProfiles.ProfileDisplayName(p))).ToList(),
                selected?.Id,
                model.AccountStore.Profiles.Count > 0 && model.Sessions.Count == 0),
            new DialerView(
                model.DialTarget,
                model.SentDigits,
                string.IsNullOrEmpty(fromKey) ? null : fromKey,
                model.CanCall(),
                model.UseSyntheticSource,
                model.CanChangeSource),
            new ViewState.RecentsView(
                model.AllCalls.Records.Select(r => new RecentView(
                    r.Id,
                    r.Peer,
                    r.Direction,
                    r.Video,
                    PhoneModel.Time(r.StartedAt),
                    r.Outcome switch
                    {
                        Outcome.Answered a => new CallOutcome.Answered(Math.Floor(a.Duration)),
                        Outcome.Failed f => new CallOutcome.Failed(f.Reason),
                        Outcome.Missed => new CallOutcome.Missed(),
                        Outcome.Declined => new CallOutcome.Declined(),
                        Outcome.Cancelled => new CallOutcome.Cancelled(),
                        _ => throw new InvalidOperationException("unknown outcome " + r.Outcome),
                    })).ToList(),
                model.AllCalls.MissedCount),
            new CallView(
                status.Call,
                current?.Peer,
                Elapsed(model, current?.AnsweredAt),
                model.Board.Rows.Select(row => new CallRowView(
                    row.Id,
                    row.AccountLabel,
                    row.Peer,
                    row.Direction,
                    row.Phase,
                    row.Mode,
                    row.RemoteHeld,
                    row.Video,
                    CallIdOf(model, row.Id),
                    Elapsed(model, row.AnsweredAt),
                    model.Board.Actions(row.Id))).ToList(),
                model.Board.Focus?.Id,
                model.Board.CanMerge,
                model.TileRows.Select(r => new CallTile(r.Id, model.Pictures.Contains(r.Id))).ToList(),
                model.IsMuted,
                model.IsCameraEnabled,
                model.CallIsSynthetic,
                focus is not null && model.Pictures.Contains(focus.Key),
                model.RemoteLevel,
                model.LastReport),
            stats,
            model.LogEntries.Select(e => new LogEntryView(e.Id, PhoneModel.Time(e.Date), e.Kind, e.Text)).ToList(),
            model.Toast is { } toast ? new ToastView(toast.Key, toast.Args.ToList(), toast.Symbol) : null,
            model.ShowAccountEditor ? AccountEditorViewOf(model) : null);
    }
}
