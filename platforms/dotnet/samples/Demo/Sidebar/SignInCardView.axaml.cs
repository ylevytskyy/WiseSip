using System.ComponentModel;
using System.Globalization;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Design.Controls;

namespace Demo.Sidebar;

/// <summary>
/// Swift SignInCard: User, Password, Server and Port (each edit is one SetSignIn call, the echo of the state is not sent back), the
/// UDP/TCP picker, the saved-profile chips (with two or more profiles), the refusal, Register or "Connecting... Cancel", and Manage
/// Accounts. Return in Server or Port registers when the form can.
/// </summary>
public partial class SignInCardView : UserControl
{
    private PhoneModelObserver? _observer;
    private bool _echo;
    private IReadOnlyList<SignInProfileView>? _shownProfiles;
    private string? _shownSelected;
    private bool _shownBusy;
    private PressableScale? _udp;
    private PressableScale? _tcp;

    public SignInCardView()
    {
        InitializeComponent();
        Edit(User, s => s.User, v => new SignInFields(User: v));
        Edit(Password, s => s.Password, v => new SignInFields(Password: v));
        Edit(Server, s => s.Server, v => new SignInFields(Server: v));
        Edit(Port, s => s.PortText, v => new SignInFields(PortText: v));
        Face(User, false);
        Face(Password, false);
        Face(Server, false);
        Face(Port, true);
        foreach (var box in new[] { Server, Port }) box.KeyDown += OnSubmit;
        ThemeTint.BindBrush(TransportFill, Border.BackgroundProperty, "Input");
        ThemeTint.BindBrush(TransportOutline, Border.BorderBrushProperty, "Hairline");
        _udp = Segment("UDP", 0, false);
        _tcp = Segment("TCP", 1, true);
        Register.Click += (_, _) => _observer?.Actions.Register();
        Cancel.Click += (_, _) => _observer?.Actions.CancelRegister();
        Manage.Click += (_, _) => _observer?.Actions.OpenAccountEditor();
        ActualThemeVariantChanged += (_, _) => Refresh();
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_observer is not null) _observer.PropertyChanged -= OnChanged;
        _observer = DataContext as PhoneModelObserver;
        if (_observer is not null) _observer.PropertyChanged += OnChanged;
        Refresh();
    }

    private void OnChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PhoneModelObserver.State)) Refresh();
    }

    // The text the user edits is one call of SetSignIn; the state's echo of it is not sent back.
    private void Edit(TextBox box, Func<SignInView, string> current, Func<string, SignInFields> fields) =>
        box.PropertyChanged += (_, e) =>
        {
            if (e.Property != TextBox.TextProperty || _echo || _observer is null) return;
            var text = box.Text ?? "";
            if (text != current(_observer.State.SignIn)) _observer.Actions.SetSignIn(fields(text));
        };

    // Swift submit(): Return in Server or Port registers when the form can.
    private void OnSubmit(object? sender, KeyEventArgs e)
    {
        if (e.Key != Key.Enter || _observer is null) return;
        var form = _observer.State.SignIn;
        if (form.CanRegister && !form.Busy) _observer.Actions.Register();
        e.Handled = true;
    }

    // font({ size: 13, digits }) of the TS Input, with the AppText measured rules (a TextBox is not an AppText).
    private static void Face(TextBox box, bool digits)
    {
        box.FontSize = 13;
        box.FontWeight = AppTextMetrics.WeightOf(Tokens.Weight.Regular);
        TextElement.SetFontVariations(box, FontVariationSettings.Parse("opsz=" + AppTextMetrics.OpticalSize(13).ToString(CultureInfo.InvariantCulture)));
        box.LetterSpacing = AppTextMetrics.SpacingCorrection(13, Tokens.Weight.Regular);
        box.LineHeight = AppTextMetrics.LineHeight(13);
        if (digits) box.FontFeatures = FontFeatureCollection.Parse("tnum");
    }

    // One button of the transport picker: 26 high, the selected one primary at 0.3.
    private PressableScale Segment(string text, int column, bool tcp)
    {
        var label = new AppText { Text = text, Size = 13, Weight = Tokens.Weight.Semibold, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
        var button = new PressableScale { Height = 26, CornerRadius = new CornerRadius(5), Content = label };
        AutomationProperties.SetName(button, text);
        Grid.SetColumn(button, column);
        button.Click += (_, _) => _observer?.Actions.SetSignIn(new SignInFields(Tcp: tcp));
        TransportSegments.Children.Add(button);
        return button;
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var form = _observer.State.SignIn;
        var busy = form.Busy;
        _echo = true;
        Sync(User, form.User);
        Sync(Password, form.Password);
        Sync(Server, form.Server);
        Sync(Port, form.PortText);
        _echo = false;
        foreach (var box in new[] { User, Password, Server, Port }) box.IsReadOnly = busy;
        NoneOn.IsVisible = form.NoneOn;
        Failure.IsVisible = !string.IsNullOrEmpty(form.Failure);
        FailureText.Text = form.Failure;
        Register.IsVisible = !busy;
        Register.IsEnabled = form.CanRegister;
        Cancel.IsVisible = busy;
        _udp!.IsEnabled = _tcp!.IsEnabled = !busy;
        Select(_udp, !form.Tcp);
        Select(_tcp, form.Tcp);
        if (_shownProfiles is null || _shownSelected != form.SelectedProfileId || _shownBusy != busy || !_shownProfiles.SequenceEqual(form.Profiles))
            RebuildProfiles(form);
    }

    private static void Sync(TextBox box, string value)
    {
        if ((box.Text ?? "") != value) box.Text = value;
    }

    private static void Select(PressableScale segment, bool selected)
    {
        if (selected) ThemeTint.Bind(segment, BackgroundProperty, "Primary", 0.3);
        else segment.Background = Brushes.Transparent;
    }

    // The saved profiles as chips (two or more): the selected one has a violet border and the hover fill.
    private void RebuildProfiles(SignInView form)
    {
        _shownProfiles = form.Profiles;
        _shownSelected = form.SelectedProfileId;
        _shownBusy = form.Busy;
        Profiles.Children.Clear();
        Profiles.IsVisible = form.Profiles.Count > 1;
        if (form.Profiles.Count <= 1) return;
        foreach (var profile in form.Profiles)
        {
            var selected = profile.Id == form.SelectedProfileId;
            var fill = new Border { CornerRadius = new CornerRadius(999) };
            var outline = new Border { CornerRadius = new CornerRadius(999), BorderThickness = new Thickness(1), IsHitTestVisible = false };
            if (selected)
            {
                ThemeTint.BindBrush(fill, Border.BackgroundProperty, "CardHover");
                ThemeTint.Bind(outline, Border.BorderBrushProperty, "Violet", 0.45);
            }
            else
            {
                ThemeTint.BindBrush(fill, Border.BackgroundProperty, "ControlFill");
                ThemeTint.BindBrush(outline, Border.BorderBrushProperty, "Hairline");
            }
            var text = new AppText { Text = profile.Label, Size = 12, Weight = selected ? Tokens.Weight.Semibold : Tokens.Weight.Regular, Lines = 1, Margin = new Thickness(9, 6), VerticalAlignment = VerticalAlignment.Center };
            var chip = new PressableScale { IsEnabled = !form.Busy, Content = new Grid { Children = { fill, text, outline } } };
            AutomationProperties.SetName(chip, profile.Label);
            var id = profile.Id;
            chip.Click += (_, _) => _observer?.Actions.SelectSignInProfile(id);
            Profiles.Children.Add(chip);
        }
    }
}
