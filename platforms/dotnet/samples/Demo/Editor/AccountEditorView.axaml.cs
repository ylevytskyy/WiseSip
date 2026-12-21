using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Globalization;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Controls.Templates;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Design.Controls;
using Demo.Mvvm;
using Demo.Shell;
using Demo.Sidebar;

namespace Demo.Editor;

/// <summary>One row of the list with the sheet's selection (the view state carries the profiles only).</summary>
public sealed record EditorRowItem(EditorProfileView Row, bool Selected);

/// <summary>
/// AccountEditor.tsx, wide: the scrim and the 660 by 534 sheet. The profiles come from the view state, the selection, draft and errors
/// from its own <see cref="AccountEditorModel"/>; every gesture is one call of the model, which makes at most one IActions call.
/// </summary>
public partial class AccountEditorView : UserControl
{
    private readonly ObservableCollection<EditorRowItem> _rows = [];
    private readonly (TextBox Box, Func<AccountDraft, string> Get, Action<AccountDraft, string> Set, bool Digits)[] _inputs;
    private PhoneModelObserver? _observer;
    private AccountEditorModel? _model;
    private Control? _confirm;
    private bool _syncing;
    private bool _narrow, _formPage;
    private IDisposable? _rootFill;

    public AccountEditorView()
    {
        InitializeComponent();
        RowsList.ItemsSource = _rows;
        RowsList.ItemTemplate = new FuncDataTemplate<EditorRowItem>((item, _) => item is null ? null : BuildRow(item));
        _inputs =
        [
            (LabelBox, d => d.Label, (d, v) => d.Label = v, false),
            (UserBox, d => d.User, (d, v) => d.User = v, false),
            (PasswordBox, d => d.Password, (d, v) => d.Password = v, false),
            (DomainBox, d => d.Domain, (d, v) => d.Domain = v, false),
            (PortBox, d => d.PortText, (d, v) => d.PortText = v, true),
            (ProxyBox, d => d.OutboundProxyText, (d, v) => d.OutboundProxyText = v, false),
        ];
        foreach (var input in _inputs)
        {
            var (box, _, set, _) = input;
            Face(box, input.Digits, true);
            box.PropertyChanged += (_, e) =>
            {
                if (e.Property != TextBox.TextProperty || _syncing || _model is null) return;
                _model.Edit(d => set(d, box.Text ?? ""));
            };
        }
        Close.Click += (_, _) => _observer?.Actions.CloseAccountEditor();
        DoneButton.Click += (_, _) => _observer?.Actions.CloseAccountEditor();
        AddButton.Click += (_, _) =>
        {
            _model?.StartNew();
            PushForm();
        };
        BackButton.Click += (_, _) => ShowPage(form: false);
        DeleteButton.Click += (_, _) => _model?.RequestDelete();
        SaveButton.Click += async (_, _) =>
        {
            if (_model is not null) await _model.Save();
        };
        Transport.Chosen += transport => _model?.Edit(d => d.Transport = transport);
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        Loc.Instance.PropertyChanged += OnLanguageChanged;
        ApplyLayout();
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == ShellState.IsNarrowProperty || change.Property == SafeArea.InsetsProperty) ApplyLayout();
    }

    // AccountEditor.tsx: on a phone the sheet fills the window and is one column: the list page, the form pushed on it (a back bar
    // above the form), the safe area kept clear at the top and the bottom. Wide: the 660 by 534 sheet, list and form side by side.
    private void ApplyLayout()
    {
        _narrow = ShellState.GetIsNarrow(this);
        var insets = SafeArea.GetInsets(this);
        _rootFill?.Dispose();
        _rootFill = null;
        if (_narrow)
        {
            _rootFill = ThemeTint.BindBrush(Root, Panel.BackgroundProperty, "Stage");
            Sheet.Width = Sheet.Height = double.NaN;
            Sheet.HorizontalAlignment = HorizontalAlignment.Stretch;
            Sheet.VerticalAlignment = VerticalAlignment.Stretch;
        }
        else
        {
            Root.Background = new SolidColorBrush(Color.FromArgb(0x52, 0, 0, 0));
            Sheet.Width = 660;
            Sheet.Height = 534;
            Sheet.HorizontalAlignment = HorizontalAlignment.Center;
            Sheet.VerticalAlignment = VerticalAlignment.Center;
        }
        var form = !_narrow || _formPage;
        var list = !_narrow || !_formPage;
        HeaderBar.IsVisible = list;
        HeaderBar.Padding = _narrow ? new Thickness(16, 12 + insets.Top, 16, 12) : new Thickness(16, 12);
        BackBar.IsVisible = _narrow && _formPage;
        BackBar.Padding = new Thickness(8, insets.Top, 8, 0);
        Body.ColumnDefinitions[0].Width = _narrow ? (list ? GridLength.Star : new GridLength(0)) : new GridLength(240);
        Body.ColumnDefinitions[1].Width = _narrow ? new GridLength(0) : GridLength.Auto;
        Body.ColumnDefinitions[2].Width = _narrow ? (form ? GridLength.Star : new GridLength(0)) : GridLength.Star;
        ListColumn.IsVisible = list;
        VRule.IsVisible = !_narrow;
        FormPane.IsVisible = form;
        Footer.Padding = _narrow ? new Thickness(16, 12, 16, 12 + insets.Bottom) : new Thickness(16, 12);
        SaveButton.IsVisible = form;
        // The 24 by 22 tool buttons and the 18 high segment are under a finger's size: 44 and 32 on a phone.
        Close.Width = Close.Height = _narrow ? 44 : double.NaN;
        foreach (var tool in new[] { AddButton, DeleteButton })
        {
            tool.Width = _narrow ? 44 : 24;
            tool.Height = _narrow ? 44 : 22;
        }
        Transport.Tall = _narrow;
        Transport.Width = _narrow ? double.NaN : 200;
        Transport.HorizontalAlignment = _narrow ? HorizontalAlignment.Stretch : HorizontalAlignment.Left;
    }

    private void ShowPage(bool form)
    {
        _formPage = form;
        ApplyLayout();
    }

    // A tap on a row or on + picks the profile and pushes the form page (narrow only).
    private void PushForm()
    {
        if (_narrow) ShowPage(form: true);
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnDetachedFromVisualTree(e);
        Loc.Instance.PropertyChanged -= OnLanguageChanged;
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_observer is not null) _observer.PropertyChanged -= OnObserverChanged;
        if (_model is not null) _model.Changed -= Sync;
        _observer = DataContext as PhoneModelObserver;
        _model = null;
        if (_observer is null || _observer.State.AccountEditor is not { } editor) return;
        _observer.PropertyChanged += OnObserverChanged;
        _model = new AccountEditorModel(_observer.Actions, editor.Profiles, editor.Ephemeral);
        _model.Changed += Sync;
        _model.Open();
        // On a phone an empty list opens on the form.
        _formPage = _model.Rows.Count == 0;
        ApplyLayout();
        Sync();
    }

    private void OnObserverChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(PhoneModelObserver.State) || _model is null || _observer?.State.AccountEditor is not { } editor) return;
        _model.SetRows(editor.Profiles, editor.Ephemeral);
    }

    private void OnLanguageChanged(object? sender, PropertyChangedEventArgs e)
    {
        _rows.Clear();
        Sync();
    }

    private static string T(string key, params string[] args) => Strings.T(key, args);

    private void Sync()
    {
        if (_model is not { } m) return;
        FormTitle.Text = T(m.TitleKey);
        var items = m.Rows.Select(r => new EditorRowItem(r, r.Id == m.SelectedId)).ToList();
        ListSync.Update(_rows, items, i => i.Row.Id);
        EmptyList.IsVisible = m.Rows.Count == 0;

        _syncing = true;
        try
        {
            foreach (var (box, get, _, digits) in _inputs)
            {
                var value = get(m.Draft);
                if ((box.Text ?? "") != value) box.Text = value;
                Face(box, digits, value == "");
            }
        }
        finally { _syncing = false; }
        LabelField.Error = null;
        UserField.Error = m.Errors.Contains(AccountValidationError.EmptyUser) ? T("accountEditorErrorEmptyUser") : null;
        DomainField.Error = m.Errors.Contains(AccountValidationError.EmptyDomain) ? T("accountEditorErrorEmptyDomain") : null;
        PortField.Error = m.Errors.Contains(AccountValidationError.InvalidPort) ? T("accountEditorErrorInvalidPort") : null;
        Transport.Show(m.Draft.Transport);

        Banners.Children.Clear();
        if (m.Ephemeral) Banners.Children.Add(Banner(T("accountEditorEphemeralNotice"), "terminal.fill", "Amber"));
        else if (m.HasCall) Banners.Children.Add(Banner(T("accountEditorActiveCallNotice"), "phone.fill", "Amber"));
        if (m.SaveFailed) Banners.Children.Add(Banner(T("accountSaveFailed"), "exclamationmark.triangle.fill", "Red"));
        Banners.IsVisible = Banners.Children.Count > 0;

        SaveButton.Title = T(m.SaveTitleKey);
        SaveButton.IsEnabled = m.CanSave;
        Form.IsHitTestVisible = m.CanSave;
        AddButton.IsEnabled = !m.Ephemeral;
        AddButton.Opacity = m.Ephemeral ? 0.35 : 1;
        DeleteButton.IsEnabled = m.CanDelete;
        DeleteButton.Opacity = m.CanDelete ? 1 : 0.35;
        SyncConfirm(m);
    }

    // The TextBox face of AppText (a TextBox is not an AppText): 12.5 px, regular while empty and semibold once filled.
    private static void Face(TextBox box, bool digits, bool empty)
    {
        const double size = 12.5;
        var weight = empty ? Tokens.Weight.Regular : Tokens.Weight.Semibold;
        box.FontSize = size;
        box.FontWeight = AppTextMetrics.WeightOf(weight);
        TextElement.SetFontVariations(box, FontVariationSettings.Parse("opsz=" + AppTextMetrics.OpticalSize(size).ToString(CultureInfo.InvariantCulture)));
        TextElement.SetFontFeatures(box, digits ? FontFeatureCollection.Parse("tnum") : null);
        box.LetterSpacing = AppTextMetrics.SpacingCorrection(size, weight);
        box.LineHeight = AppTextMetrics.LineHeight(size);
    }

    private static Control Banner(string text, string symbol, string tint)
    {
        var fill = new Border { CornerRadius = new CornerRadius(8) };
        ThemeTint.Bind(fill, Border.BackgroundProperty, tint, 0.12);
        var edge = new Border { CornerRadius = new CornerRadius(8), BorderThickness = new Thickness(1), IsHitTestVisible = false };
        ThemeTint.Bind(edge, Border.BorderBrushProperty, tint, 0.3);
        var icon = new Icon { Symbol = symbol, Size = 13, Margin = new Thickness(0, 1, 0, 0), VerticalAlignment = VerticalAlignment.Top };
        ThemeTint.BindBrush(icon, Icon.ForegroundProperty, tint);
        var caption = new AppText { Text = text, Size = 10 };
        Grid.SetColumn(caption, 1);
        caption.Margin = new Thickness(Tokens.Spacing.Sm, 0, 0, 0);
        fill.Child = new Grid { Margin = new Thickness(Tokens.Spacing.Sm), ColumnDefinitions = new ColumnDefinitions("Auto,*"), Children = { icon, caption } };
        return new Grid { Children = { fill, edge } };
    }

    // AccountEditor.tsx ProfileRow.
    private Control BuildRow(EditorRowItem item)
    {
        var row = item.Row;
        var dotColour = row.Registration switch
        {
            RegistrationState.Registered => "Green",
            RegistrationState.Registering => "Amber",
            RegistrationState.Failed => "Red",
            _ => "Hairline",
        };
        var dot = new Border { Width = 8, Height = 8, CornerRadius = new CornerRadius(4), VerticalAlignment = VerticalAlignment.Center };
        ThemeTint.BindBrush(dot, Border.BackgroundProperty, dotColour);
        var column = new StackPanel { Spacing = 2, HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center };
        column.Children.Add(new AppText { Text = row.Label, Size = 13, Weight = Tokens.Weight.Semibold, Lines = 1 });
        column.Children.Add(new AppText { Text = row.Subtitle, Size = 11, Tone = AppTextTone.Secondary, Lines = 1 });
        if (row.On) column.Children.Add(new RegistrationBadge { Registration = row.Registration, Margin = new Thickness(0, 1) });
        if (row.Busy)
        {
            var busy = new AppText { Text = T("accountEditorRegisterBusy"), Size = 10 };
            ThemeTint.BindBrush(busy, AppText.ForegroundProperty, "Amber");
            column.Children.Add(busy);
        }
        var pick = new EditorPlainButton
        {
            Content = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*"), Children = { dot, new Border { Margin = new Thickness(Tokens.Spacing.Sm, 0, 0, 0), Child = column } } },
        };
        Grid.SetColumn(((Grid)pick.Content).Children[1], 1);
        AutomationProperties.SetName(pick, row.Label);
        pick.Click += (_, _) =>
        {
            _model?.Select(row);
            PushForm();
        };
        var toggle = new EditorSwitch(row.On, row.CanModify, T("accountEditorRegisterSwitch"), on => _observer?.Actions.SetRegister(row.Id, on))
        {
            Margin = new Thickness(Tokens.Spacing.Xs, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center,
        };
        Grid.SetColumn(toggle, 1);

        var fill = new Border { CornerRadius = new CornerRadius(8) };
        // The edge is its own layer over the fill, as CSS paints it (Avalonia's own border stops the fill half way in).
        var edge = new Border { CornerRadius = new CornerRadius(8), BorderThickness = new Thickness(1), IsHitTestVisible = false };
        if (item.Selected)
        {
            ThemeTint.BindBrush(fill, Border.BackgroundProperty, "CardHover");
            ThemeTint.Bind(edge, Border.BorderBrushProperty, "Violet", 0.45);
        }
        var content = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("*,Auto"), Margin = new Thickness(Tokens.Spacing.Sm, Tokens.Spacing.Xs), // 7 and 5 of padding plus the 1 px border CSS lays out
            Children = { pick, toggle },
        };
        var outer = new Grid { Children = { fill, content, edge } };
        AutomationProperties.SetAutomationId(outer, "editor-row-" + row.Profile.User);
        return outer;
    }

    // AccountEditor.tsx confirmOverlay: mounted only while a delete waits for its answer.
    private void SyncConfirm(AccountEditorModel m)
    {
        if (m.PendingDelete is not { } pending)
        {
            if (_confirm is not null) Sheet.Children.Remove(_confirm);
            _confirm = null;
            return;
        }
        if (_confirm is not null) Sheet.Children.Remove(_confirm);
        var cancel = new SecondaryButton { Title = T("accountEditorCancel") };
        cancel.Click += (_, _) => _model?.CancelDelete();
        var delete = new SecondaryButton { Title = T("accountEditorDeleteConfirmAction"), Destructive = true };
        delete.Click += async (_, _) =>
        {
            if (_model is null) return;
            await _model.ConfirmDelete();
            // The last profile gone: a blank form is what is left to show.
            if (_model.SelectedId is null) PushForm();
        };
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = Tokens.Spacing.Sm, HorizontalAlignment = HorizontalAlignment.Right, Children = { cancel, delete } };
        var card = new Border
        {
            Width = 300, Padding = new Thickness(Tokens.Spacing.Lg), BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(Tokens.Radius.Md),
            HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
        };
        ThemeTint.BindBrush(card, Border.BackgroundProperty, "Panel");
        ThemeTint.BindBrush(card, Border.BorderBrushProperty, "Hairline");
        card.Child = new StackPanel
        {
            Spacing = Tokens.Spacing.Md,
            Children =
            {
                new AppText { Text = T("accountEditorDeleteConfirmTitle"), Size = 13, Weight = Tokens.Weight.Bold },
                new AppText { Text = T("accountEditorDeleteConfirmMessage", pending.Label), Size = 11, Tone = AppTextTone.Secondary },
                buttons,
            },
        };
        var overlay = new Grid { Background = new SolidColorBrush(Color.FromArgb(102, 0, 0, 0)), Children = { card } };
        Grid.SetRowSpan(overlay, 5);
        AutomationProperties.SetAutomationId(overlay, "delete-confirm");
        _confirm = overlay;
        Sheet.Children.Add(overlay);
    }
}
