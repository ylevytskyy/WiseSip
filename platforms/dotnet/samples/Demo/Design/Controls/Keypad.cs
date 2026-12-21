using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Layout;
using Demo.Core.Design;

namespace Demo.Design;

/// <summary>Raised with the character of the key that was pressed.</summary>
public sealed class KeyPressedEventArgs(string key) : EventArgs
{
    public string Key { get; } = key;
}

/// <summary>The twelve keys of a telephone (components.tsx Keypad): round keys of KeySize, gaps 9 and 14, letters tracked by 1.</summary>
public class Keypad : StackPanel
{
    public static readonly StyledProperty<double> KeySizeProperty = AvaloniaProperty.Register<Keypad, double>(nameof(KeySize), 52);

    private static readonly (string Key, string Letters)[][] Rows =
    [
        [("1", " "), ("2", "ABC"), ("3", "DEF")],
        [("4", "GHI"), ("5", "JKL"), ("6", "MNO")],
        [("7", "PQRS"), ("8", "TUV"), ("9", "WXYZ")],
        [("*", ""), ("0", "+"), ("#", "")],
    ];

    static Keypad() => KeySizeProperty.Changed.AddClassHandler<Keypad>((k, _) => k.Build());

    public Keypad()
    {
        Spacing = 9;
        HorizontalAlignment = HorizontalAlignment.Center;
        Build();
    }

    public double KeySize { get => GetValue(KeySizeProperty); set => SetValue(KeySizeProperty, value); }

    /// <summary>A key was pressed (the TS onKey).</summary>
    public event EventHandler<KeyPressedEventArgs>? KeyPressed;

    private void Build()
    {
        Children.Clear();
        foreach (var row in Rows)
        {
            var line = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 14 };
            foreach (var (key, letters) in row) line.Children.Add(Key(key, letters));
            Children.Add(line);
        }
    }

    private PressableScale Key(string key, string letters)
    {
        var content = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        content.Children.Add(new AppText
        {
            Text = key, Size = KeySize * 0.42, Weight = Tokens.Weight.Medium, Rounded = true, HorizontalAlignment = HorizontalAlignment.Center,
            Margin = new Thickness(0, 0, 0, letters != "" ? -1 : 0),
        });
        if (letters != "")
            content.Children.Add(new AppText
            {
                Text = letters, Size = KeySize * 0.16, Weight = Tokens.Weight.Semibold, Tone = AppTextTone.Secondary, Tracking = 1,
                HorizontalAlignment = HorizontalAlignment.Center,
            });
        var button = new PressableScale
        {
            Width = KeySize, Height = KeySize, CornerRadius = new CornerRadius(KeySize / 2), BorderThickness = new Thickness(1), Content = content,
        };
        ThemeTint.BindBrush(button, TemplatedControl.BackgroundProperty, "ControlFill");
        ThemeTint.BindBrush(button, TemplatedControl.BorderBrushProperty, "Hairline");
        AutomationProperties.SetName(button, key);
        button.Click += (_, _) => KeyPressed?.Invoke(this, new KeyPressedEventArgs(key));
        return button;
    }
}
