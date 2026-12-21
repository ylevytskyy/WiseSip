using Demo.Core.Kit;
using Demo.Core.View;

namespace Demo.Core.Model;

// TS model/phoneModel.ts 983-1067: the buttons of the views.
public sealed partial class PhoneModel
{
    /// <summary>The buttons of the views; one object for the model's life.</summary>
    public IActions Actions { get; }

    private sealed class PhoneModelActions(PhoneModel m) : IActions
    {
        public void SetTarget(string text)
        {
            m.DialTarget = text;
            m.Notify();
        }

        public void Backspace()
        {
            m.DialTarget = m.DialTarget.Length > 0 ? m.DialTarget[..^1] : "";
            m.Notify();
        }

        public void TypeKey(string key)
        {
            if (m.IsCallActive) _ = m.SendDigit(key);
            else
            {
                m.DialTarget += key;
                m.Notify();
            }
        }

        public void Call(bool video) => m.Call(video);

        public void SetDialFrom(string accountId)
        {
            m.DialFromKey = accountId;
            m.Notify();
        }

        public void SetSyntheticSource(bool on)
        {
            // The switch is disabled while there is a call or an account: the media source is the accounts'.
            if (!m.CanChangeSource || !m.IsCallIdle) return;
            m.UseSyntheticSource = on;
            m.Notify();
        }

        public void Answer(string callId, bool video) => _ = m.Answer(callId, video);

        public void Decline(string callId) => _ = m.Decline(callId);

        public void HangUp(string? callId = null) => _ = m.HangUp(callId);

        public void Hold(string callId) => _ = m.Hold(callId);

        public void Resume(string callId) => _ = m.Resume(callId);

        public void ToggleHold() => m.ToggleHold();

        public void Merge() => _ = m.Merge();

        public void Split(string callId) => _ = m.Split(callId);

        public void ToggleMute() => m.SetMuted(!m.IsMuted);

        public void ToggleCamera() => m.SetCameraEnabled(!m.IsCameraEnabled);

        public void Redial(int recordId) => m.Redial(recordId);

        public void ToggleSidebar()
        {
            m.ShowSidebar = !m.ShowSidebar;
            m.Notify();
        }

        public void ToggleInspector()
        {
            m.ShowInspector = !m.ShowInspector;
            m.Notify();
        }

        public void ClearLog()
        {
            m._logEntries = [];
            m.Notify();
        }

        public void Unregister()
        {
            m.Unregister();
            m.Notify();
        }

        public void SetSignIn(SignInFields fields)
        {
            if (fields.User is not null) m.User = fields.User;
            if (fields.Password is not null) m.Password = fields.Password;
            if (fields.Server is not null) m.Server = fields.Server;
            if (fields.PortText is not null) m.PortText = fields.PortText;
            if (fields.Tcp is { } tcp) m.Tcp = tcp;
            m.Notify();
        }

        public void Register() => _ = m.Register();

        public void SelectSignInProfile(string profileId)
        {
            m.FillForm(profileId);
            m.Notify();
        }

        public void CancelRegister()
        {
            m.Unregister();
            m.Notify();
        }

        public void OpenAccountEditor()
        {
            m.ShowAccountEditor = true;
            m.Notify();
        }

        public void CloseAccountEditor()
        {
            m.ShowAccountEditor = false;
            m.Notify();
        }

        public void SetRegister(string profileId, bool on) => _ = m.SetRegister(on, profileId);

        public Task<SaveResult> SaveProfile(AccountDraft draft) => m.SaveProfile(draft);

        public Task DeleteProfile(string profileId) => m.DeleteProfile(profileId);

        public Task<string> LoadPassword(string profileId) => m.LoadPassword(profileId);
    }
}
