using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Core.View.Stage;
using Demo.Design;
using CallPhase = Demo.Core.CallPhase;
using CallMode = Demo.Core.CallMode;
using CorePeer = Demo.Core.Kit.Peer;

namespace Demo.Stage;

/// <summary>
/// CallTiles.tsx: a tile for each active call, once two or more have video (Swift CallTilesView); the focus call's tile has a ring
/// and a star. The tiles are laid out by <see cref="TileLayouts.TileLayout"/> for the room this view has.
/// </summary>
public partial class CallTilesView : UserControl
{
    private static readonly double[] Hues = [0.58, 0.08, 0.35, 0.8];

    private PhoneModelObserver? _observer;
    private string _signature = "";

    public CallTilesView()
    {
        InitializeComponent();
        StageFollow.State(this, o =>
        {
            _observer = o;
            Refresh();
        });
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
        };
        DetachedFromVisualTree += (_, _) => Loc.Instance.PropertyChanged -= OnLanguage;
    }

    private void OnLanguage(object? sender, System.ComponentModel.PropertyChangedEventArgs e) => Refresh();

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == BoundsProperty) Refresh();
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var call = _observer.State.Call;
        var size = Bounds.Size;
        var tiles = call.Tiles
            .Select((tile, index) => (Row: call.Rows.FirstOrDefault(r => r.Id == tile.Id), Index: index, tile.HasPicture))
            .Where(t => t.Row is not null)
            .ToList();
        var layout = TileLayouts.TileLayout(tiles.Count, (size.Width, size.Height));
        var parts = tiles.Select(t => $"{t.Row!.Id}|{t.Row.Peer}|{t.Row.AccountLabel}|{t.Row.Video}|{t.Row.Mode}|{t.Row.RemoteHeld}|{t.Row.Phase}|{t.HasPicture}|{t.Row.Id == call.FocusId}|{t.Index}");
        var signature = $"{size.Width:0.##}x{size.Height:0.##}|{layout.Columns}|{layout.Tile.Width}x{layout.Tile.Height}|{Strings.T("callsModePrivate")}|{string.Join(";", parts)}";
        if (signature == _signature) return;
        _signature = signature;
        Lines.Children.Clear();
        if (size.Width <= 0) return;
        for (var start = 0; start < tiles.Count; start += layout.Columns)
        {
            var line = new StackPanel { Orientation = Orientation.Horizontal, Spacing = TileLayouts.TileGap, HorizontalAlignment = HorizontalAlignment.Center };
            foreach (var (row, index, hasPicture) in tiles.Skip(start).Take(layout.Columns))
                line.Children.Add(Tile(row!, index, hasPicture, row!.Id == call.FocusId, layout.Tile.Width, layout.Tile.Height));
            Lines.Children.Add(line);
        }
    }

    private static Control Tile(global::Demo.Core.View.CallRowView row, int index, bool hasPicture, bool isFocus, double width, double height)
    {
        var peer = new CorePeer(row.Peer);
        var (chipKey, chipTone) = CallChips.StatusChip(row);
        var chipText = Strings.T(chipKey);
        var shown = hasPicture && row.Video && row.Mode != CallMode.Held && !row.RemoteHeld;
        var grid = new Grid { ClipToBounds = true };
        if (shown)
        {
            grid.Children.Add(Picture(index, height));
        }
        else
        {
            var avatar = new Border
            {
                HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
                Child = new Avatar { Peer = row.Peer, Size = Math.Max(28, Math.Min(width, height) * 0.38) },
            };
            AutomationProperties.SetAutomationId(avatar, "tile-avatar");
            grid.Children.Add(avatar);
        }

        var name = new AppText { Text = peer.Name, Size = 12, Weight = Tokens.Weight.Semibold, Lines = 1, Foreground = Brushes.White };
        var account = new AppText { Text = row.AccountLabel, Size = 10, Lines = 1, Foreground = new SolidColorBrush(Color.FromArgb(191, 255, 255, 255)) };
        grid.Children.Add(new Border
        {
            HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Bottom, Margin = new Thickness(6),
            MaxWidth = width - 12, Padding = new Thickness(8, 4), CornerRadius = new CornerRadius(8), Background = new SolidColorBrush(Color.FromArgb(153, 0, 0, 0)),
            Child = new StackPanel { Spacing = 1, Children = { name, account } },
        });
        grid.Children.Add(new Border
        {
            HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(6),
            Padding = new Thickness(7, 3), CornerRadius = new CornerRadius(999), Background = new SolidColorBrush(Color.FromArgb(204, 0, 0, 0)),
            Child = new Chip { Text = chipText, Tint = chipTone.ToString() },
        });
        if (isFocus)
        {
            var star = new Border
            {
                HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(6),
                Padding = new Thickness(6), CornerRadius = new CornerRadius(999), Background = new SolidColorBrush(Color.FromArgb(153, 0, 0, 0)),
                Child = new Icon { Symbol = "star.fill", Size = 12 },
            };
            ThemeTint.BindBrush((Icon)star.Child, Icon.ForegroundProperty, "Cyan");
            AutomationProperties.SetAutomationId(star, "focus-star");
            grid.Children.Add(star);
        }
        var ring = new Border
        {
            IsHitTestVisible = false, CornerRadius = new CornerRadius(Tokens.Radius.Md), BorderThickness = new Thickness(isFocus ? 2.5 : 1),
        };
        if (isFocus) ThemeTint.BindBrush(ring, Border.BorderBrushProperty, "Cyan");
        else ring.BorderBrush = new SolidColorBrush(Color.FromArgb(46, 255, 255, 255)); // rgba(255,255,255,0.18)
        grid.Children.Add(ring);

        var tile = new Border
        {
            Width = width, Height = height, CornerRadius = new CornerRadius(Tokens.Radius.Md), ClipToBounds = true,
            Background = new SolidColorBrush(Color.FromArgb(140, 0, 0, 0)), // rgba(0,0,0,0.55)
            Child = grid,
        };
        AutomationProperties.SetAutomationId(tile, "call-tile");
        AutomationProperties.SetName(tile, $"{peer.Name}, {row.AccountLabel}, {chipText}");
        return tile;
    }

    /// <summary>The stand-in far-end picture of a preview call: a big digit on a vertical gradient (Swift PhoneModel.previewPicture, 640x480).</summary>
    private static Control Picture(int index, double height)
    {
        var hue = Hues[index % 4];
        var (r1, g1, b1) = Avatar.Hsb(hue, 0.6, 0.9);
        var (r2, g2, b2) = Avatar.Hsb(hue, 0.8, 0.35);
        var font = height * 220 / 480;
        var digit = new AppText
        {
            Text = (index + 1).ToString(System.Globalization.CultureInfo.InvariantCulture), Size = font, Weight = Tokens.Weight.Bold,
            Foreground = new SolidColorBrush(Color.FromArgb(217, 255, 255, 255)), // rgba(255,255,255,0.85)
            HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
        };
        digit.FontWeight = FontWeight.ExtraBold;
        digit.LineHeight = font * 1.2;
        return new Border
        {
            Background = new LinearGradientBrush
            {
                StartPoint = new RelativePoint(0.5, 0, RelativeUnit.Relative),
                EndPoint = new RelativePoint(0.5, 1, RelativeUnit.Relative),
                GradientStops = [new GradientStop(Color.FromRgb(r1, g1, b1), 0), new GradientStop(Color.FromRgb(r2, g2, b2), 1)],
            },
            Child = digit,
        };
    }
}
