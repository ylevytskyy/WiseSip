using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Styling;
using Demo.Core;
using Demo.Core.Design;
using Demo.Design;

namespace Demo.Editor;

/// <summary>
/// The hairline of the sheet. The in-app capture the pictures come from draws a SwiftUI Divider as a bright rule: white in the flat dark
/// look (white at 0.18 under the list), the hairline colour otherwise (AccountEditor.tsx "rule" and "listRule").
/// </summary>
public class EditorRule : Border
{
    public static readonly StyledProperty<bool> IsVerticalProperty = AvaloniaProperty.Register<EditorRule, bool>(nameof(IsVertical));
    public static readonly StyledProperty<bool> IsListProperty = AvaloniaProperty.Register<EditorRule, bool>(nameof(IsList));

    private IDisposable? _hairline;

    static EditorRule()
    {
        IsVerticalProperty.Changed.AddClassHandler<EditorRule>((r, _) => r.Shape());
        IsListProperty.Changed.AddClassHandler<EditorRule>((r, _) => r.Paint());
    }

    public EditorRule()
    {
        IsHitTestVisible = false;
        ActualThemeVariantChanged += (_, _) => Paint();
        Shape();
    }

    public bool IsVertical { get => GetValue(IsVerticalProperty); set => SetValue(IsVerticalProperty, value); }

    /// <summary>The rule under the list (fainter in the flat dark look).</summary>
    public bool IsList { get => GetValue(IsListProperty); set => SetValue(IsListProperty, value); }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        Paint();
    }

    private void Shape()
    {
        if (IsVertical)
        {
            Width = 1;
            ClearValue(HeightProperty);
        }
        else
        {
            Height = 1;
            ClearValue(WidthProperty);
        }
    }

    private void Paint()
    {
        _hairline?.Dispose();
        _hairline = null;
        if (Surface.GetIsFlat(this) && ActualThemeVariant == ThemeVariant.Dark)
            Background = IsList ? new SolidColorBrush(Color.FromArgb(46, 255, 255, 255)) : Brushes.White;
        else
            _hairline = ThemeTint.BindBrush(this, BackgroundProperty, "Hairline");
    }
}

/// <summary>
/// AccountEditor.tsx Field: a 31 high well (input fill, radius 8) with a faint edge (the primary at 0.05, red on error), the symbol in a
/// 14 wide box in tertiary grey, the input after it, the error under it; the label above is a 10 px caption on a 12 line.
/// </summary>
public class EditorField : Decorator
{
    public static readonly StyledProperty<string?> LabelProperty = AvaloniaProperty.Register<EditorField, string?>(nameof(Label));
    public static readonly StyledProperty<string?> SymbolProperty = AvaloniaProperty.Register<EditorField, string?>(nameof(Symbol));
    public static readonly StyledProperty<string?> ErrorProperty = AvaloniaProperty.Register<EditorField, string?>(nameof(Error));
    public static readonly StyledProperty<Control?> ContentProperty = AvaloniaProperty.Register<EditorField, Control?>(nameof(Content));

    private readonly AppText _label = new() { Size = 10, Tone = AppTextTone.Secondary, IsVisible = false, LineHeight = 12 };
    private readonly AppText _error = new() { Size = 10, IsVisible = false };
    private readonly Border _box = new() { Height = 31, CornerRadius = new CornerRadius(8) };
    private readonly Border _outline = new() { CornerRadius = new CornerRadius(8), BorderThickness = new Thickness(1), IsHitTestVisible = false };
    private readonly Panel _iconBox = new() { Width = 14, IsVisible = false, VerticalAlignment = VerticalAlignment.Center };
    private readonly Icon _icon = new() { Size = 12, HorizontalAlignment = HorizontalAlignment.Center };
    private readonly Panel _slot = new() { VerticalAlignment = VerticalAlignment.Center };
    private IDisposable? _edge;

    public EditorField()
    {
        ThemeTint.BindBrush(_error, AppText.ForegroundProperty, "Red");
        ThemeTint.BindBrush(_icon, Icon.ForegroundProperty, "Tertiary");
        ThemeTint.BindBrush(_box, Border.BackgroundProperty, "Input");
        _iconBox.Children.Add(_icon);
        var row = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*"), Margin = new Thickness(Tokens.Spacing.Sm - 1, 0) };
        Grid.SetColumn(_slot, 1);
        row.Children.Add(_iconBox);
        row.Children.Add(_slot);
        _box.Child = new Grid { Children = { row, _outline } };
        Child = new StackPanel { Spacing = Tokens.Spacing.Xxs, Children = { _label, _box, _error } };
        FollowEdge();
    }

    public string? Label { get => GetValue(LabelProperty); set => SetValue(LabelProperty, value); }

    public string? Symbol { get => GetValue(SymbolProperty); set => SetValue(SymbolProperty, value); }

    public string? Error { get => GetValue(ErrorProperty); set => SetValue(ErrorProperty, value); }

