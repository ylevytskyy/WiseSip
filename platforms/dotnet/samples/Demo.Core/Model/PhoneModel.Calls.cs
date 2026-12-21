using System.Globalization;
using Demo.Core.Kit;
using Demo.Core.Phone;
using CallState = Demo.Core.Kit.CallState;

namespace Demo.Core.Model;

// TS model/phoneModel.ts 652-661, 695-775, 776-873 and 895-983: the calls, the media poll and the preview.
// InstallPreview was ported in P4; CanCall was ported in P1 since ToViewState reads it.
public sealed partial class PhoneModel
{
    /// <summary>--auto-call: the first dialer account that registers calls the target, 2 s later, for this launch only.</summary>
    private void AutoCallOnRegistered(AccountSession session)
    {
        var target = Options.AutoCall;
        if (target is null || _autoCallDone || session != DialSession) return;
        _autoCallDone = true;
        DialTarget = target;
        Clock.SetTimeout(() =>
        {
            if (_sessions.Contains(session)) _ = StartCall(session, target, true);
        }, 2000);
    }

    // MARK: Media

    /// <summary>Shows the stats of the focus call while it is active.</summary>
    private void SyncMedia()
    {
        var active = new HashSet<string>(Board.Rows.Where(r => r.Phase == CallPhase.Active).Select(r => r.Id));
        _pictures.RemoveWhere(key => !active.Contains(key));
        var focus = FocusSession?.ActiveCall;
        RemoteLevel = focus is not null && !IsHeld ? _farEndLevel : 0;
        if (focus?.Id == _mediaCall) return;
        if (focus is not null) StartMedia(focus.Id, focus.HasVideo);
        else EndMedia();
    }

    private void StartMedia(string call, bool hasVideo)
    {
        EndMedia();
        _mediaCall = call;
        Stats = null;
        StatsHistory.Reset();
        SentDigits = "";
        if (!hasVideo) CallIsSynthetic = false;
        SchedulePoll(call);
    }

    private void SchedulePoll(string call)
    {
        _poll = Clock.SetTimeout(() =>
        {
            if (_mediaCall != call) return;
            SchedulePoll(call);
            _ = SecondTick(call);
        }, 1000);
    }

    private async Task SecondTick(string call)
    {
        CallStats? fetched;
        try
        {
            fetched = await Phone.Stats(call);
        }
        catch
        {
            fetched = null;
        }
        if (_mediaCall != call || Status.Call is not CallState.Active) return;
        Stats = fetched;
        if (fetched is not null)
        {
            StatsHistory.Append(StatsSample.FromCallStats(
                fetched.DurationMs, fetched.AudioRtpReceived, fetched.AudioRtpLost, fetched.VideoFramesEncoded, fetched.VideoFramesDecoded,
                fetched.VideoBytesSent));
        }
        // A picture has arrived on each call whose phone has decoded a frame of it.
        foreach (var row in Board.Rows.Where(r => r.Phase == CallPhase.Active).ToList())
        {
            var id = Session(row.Id)?.ActiveCall?.Id;
            if (id is null or "") continue;
            CallStats? own;
            if (id == call) own = fetched;
            else
            {
                try
                {
                    own = await Phone.Stats(id);
                }
                catch
                {
                    own = null;
                }
            }
            if (own is not null && own.VideoFramesDecoded > 0) _pictures.Add(row.Id);
        }
        Notify();
    }

    private void EndMedia()
    {
        _mediaCall = null;
        if (_poll is not null) Clock.ClearTimeout(_poll);
        _poll = null;
        RemoteLevel = 0;
        Stats = null;
    }

