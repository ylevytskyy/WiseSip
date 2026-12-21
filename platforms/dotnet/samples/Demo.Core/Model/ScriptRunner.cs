using System.Globalization;
using Demo.Core.Kit;
using Demo.Core.Phone;

namespace Demo.Core.Model;

/// <summary>Lets the time of the app pass: for real on the system clock, at once on a manual one.</summary>
public delegate Task Sleep(double ms);

/// <summary>Port of model/launch.ts: the steps of --script, each as its button would (Swift PhoneModel.run).</summary>
public static class ScriptRunner
{
    /// <summary>
    /// Lets every task that is waiting run (TS: 60 microtask turns). The Core's tasks complete synchronously, so this only
    /// keeps the TS shape.
    /// </summary>
    private static async Task Settle()
    {
        for (var i = 0; i < 60; i++) await Task.CompletedTask;
    }

    /// <summary>A sleep that moves a manual clock in steps of 100 ms (the poll of wait-calls), letting what each step starts finish.</summary>
    public static Sleep VirtualSleep(ManualClock clock) => async ms =>
    {
        await Settle();
        for (var left = ms; left > 0; left -= 100)
        {
            clock.Advance(Math.Min(100, left));
            await Settle();
        }
    };

    /// <summary>screenshot does nothing: a page has no window file.</summary>
    public static async Task RunScript(PhoneModel model, IReadOnlyList<ScriptStep> steps, Sleep sleep)
    {
        int ActiveCalls() => model.Board.Rows.Count(r => r.Phase == CallPhase.Active);
        AccountSession? Account(string user)
        {
            var session = model.SessionOfUser(user);
            if (session is null) model.Log($"script: no account {user}", LogKind.Warning);
            return session;
        }
        foreach (var step in steps)
        {
            switch (step)
            {
                case ScriptStep.Wait w:
                    await sleep(w.Seconds * 1000);
                    break;
                case ScriptStep.Call c:
                    model.Actions.SetTarget(c.Target);
                    model.Call(c.Video);
                    break;
                case ScriptStep.WaitCalls wc:
                {
                    var deadline = model.Clock.Now() + 30_000;
                    while (ActiveCalls() < wc.Count)
                    {
                        if (model.Clock.Now() >= deadline)
                        {
                            model.Log($"script: {wc.Count.ToString(CultureInfo.InvariantCulture)} calls not reached in 30 s ({ActiveCalls().ToString(CultureInfo.InvariantCulture)} active)", LogKind.Warning);
                            break;
                        }
                        await sleep(100);
                    }
                    break;
                }
                case ScriptStep.Answer a:
                {
                    var key = model.RingingKey;
                    if (key is not null) await model.Answer(key, a.Video);
                    break;
                }
                case ScriptStep.Decline:
                {
                    var key = model.RingingKey;
                    if (key is not null) await model.Decline(key);
                    break;
                }
                case ScriptStep.Hold:
                    if (!model.IsHeld) model.ToggleHold();
                    break;
                case ScriptStep.Resume:
                    if (model.IsHeld) model.ToggleHold();
                    break;
                case ScriptStep.Mute m:
                    model.SetMuted(m.On);
                    break;
                case ScriptStep.Camera cam:
                    model.SetCameraEnabled(cam.On);
                    break;
                case ScriptStep.Digits d:
                    foreach (var digit in d.Value.EnumerateRunes()) await model.SendDigit(digit.ToString());
                    break;
                case ScriptStep.HangUp:
                    await model.HangUp();
                    break;
                case ScriptStep.CallFrom cf:
                {
                    var session = Account(cf.User);
                    if (session is not null) await model.StartCall(session, cf.Target, cf.Video);
                    break;
                }
                case ScriptStep.AnswerAccount aa:
                {
                    var session = Account(aa.User);
                    if (session is not null) await model.Answer(session.Key, true);
                    break;
                }
                case ScriptStep.HoldAccount ha:
                {
                    var session = Account(ha.User);
                    if (session is not null) await model.Hold(session.Key);
                    break;
                }
                case ScriptStep.ResumeAccount ra:
                {
                    var session = Account(ra.User);
                    if (session is not null) await model.Resume(session.Key);
                    break;
                }
                case ScriptStep.HangUpAccount hu:
                {
                    var session = Account(hu.User);
                    if (session is not null) await model.HangUp(session.Key);
                    break;
                }
                case ScriptStep.Merge:
                    await model.Merge();
                    break;
                case ScriptStep.Split sp:
                {
                    var session = Account(sp.User);
                    if (session is not null) await model.Split(session.Key);
                    break;
                }
                case ScriptStep.Screenshot:
                    break;
            }
            await Settle();
        }
    }
}
