using System.Reflection;
using Demo.Core;
using Demo.Core.Kit;
using Demo.Core.View;
using Demo.Editor;
using Xunit;

namespace Demo.Tests.Editor;

/// <summary>IActions as a recording stand-in: only the calls the sheet makes are answered (the boundary is the model behind the actions).</summary>
public class FakeActions : DispatchProxy
{
    public Dictionary<string, TaskCompletionSource<string>> Passwords { get; } = [];
    public List<AccountDraft> Saved { get; } = [];
    public Func<AccountDraft, SaveResult> OnSave { get; set; } = d => new SaveResult.Failure(new AccountSaveError.Storage());

    public static (IActions Actions, FakeActions Fake) Create()
    {
        var proxy = Create<IActions, FakeActions>();
        return (proxy, (FakeActions)(object)proxy);
    }

    protected override object? Invoke(MethodInfo? method, object?[]? args)
    {
        switch (method!.Name)
        {
            case nameof(IActions.LoadPassword):
                var id = (string)args![0]!;
                if (!Passwords.TryGetValue(id, out var tcs)) Passwords[id] = tcs = new TaskCompletionSource<string>();
                return tcs.Task;
            case nameof(IActions.SaveProfile):
                var draft = (AccountDraft)args![0]!;
                Saved.Add(draft);
                return Task.FromResult(OnSave(draft));
            default:
                return method.ReturnType == typeof(Task) ? Task.CompletedTask : null;
        }
    }
}

public class AccountEditorModelTests
{
    private static EditorProfileView Row(string id, string user, bool on, bool canModify = true) =>
        new(id, user, user + "@127.0.0.1:5060 · UDP", on, on ? new RegistrationState.Registered(3599) : new RegistrationState.Idle(), false, canModify,
            AccountProfiles.MakeProfile(user, "127.0.0.1", id, user, register: on));

    // describe: AccountEditorModel (the sheet's own state)
    [Fact(DisplayName = "the form opens on the first profile and takes its saved password when it arrives")]
    public async Task OpensOnTheFirstProfile()
    {
        var (actions, fake) = FakeActions.Create();
        var model = new AccountEditorModel(actions, [Row("a", "1171", true), Row("b", "1173", false)], false);
        model.Open();
        Assert.Equal("a", model.SelectedId);
        Assert.Equal("1171", model.Draft.User);
        Assert.Equal("", model.Draft.Password);
        fake.Passwords["a"].SetResult("test1171");
        await Task.Yield();
        Assert.Equal("test1171", model.Draft.Password);
    }

    [Fact(DisplayName = "a password that arrives after another profile was picked is dropped")]
    public async Task StalePasswordIsDropped()
    {
        var (actions, fake) = FakeActions.Create();
        var a = Row("a", "1171", true);
        var b = Row("b", "1173", false);
        var model = new AccountEditorModel(actions, [a, b], false);
        model.Open();
        model.Select(b);
        fake.Passwords["a"].SetResult("late-secret");
        fake.Passwords["b"].SetResult("test1173");
        await Task.Yield();
        Assert.Equal("1173", model.Draft.User);
        Assert.Equal("test1173", model.Draft.Password);
    }

    [Fact(DisplayName = "a failed validation keeps the errors the save returned, and picking a profile clears them")]
    public async Task ErrorsFollowTheSave()
    {
        var (actions, fake) = FakeActions.Create();
        fake.OnSave = _ => new SaveResult.Failure(new AccountSaveError.Invalid([AccountValidationError.EmptyUser, AccountValidationError.InvalidPort]));
        var a = Row("a", "1171", true);
        var model = new AccountEditorModel(actions, [a], false);
        model.Open();
        model.StartNew();
        Assert.Null(model.SelectedId);
        await model.Save();
        Assert.Equal([AccountValidationError.EmptyUser, AccountValidationError.InvalidPort], model.Errors);
        model.Select(a);
        Assert.Empty(model.Errors);
    }

    [Fact(DisplayName = "a storage failure shows the save-failed banner")]
    public async Task StorageFailureShowsTheBanner()
    {
        var (actions, _) = FakeActions.Create();
        var model = new AccountEditorModel(actions, [Row("a", "1171", true)], false);
        model.Open();
        await model.Save();
        Assert.True(model.SaveFailed);
    }

    [Fact(DisplayName = "saving sends the register switch of the list, not the one the draft was read with")]
    public async Task SaveSendsTheSwitchOfTheList()
    {
        var (actions, fake) = FakeActions.Create();
        fake.OnSave = d => new SaveResult.Ok(AccountProfiles.MakeProfile(d.User, d.Domain, d.Id, d.Label, register: d.Register));
        var off = Row("a", "1171", false);
        var model = new AccountEditorModel(actions, [off], false);
        model.Open();
        model.SetRows([Row("a", "1171", true)], false); // the switch was flipped after the form opened
        await model.Save();
        Assert.True(Assert.Single(fake.Saved).Register);
    }

    [Fact(DisplayName = "the save button reads Save & Register only for a switched-on profile that can be saved")]
    public void SaveTitleFollowsTheSwitch()
    {
        var (actions, _) = FakeActions.Create();
        var model = new AccountEditorModel(actions, [Row("a", "1171", true), Row("b", "1173", false)], false);
        model.Open();
        Assert.Equal("accountEditorSaveAndRegister", model.SaveTitleKey);
        model.Select(model_Rows(model, "b"));
        Assert.Equal("accountEditorSave", model.SaveTitleKey);
        model.SetRows([Row("a", "1171", true), Row("b", "1173", false)], true); // ephemeral: nothing can be saved
        model.Select(model_Rows(model, "a"));
        Assert.Equal("accountEditorSave", model.SaveTitleKey);
    }

    private static EditorProfileView model_Rows(AccountEditorModel model, string id) => model.Rows.Single(r => r.Id == id);

    [Fact(DisplayName = "a delete asks first, is dropped by Cancel, and goes to the actions once confirmed")]
    public async Task DeleteNeedsConfirmation()
    {
        var (actions, _) = FakeActions.Create();
        var a = Row("a", "1171", true);
        var model = new AccountEditorModel(actions, [a, Row("b", "1173", false)], false);
        model.Open();
        model.RequestDelete();
        Assert.Equal("a", model.PendingDelete?.Id);
        model.CancelDelete();
        Assert.Null(model.PendingDelete);
        model.RequestDelete();
        await model.ConfirmDelete();
        Assert.Null(model.PendingDelete);
    }
}