    /// <summary>
    /// WISESIP_DEMO_PREVIEW_TILES (Swift installPreviewTiles): the stage with count calls that no one made. install makes the
    /// calls on the phone (SimulatedPhone.InstallPreviewCalls) once the model follows the phones 1171 to 1174.
    /// </summary>
    public async Task InstallPreview(int count, Func<int, Task> install)
    {
        if (count < 2 || count > 4) return;
        var accounts = Enumerable.Range(0, count)
            .Select(index => new Account("11" + (71 + index).ToString(CultureInfo.InvariantCulture), "", "127.0.0.1", 5070, Transport.Udp, null))
            .ToList();
        foreach (var account in accounts)
        {
            _previewKeys.Add(KeyOf(account));
            await OpenNow(account, null, KeyOf(account));
        }
        await install(count);
        // Their pictures are fixed (Swift draws one of its own for each), not decoded.
        foreach (var account in accounts)
        {
            if (Session(KeyOf(account))?.ActiveCall?.HasVideo == true) _pictures.Add(KeyOf(account));
        }
        // The model dates a call by its own clock; these were answered earlier.
        for (var index = 0; index < accounts.Count; index++)
        {
            var answered = Session(KeyOf(accounts[index]))?.History.Current;
            if (answered?.AnsweredAt is { } at) answered.AnsweredAt = at.AddMilliseconds(-(20 + index * 7) * 1000);
        }
        Notify();
    }

    // MARK: Commands

    /// <summary>Calls DialTarget from the dialer's account.</summary>
    public void Call(bool video)
    {
        var session = DialSession;
        if (session is not null) _ = StartCall(session, DialTarget, video);
    }

    public async Task StartCall(AccountSession session, string rawTarget, bool video)
    {
        var target = JsTrimSpacesAndTabs(rawTarget);
        var key = session.Key;
        if (!session.IsRegistered || target == "" || session.Status.Call is not CallState.Idle || _startingCalls.Contains(key)) return;
        _startingCalls.Add(key);
        Notify();
        await CheckAccess(video);
        _startingCalls.Remove(key);
        // The permission prompt may have stayed open while the phone stopped or a call arrived.
        if (!_sessions.Contains(session) || session.Status.Call is not CallState.Idle)
        {
            Notify();
            return;
        }
        try
        {
            await Phone.StartCall(key, target, video);
        }
        catch (Exception error)
        {
            Log($"could not call {target} from {key}: {ErrorName(error)}", LogKind.Error);
        }
        Notify();
    }

    /// <summary>Before a call starts: what the call sends (Swift also asks for the camera and microphone here).</summary>
    private async Task CheckAccess(bool video)
    {
        CallIsSynthetic = _phoneIsSynthetic;
        if (_phoneIsSynthetic) return;
        if (!await _requestAccess(AccessKind.Audio))
        {
            Log("microphone access denied: sending silence for this call", LogKind.Warning);
            Show("toastNoMicAccess", "mic.slash.fill");
        }
        if (video && !await _requestAccess(AccessKind.Video))
        {
            Log("camera access denied: sending no picture for this call", LogKind.Warning);
            Show("toastNoCameraAccess", "video.slash.fill");
        }
    }

    /// <summary>Calls the far end of an earlier call again.</summary>
    public void Redial(int recordId)
    {
        var record = AllCalls.Records.FirstOrDefault(r => r.Id == recordId);
        if (record is null) return;
        var peer = new Peer(record.Peer);
        DialTarget = record.Direction == Direction.Outgoing
            ? record.Peer
            : peer.Address.Split('@').FirstOrDefault(p => p != "") ?? peer.Address;
        Call(record.Video);
    }

    public async Task Answer(string key, bool video)
    {
        var session = Session(key);
        if (session is null || session.Status.Call is not CallState.Incoming || _startingCalls.Contains(key)) return;
        _startingCalls.Add(key);
        await CheckAccess(video);
        _startingCalls.Remove(key);
        // The caller may have given up while the permission prompt was open.
        var call = session.IncomingCall;
        if (!_sessions.Contains(session) || session.Status.Call is not CallState.Incoming || call is null) return;
        try
        {
            await Phone.Answer(call.Id, video);
        }
        catch (Exception error)
        {
            Log($"could not answer on {key}: {ErrorName(error)}", LogKind.Error);
        }
    }

    public async Task Decline(string key)
    {
        var session = Session(key);
        var call = session?.IncomingCall;
        if (session is null || session.Status.Call is not CallState.Incoming || call is null) return;
        try
        {
            await Phone.Decline(call.Id);
        }
        catch (Exception error)
        {
            Log($"could not decline on {key}: {ErrorName(error)}", LogKind.Error);
            return;
        }
        session.Declined();
        MergeRecords(session);
        Log($"call declined on {key}", LogKind.Call);
        RefreshBoard();
    }

