using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;

namespace Demo.Design.Controls;

/// <summary>
/// A labelled container for an input, with an optional leading symbol and error line (design/components.tsx Field): the box is at
/// least 30 high, input fill, 8 radius, a hairline border (red on error); the label and the error are 10 px captions 4 away.
/// </summary>
public class FieldBox : Decorator
{
    public static readonly StyledProperty<string?> LabelProperty = AvaloniaProperty.Register<FieldBox, string?>(nameof(Label));
    public static readonly StyledProperty<string?> SymbolProperty = AvaloniaProperty.Register<FieldBox, string?>(nameof(Symbol));
    public static readonly StyledProperty<string?> ErrorProperty = AvaloniaProperty.Register<FieldBox, string?>(nameof(Error));
    public static readonly StyledProperty<Control?> ContentProperty = AvaloniaProperty.Register<FieldBox, Control?>(nameof(Content));

    private readonly AppText _label = new() { Size = 10, Tone = AppTextTone.Secondary, IsVisible = false };
    private readonly AppText _error = new() { Size = 10, IsVisible = false };
    private readonly Border _box = new() { MinHeight = 30, CornerRadius = new CornerRadius(8) };
    // The border is its own layer over the fill, as CSS paints it (Avalonia's own border stops the fill half way in).
    private readonly Border _outline = new() { CornerRadius = new CornerRadius(8), BorderThickness = new Thickness(1), IsHitTestVisible = false };
    private readonly Panel _iconBox = new() { Width = 14, IsVisible = false, VerticalAlignment = VerticalAlignment.Center };
    private readonly Icon _icon = new() { Size = 11, HorizontalAlignment = HorizontalAlignment.Center };
    private readonly Panel _slot = new() { VerticalAlignment = VerticalAlignment.Center };
    private IDisposable? _borderBinding;

    public FieldBox()
    {
        _error.Bind(AppText.ForegroundProperty, _error.GetResourceObservable("Brush.Red"));
        _icon.Bind(Icon.ForegroundProperty, _icon.GetResourceObservable("Brush.Tertiary"));
        _iconBox.Children.Add(_icon);
        _box.Bind(Border.BackgroundProperty, _box.GetResourceObservable("Brush.Input"));
        var row = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*"), Margin = new Thickness(9, 1) };
        Grid.SetColumn(_slot, 1);
        row.Children.Add(_iconBox);
        row.Children.Add(_slot);
        _box.Child = new Grid { Children = { row, _outline } };
        Child = new StackPanel { Spacing = 4, Children = { _label, _box, _error } };
        FollowBorder();
    }

    public string? Label { get => GetValue(LabelProperty); set => SetValue(LabelProperty, value); }

    /// <summary>The SF Symbol of the leading icon (11 px in a 14 wide box).</summary>
    public string? Symbol { get => GetValue(SymbolProperty); set => SetValue(SymbolProperty, value); }

    public string? Error { get => GetValue(ErrorProperty); set => SetValue(ErrorProperty, value); }

    /// <summary>The input.</summary>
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
            _slot.Margin = has ? new Thickness(6, 0, 0, 0) : default;
        }
        else if (change.Property == ErrorProperty)
        {
            _error.Text = Error;
            _error.IsVisible = !string.IsNullOrEmpty(Error);
            FollowBorder();
        }
        else if (change.Property == ContentProperty)
        {
            _slot.Children.Clear();
            if (Content is { } content) _slot.Children.Add(content);
        }
    }

    private void FollowBorder()
    {
        _borderBinding?.Dispose();
        _borderBinding = _outline.Bind(Border.BorderBrushProperty, _outline.GetResourceObservable(string.IsNullOrEmpty(Error) ? "Brush.Hairline" : "Brush.Red"));
    }
}
