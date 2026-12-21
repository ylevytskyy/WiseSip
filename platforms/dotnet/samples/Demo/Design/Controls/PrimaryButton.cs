using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Presenters;
using Avalonia.Controls.Templates;
using Avalonia.Data;
using Avalonia.Layout;
using Avalonia.Media;

namespace Demo.Design.Controls;

/// <summary>
/// A button that gives way a little under the pointer and is drawn at 0.45 when disabled (design/components.tsx PressableScale, the
/// disabled opacity of the two buttons). It draws nothing of its own: the face is its content.
/// </summary>
public abstract class PressableButton : Button
{
    protected PressableButton()
    {
        Padding = default;
        BorderThickness = default;
        Background = Brushes.Transparent;
        HorizontalAlignment = HorizontalAlignment.Stretch;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        Template = new FuncControlTemplate<Button>((_, _) => new ContentPresenter { [!ContentPresenter.ContentProperty] = new TemplateBinding(ContentProperty) });
    }

    protected override Type StyleKeyOverride => typeof(Button);

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == IsEnabledProperty || change.Property == IsPressedProperty) Press();
    }

    private void Press()
    {
        Opacity = !IsEnabled ? 0.45 : IsPressed ? 0.8 : 1;
        RenderTransform = IsEnabled && IsPressed ? new ScaleTransform(0.93, 0.93) : null;
    }
}

/// <summary>The brand-gradient action button, 34 high (design/components.tsx PrimaryButton). Click is the Button's.</summary>
public class PrimaryButton : PressableButton
{
    public static readonly StyledProperty<string?> TitleProperty = AvaloniaProperty.Register<PrimaryButton, string?>(nameof(Title));
    public static readonly StyledProperty<string?> SymbolProperty = AvaloniaProperty.Register<PrimaryButton, string?>(nameof(Symbol));

    private readonly Icon _icon = new() { Size = 12, Foreground = Brushes.White, IsVisible = false };
    private readonly AppText _text = new() { Size = 13, Weight = Demo.Core.Design.Tokens.Weight.Semibold, Foreground = Brushes.White };

    public PrimaryButton()
    {
        var face = new Border
        {
            Height = 34,
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(12, 0),
            Child = new StackPanel
            {
                Orientation = Orientation.Horizontal, Spacing = 6, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
                Children = { _icon, _text },
            },
        };
        face.Bind(Border.BackgroundProperty, face.GetResourceObservable("Brush.Brand"));
        Content = face;
    }

    public string? Title { get => GetValue(TitleProperty); set => SetValue(TitleProperty, value); }

    public string? Symbol { get => GetValue(SymbolProperty); set => SetValue(SymbolProperty, value); }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == TitleProperty)
        {
            _text.Text = Title;
            AutomationProperties.SetName(this, Title);
        }
        else if (change.Property == SymbolProperty)
        {
            _icon.Symbol = Symbol;
            _icon.IsVisible = !string.IsNullOrEmpty(Symbol);
        }
    }
}
