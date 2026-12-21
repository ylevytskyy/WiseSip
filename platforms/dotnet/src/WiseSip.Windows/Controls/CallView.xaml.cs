using System.ComponentModel;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace WiseSip.Windows;

/// <summary>
/// A call on the screen: the remote picture (or the remote's name), the state as text, the controls and a keypad. It holds
/// no logic: <see cref="CallViewModel"/> does. Written from the WinUI 3 documentation and never compiled or run.
/// </summary>
public sealed partial class CallView : UserControl
{
    private readonly CallViewModel _model;
    private readonly DispatcherTimer _clock = new() { Interval = TimeSpan.FromSeconds(1) };
    private readonly Call _call;
    private readonly Flyout _keypad = new() { Placement = FlyoutPlacementMode.Top };

    public CallView(Call call, Phone? phone = null)
    {
        InitializeComponent();
        _call = call;
        _model = new CallViewModel(call, phone);
        Caller.Text = _model.Remote;
        Initial.Text = _model.Remote.Length > 0 ? char.ToUpperInvariant(_model.Remote[0]).ToString() : "?";
        Remote.Call = call;
        _keypad.Content = BuildKeypad();
        _keypad.Closed += (_, _) => _model.CloseKeypad();
        _model.PropertyChanged += (_, e) => Refresh(e.PropertyName);
        _clock.Tick += (_, _) => _model.Tick();
        Loaded += (_, _) => _clock.Start();
        Unloaded += (_, _) => { _clock.Stop(); _model.Dispose(); };
        Refresh(null);
    }

    private void Refresh(string? changed)
    {
        State.Text = _model.StateText;
        Error.Text = _model.ErrorText ?? "";
        if (changed is null or nameof(CallViewModel.Buttons)) Controls.ItemsSource = _model.Buttons;
        bool video = _call.HasVideo && _call.State == CallState.Active && !_call.IsRemoteOnHold;
        Remote.Visibility = video ? Visibility.Visible : Visibility.Collapsed;
        Avatar.Visibility = video ? Visibility.Collapsed : Visibility.Visible;
        if (_model.ShowsKeypad && !_keypad.IsOpen) _keypad.ShowAt(Controls);
    }

    private Grid BuildKeypad()
    {
        var grid = new Grid { RowSpacing = 8, ColumnSpacing = 8 };
        for (int i = 0; i < 3; i++) grid.ColumnDefinitions.Add(new ColumnDefinition());
        for (int i = 0; i < 4; i++) grid.RowDefinitions.Add(new RowDefinition());
        string[] keys = { "1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#" };
        for (int i = 0; i < keys.Length; i++)
        {
            var key = new Button { Content = keys[i], Width = 48, Height = 40, Command = _model.SendDigitCommand, CommandParameter = keys[i] };
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(key, $"Key {keys[i]}");
            Grid.SetColumn(key, i % 3);
            Grid.SetRow(key, i / 3);
            grid.Children.Add(key);
        }
        return grid;
    }
}
