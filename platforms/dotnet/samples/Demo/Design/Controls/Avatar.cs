using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using CorePeer = Demo.Core.Kit.Peer;

namespace Demo.Design;

/// <summary>A round picture of a peer: initials on a colour of its own, or a figure for a number (components.tsx Avatar).</summary>
public class Avatar : Border
{
    public static readonly StyledProperty<string?> PeerProperty = AvaloniaProperty.Register<Avatar, string?>(nameof(Peer));
    public static readonly StyledProperty<double> SizeProperty = AvaloniaProperty.Register<Avatar, double>(nameof(Size), 96);

    static Avatar()
    {
        PeerProperty.Changed.AddClassHandler<Avatar>((a, _) => a.Apply());
        SizeProperty.Changed.AddClassHandler<Avatar>((a, _) => a.Apply());
    }

    public Avatar()
    {
        BorderThickness = new Thickness(1);
        BorderBrush = new SolidColorBrush(Color.FromArgb(46, 255, 255, 255)); // rgba(255,255,255,0.18)
        HorizontalAlignment = HorizontalAlignment.Left;
        VerticalAlignment = VerticalAlignment.Top;
        Apply();
    }

    /// <summary>The raw far end (a SIP address or number), as the TS Peer is built from it.</summary>
    public string? Peer { get => GetValue(PeerProperty); set => SetValue(PeerProperty, value); }

    public double Size { get => GetValue(SizeProperty); set => SetValue(SizeProperty, value); }

    /// <summary>The Swift Color(hue:saturation:brightness:) of the TS hsb(), channels rounded.</summary>
    public static (byte R, byte G, byte B) Hsb(double h, double s, double v)
    {
        double F(double n)
        {
            var k = (n + h * 6) % 6;
            return v - v * s * Math.Max(0, Math.Min(Math.Min(k, 4 - k), 1));
        }
        byte Channel(double c) => (byte)Math.Floor(c * 255 + 0.5);
        return (Channel(F(5)), Channel(F(3)), Channel(F(1)));
    }

    private void Apply()
    {
        Width = Size;
        Height = Size;
        CornerRadius = new CornerRadius(Size / 2);
        var peer = new CorePeer(Peer ?? "");
        var (r, g, b) = Hsb(peer.Hue, 0.55, 0.85);
        Background = new LinearGradientBrush
        {
            StartPoint = new RelativePoint(0.5, 0, RelativeUnit.Relative),
            EndPoint = new RelativePoint(0.5, 1, RelativeUnit.Relative),
            GradientStops = [new GradientStop(Color.FromRgb(r, g, b), 0), new GradientStop(Color.FromArgb(140, r, g, b), 1)],
        };
        var initials = peer.Initials;
        Child = initials == ""
            ? new Icon { Symbol = "person.fill", Size = Size * 0.46, Foreground = Brushes.White, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center }
            : new AppText
            {
                Text = initials, Size = Size * 0.38, Weight = Tokens.Weight.Semibold, Rounded = true, Foreground = Brushes.White,
                HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
            };
    }
}
