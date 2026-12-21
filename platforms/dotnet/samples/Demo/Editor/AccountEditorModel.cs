using Demo.Core.Kit;
using Demo.Core.View;

namespace Demo.Editor;

/// <summary>
/// The sheet's own state (AccountEditor.tsx useState): the selection, the draft, the errors of the last save, the banner and the pending
/// delete. The profiles and their switches are the view state's; the view hands them in with <see cref="SetRows"/>. No Avalonia here.
/// </summary>
public sealed class AccountEditorModel
{
    private readonly IActions _actions;
    private string? _selection;

    public AccountEditorModel(IActions actions, IReadOnlyList<EditorProfileView> rows, bool ephemeral)
    {
        _actions = actions;
        Rows = rows;
        Ephemeral = ephemeral;
        var first = rows.FirstOrDefault();
        _selection = SelectedId = first?.Id;
        Draft = first is null ? AccountProfiles.MakeDraft() : AccountProfiles.DraftFromProfile(first.Profile);
    }

    /// <summary>Raised after every change of what the sheet shows.</summary>
    public event Action? Changed;

    public IReadOnlyList<EditorProfileView> Rows { get; private set; }

    public bool Ephemeral { get; private set; }

    public string? SelectedId { get; private set; }

    public AccountDraft Draft { get; private set; }

    public IReadOnlyList<AccountValidationError> Errors { get; private set; } = [];

    public bool SaveFailed { get; private set; }

    public EditorProfileView? PendingDelete { get; private set; }

    public EditorProfileView? DraftRow => Rows.FirstOrDefault(r => r.Id == Draft.Id);

    public EditorProfileView? SelectedRow => Rows.FirstOrDefault(r => r.Id == SelectedId);

    public bool HasCall => DraftRow?.Busy ?? false;

    public bool CanSave => !Ephemeral && (Draft.Id is null || (DraftRow?.CanModify ?? true));

    public bool CanDelete => !Ephemeral && SelectedRow is { CanModify: true };

    public bool Live => DraftRow?.On ?? false;

    public string SaveTitleKey => Live && CanSave ? "accountEditorSaveAndRegister" : "accountEditorSave";

    public string TitleKey => Draft.Id is null ? "accountEditorNewAccountTitle" : "accountEditorEditAccountTitle";

    public void SetRows(IReadOnlyList<EditorProfileView> rows, bool ephemeral)
    {
        Rows = rows;
        Ephemeral = ephemeral;
        Changed?.Invoke();
    }

    /// <summary>onAppear: the saved password of the first profile arrives after the form has opened.</summary>
    public void Open()
    {
        _selection = SelectedId;
        if (SelectedId is { } id) LoadPassword(id);
    }

    public void StartNew()
    {
        _selection = null;
        SelectedId = null;
        Draft = AccountProfiles.MakeDraft();
        Errors = [];
        SaveFailed = false;
        Changed?.Invoke();
    }

    public void Select(EditorProfileView row)
    {
        _selection = SelectedId = row.Id;
        Draft = AccountProfiles.DraftFromProfile(row.Profile);
        Errors = [];
        SaveFailed = false;
        Changed?.Invoke();
        LoadPassword(row.Id);
    }

    /// <summary>A password read for a profile that is no longer the selected one is dropped (the stale-read guard).</summary>
    private async void LoadPassword(string id)
    {
        var password = await _actions.LoadPassword(id);
        if (_selection != id) return;
        Draft.Password = password;
        Changed?.Invoke();
    }

    /// <summary>Applies an edit of the form fields to the draft.</summary>
    public void Edit(Action<AccountDraft> edit)
    {
        edit(Draft);
        Changed?.Invoke();
    }

    public async Task Save()
    {
        // The switch of the list is the truth: a draft read before it was flipped must not undo it.
        var row = DraftRow;
        var toSave = Draft.Id is not null && row is not null ? Draft with { Register = row.On } : Draft;
        var result = await _actions.SaveProfile(toSave);
        switch (result)
        {
            case SaveResult.Ok ok:
                Errors = [];
                SaveFailed = false;
                _selection = SelectedId = ok.Profile.Id;
                Draft = AccountProfiles.DraftFromProfile(ok.Profile, Draft.Password);
                break;
            case SaveResult.Failure { Error: AccountSaveError.Invalid invalid }:
                Errors = invalid.Errors;
                SaveFailed = false;
                break;
            case SaveResult.Failure { Error: AccountSaveError.Storage }:
                SaveFailed = true;
                break;
        }
        Changed?.Invoke();
    }

    public void RequestDelete()
    {
        if (SelectedRow is not { } row) return;
        PendingDelete = row;
        Changed?.Invoke();
    }

    public void CancelDelete()
    {
        PendingDelete = null;
        Changed?.Invoke();
    }

    public async Task ConfirmDelete()
    {
        if (PendingDelete is not { } row) return;
        PendingDelete = null;
        Changed?.Invoke();
        await _actions.DeleteProfile(row.Id);
        var next = Rows.FirstOrDefault(r => r.Id != row.Id);
        if (next is not null) Select(next);
        else StartNew();
    }
}