    /// <summary>Ends or cancels the call of key; no key means the call the stage shows.</summary>
    public async Task HangUp(string? key = null)
    {
        var target = key ?? Board.Focus?.Id;
        var session = target is null ? null : Session(target);
        if (session is null) return;
        session.HangUpRequested();
        var call = session.CurrentCall;
        if (call is null) return;
        try
        {
            await Phone.HangUp(call.Id);
        }
        catch (Exception error)
        {
            Log($"could not hang up on {session.Key}: {ErrorName(error)}", LogKind.Error);
        }
    }

    /// <summary>Holds the focus call, or gives a held one the focus back.</summary>
    public void ToggleHold()
    {
        var row = Board.Focus;
        if (row is null || row.Phase != CallPhase.Active) return;
        if (IsHeld) _ = Resume(row.Id);
        else _ = Hold(row.Id);
    }

    public async Task Hold(string key)
    {
        var call = Session(key)?.ActiveCall;
        if (call is null) return;
        try
        {
            await Phone.Hold(call.Id);
        }
        catch (Exception error)
        {
            Log($"hold refused on {key}: {ErrorName(error)}", LogKind.Error);
            Show("toastHoldRefused", "exclamationmark.triangle.fill", [ErrorName(error)]);
        }
    }

    /// <summary>Gives the call the focus: it is heard and spoken to, the others are held.</summary>
    public async Task Resume(string key)
    {
        var call = Session(key)?.ActiveCall;
        if (call is null) return;
        try
        {
            await Phone.Focus(call.Id);
        }
        catch (Exception error)
        {
            Log($"resume refused on {key}: {ErrorName(error)}", LogKind.Error);
            Show("toastHoldRefused", "exclamationmark.triangle.fill", [ErrorName(error)]);
        }
    }

    /// <summary>Joins every active call into one conference.</summary>
    public async Task Merge()
    {
        var ids = Board.Mergeable.SelectMany(key => Session(key)?.ActiveCall is { } call ? new[] { call.Id } : []).ToList();
        if (ids.Count < 2) return;
        try
        {
            await Phone.Merge(ids);
        }
        catch (Exception error)
        {
            Log($"merge refused: {ErrorName(error)}", LogKind.Error);
            Show("callsMergeFailed", "exclamationmark.triangle.fill", [ErrorName(error)]);
        }
    }

    /// <summary>Takes the call out of the conference: it alone is heard and spoken to.</summary>
    public async Task Split(string key)
    {
        var call = Session(key)?.ActiveCall;
        if (call is null) return;
        try
        {
            await Phone.Split(call.Id);
        }
        catch (Exception error)
        {
            Log($"split refused on {key}: {ErrorName(error)}", LogKind.Error);
            Show("callsSplitFailed", "exclamationmark.triangle.fill", [ErrorName(error)]);
        }
    }

    public async Task SendDigit(string digit)
    {
        var row = Board.Focus;
        var call = row?.Phase == CallPhase.Active ? Session(row.Id)?.ActiveCall : null;
        if (call is null) return;
        try
        {
            await Phone.SendDtmf(call.Id, digit);
        }
        catch
        {
            return;
        }
        SentDigits += digit;
        Log($"sent the tone {digit}", LogKind.Call);
    }

    public void SetMuted(bool on)
    {
        IsMuted = on;
        foreach (var s in _sessions) _ = Quietly(Phone.SetMuted(s.Key, on));
        Notify();
    }

    public void SetCameraEnabled(bool on)
    {
        IsCameraEnabled = on;
        foreach (var s in _sessions) _ = Quietly(Phone.SetCameraEnabled(s.Key, on));
        Notify();
    }

    /// <summary>TS 977-981, ported in P1 since ToViewState reads it.</summary>
    public bool CanCall()
    {
        var session = DialSession;
        return session is not null && session.IsRegistered && session.Status.Call is CallState.Idle && !_startingCalls.Contains(session.Key) &&
            JsTrimSpacesAndTabs(DialTarget) != "";
    }

    /// <summary>TS replace(/^[ \t]+|[ \t]+$/g, ''): only spaces and tabs.</summary>
    private static string JsTrimSpacesAndTabs(string text) => text.Trim(' ', '\t');
}
