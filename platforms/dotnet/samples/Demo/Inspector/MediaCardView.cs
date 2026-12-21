using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Design;

namespace Demo.Inspector;

/// <summary>No call: what a call would carry (QualityCards.tsx MediaCard, Swift MediaCard).</summary>
public class MediaCardView : Card
{
    private readonly Row _video = new("video.fill", "Cyan");
    private readonly Row _audio = new("waveform", "Violet");
    private readonly Row _source = new("square.grid.3x3.fill", "Green");
    private readonly AppText _note = new() { Size = 10.5, Tone = AppTextTone.Tertiary, Margin = new Thickness(0, 2, 8, 0) };

    public MediaCardView()
    {
        Padding = new Thickness(11);
        _note.LineHeight = 13;
        Child = new StackPanel { Spacing = 8, Children = { _video, _audio, _source, _note } };
        Update(true);
    }

    /// <summary>Fills the rows in the current language; synthetic is the test pattern and tone, else the camera and microphone.</summary>
    public void Update(bool synthetic)
    {
        _video.Set(Strings.T("inspectorMediaVideo"), "H.264 · 640×480 · 15 fps");
        _audio.Set(Strings.T("inspectorMediaAudio"), "G.711 · 8 kHz");
        _source.Symbol = synthetic ? "square.grid.3x3.fill" : "camera.fill";
        _source.Set(Strings.T("inspectorMediaSource"), Strings.T(synthetic ? "inspectorMediaSourceSynthetic" : "inspectorMediaSourceDevices"));
        _note.Text = Strings.T("inspectorMediaIdleNote");
    }

    private sealed class Row : Grid
    {
        private readonly Icon _icon;
        private readonly AppText _name = new() { Size = 11.5, Tone = AppTextTone.Secondary, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(8, 0, 0, 2) };
        private readonly AppText _value = new() { Size = 11.5, Weight = Tokens.Weight.Medium, Lines = 1, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(8, 0, 0, 2) };

        public Row(string symbol, string tint)
        {
            ColumnDefinitions = new ColumnDefinitions("22,Auto,*,Auto");
            _icon = new Icon { Symbol = symbol, Size = 10, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
            ThemeTint.BindBrush(_icon, Icon.ForegroundProperty, tint);
            var box = new Border { Width = 22, Height = 22, CornerRadius = new CornerRadius(6), Child = _icon };
            ThemeTint.Bind(box, Border.BackgroundProperty, tint, 0.15);
            Children.Add(box);
            Grid.SetColumn(_name, 1);
            Children.Add(_name);
            // The flexible gap between name and value: at least 4 (spacing.xxs) between two gaps of 8.
            ColumnDefinitions[2].MinWidth = 4;
            Grid.SetColumn(_value, 3);
            Children.Add(_value);
        }

        // camera.fill is not in the icon table (iconTable in icons.tsx has no entry, the web draws no glyph): no icon, as there.
        public string Symbol { set => _icon.Symbol = IconTable.Names.Contains(value) ? value : null; }

        public void Set(string name, string value)
        {
            _name.Text = name;
            _value.Text = value;
        }
    }
}