    [Avalonia.Metadata.Content]
    public Control? Content { get => GetValue(ContentProperty); set => SetValue(ContentProperty, value); }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == LabelProperty)
        {
            _label.Text = Label;
            _label.IsVisible = !string.IsNullOrEmpty(Label);
        }
        else if (change.Property == SymbolProperty)
        {
            _icon.Symbol = Symbol;
            var has = !string.IsNullOrEmpty(Symbol);
            _iconBox.IsVisible = has;
            _slot.Margin = has ? new Thickness(Tokens.Spacing.Xs, 0, 0, 0) : default;
        }
        else if (change.Property == ErrorProperty)
        {
            _error.Text = Error;
            _error.IsVisible = !string.IsNullOrEmpty(Error);
            FollowEdge();
        }
        else if (change.Property == ContentProperty)
        {
            _slot.Children.Clear();
            if (Content is { } content) _slot.Children.Add(content);
        }
    }

    private void FollowEdge()
    {
        _edge?.Dispose();
        _edge = string.IsNullOrEmpty(Error)
            ? ThemeTint.Bind(_outline, Border.BorderBrushProperty, "Primary", 0.05)
            : ThemeTint.BindBrush(_outline, Border.BorderBrushProperty, "Red");
    }
}

/// <summary>A button with no chrome and no press effect (a TS Pressable): it draws its content only.</summary>
public class EditorPlainButton : Button
{
    public EditorPlainButton()
    {
        Padding = default;
        BorderThickness = default;
        Background = Brushes.Transparent;
        Focusable = false;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
    }

    protected override Type StyleKeyOverride => typeof(ContentControl);
}

/// <summary>AccountEditor.tsx Switch: 32 by 19, the knob 15 at 2 (off) or 15 (on); drawn at 0.45 when it cannot be changed.</summary>
public sealed class EditorSwitch : EditorPlainButton
{
    public EditorSwitch(bool on, bool enabled, string label, Action<bool> change)
    {
        var track = new Border { Width = 32, Height = 19, CornerRadius = new CornerRadius(9.5), VerticalAlignment = VerticalAlignment.Center };
        ThemeTint.Bind(track, Border.BackgroundProperty, "Primary", on ? 0.32 : 0.16);
        track.Child = new Border
        {
            Width = 15, Height = 15, CornerRadius = new CornerRadius(7.5), Background = new SolidColorBrush(Color.FromRgb(205, 205, 208)),
            HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(on ? 15 : 2, 0, 0, 0),
        };
        Content = track;
        IsEnabled = enabled;
        Opacity = enabled ? 1 : 0.45;
        AutomationProperties.SetName(this, label);
        Click += (_, _) => change(!on);
    }
}

/// <summary>AccountEditor.tsx Segment (UDP | TCP): a 200 wide well with a 1 px edge, the chosen one lit with the primary at 0.3.</summary>
public sealed class TransportSegment : Border
{
    private readonly Border[] _faces = new Border[2];
    private readonly IDisposable?[] _fill = new IDisposable?[2];
    private Transport _value = Transport.Udp;

    public TransportSegment()
    {
        CornerRadius = new CornerRadius(6);
        ThemeTint.BindBrush(this, BackgroundProperty, "Input");
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,*"), Margin = new Thickness(2) };
        var outline = new Border { CornerRadius = new CornerRadius(6), BorderThickness = new Thickness(1), IsHitTestVisible = false };
        ThemeTint.BindBrush(outline, Border.BorderBrushProperty, "Hairline");
        var titles = new[] { ("UDP", Transport.Udp), ("TCP", Transport.Tcp) };
        for (var i = 0; i < 2; i++)
        {
            var (title, transport) = titles[i];
            _faces[i] = new Border { Height = 18, CornerRadius = new CornerRadius(5), Child = new AppText { Text = title, Size = 13, Weight = Tokens.Weight.Semibold, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center } };
            var button = new EditorPlainButton { Content = _faces[i] };
            AutomationProperties.SetName(button, title);
            button.Click += (_, _) => Chosen?.Invoke(transport);
            Grid.SetColumn(button, i);
            grid.Children.Add(button);
        }
        Child = new Grid { Children = { grid, outline } };
        Show(Transport.Udp);
    }

    /// <summary>The user chose a transport.</summary>
    public event Action<Transport>? Chosen;

    /// <summary>On a phone the segment is 32 high, not 18 (AccountEditor.tsx Segment narrow).</summary>
    public bool Tall
    {
        set
        {
            foreach (var face in _faces) face.Height = value ? 32 : 18;
        }
    }

    public void Show(Transport value)
    {
        _value = value;
        for (var i = 0; i < 2; i++)
        {
            _fill[i]?.Dispose();
            _fill[i] = (i == 0 ? Transport.Udp : Transport.Tcp) == _value
                ? ThemeTint.Bind(_faces[i], Border.BackgroundProperty, "Primary", 0.3)
                : null;
            if (_fill[i] is null) _faces[i].Background = Brushes.Transparent;
        }
    }
}
