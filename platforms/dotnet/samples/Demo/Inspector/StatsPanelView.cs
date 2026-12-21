using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Core.View;
using Demo.Core.View.Inspector;
using Demo.Design;

namespace Demo.Inspector;

/// <summary>The running call in numbers (QualityCards.tsx StatsPanel, Swift StatsPanel): charts, then the counters.</summary>
public class StatsPanelView : StackPanel
{
    private readonly SparkTile _videoOut = new();
    private readonly SparkTile _frames = new();
    private readonly SparkTile _audioIn = new();
    private readonly SparkTile _loss = new();
    private readonly Card _counterCard = new() { Padding = new Thickness(9) };
    private readonly StackPanel _counterRows = new() { Spacing = 4 };
    private readonly List<CounterRow> _counters = [];
    private bool? _video;
    private bool? _hasCounters;

    public StatsPanelView()
    {
        Spacing = 8;
        AutomationProperties.SetAutomationId(this, "stats-panel");
        _counterCard.Child = _counterRows;
    }

    public void Update(StatsView stats, bool video)
    {
        if (_video != video || _hasCounters != (stats.Counters is not null)) Rebuild(video, stats.Counters is not null);
        var latest = stats.Rates.Count > 0 ? stats.Rates[^1] : null;
        IReadOnlyList<ChartPoint> Line(Func<RatePoint, double> pick) => stats.Rates.Select(r => new ChartPoint(r.Second, pick(r))).ToList();

        if (video)
        {
            _videoOut.Update(Strings.T("inspectorStatVideoOut"), latest is null ? "–" : Figure.Fixed(latest.VideoKbitOut, 0), Strings.T("inspectorUnitKbitPerSec"), "Cyan", Line(r => r.VideoKbitOut));
            _frames.Update(Strings.T("inspectorStatFramesInOut"), latest is null ? "–" : Figure.Fixed(latest.FpsIn, 0) + " · " + Figure.Fixed(latest.FpsOut, 0), Strings.T("inspectorUnitFps"), "Violet", Line(r => r.FpsIn), Line(r => r.FpsOut));
        }
        _audioIn.Update(Strings.T("inspectorStatAudioIn"), latest is null ? "–" : Figure.Fixed(latest.AudioPacketsIn, 0), Strings.T("inspectorUnitPktPerSec"), "Green", Line(r => r.AudioPacketsIn));
        _loss.Update(Strings.T("inspectorStatAudioLoss"), stats.TotalLossPercent is { } loss ? Figure.Fixed(loss, 1) : "–", Strings.T("inspectorUnitPercent"), (stats.TotalLossPercent ?? 0) > 2 ? "Red" : "Amber", Line(r => r.LossPercent));

        if (stats.Counters is { } c)
        {
            var rows = new List<(string Name, string[] Values)>
            {
                (Strings.T("inspectorCounterAudioPackets"), ["↑ " + c.AudioRtpSent, "↓ " + c.AudioRtpReceived, Strings.T("inspectorCounterLost", c.AudioRtpLost)]),
            };
            if (video)
            {
                rows.Add((Strings.T("inspectorCounterVideoPackets"), ["↑ " + c.VideoRtpSent, "↓ " + c.VideoRtpReceived]));
                rows.Add((Strings.T("inspectorCounterPictures"), [Strings.T("inspectorCounterEnc", c.VideoFramesEncoded), Strings.T("inspectorCounterDec", c.VideoFramesDecoded)]));
                rows.Add((Strings.T("inspectorCounterKeyframesPli"), [Strings.T("inspectorCounterKey", c.VideoKeyframesSent), "↑ " + c.VideoPliSent, "↓ " + c.VideoPliReceived]));
                rows.Add((Strings.T("inspectorCounterVideoSent"), [InspectorMath.FormatBytes(c.VideoBytesSent)]));
            }
            for (var i = 0; i < rows.Count; i++) _counters[i].Set(rows[i].Name, rows[i].Values);
        }
    }

    private void Rebuild(bool video, bool hasCounters)
    {
        _video = video;
        _hasCounters = hasCounters;
        Children.Clear();
        if (video) Children.Add(Pair(_videoOut, _frames));
        Children.Add(Pair(_audioIn, _loss));
        _counters.Clear();
        _counterRows.Children.Clear();
        if (hasCounters)
        {
            for (var i = 0; i < (video ? 5 : 1); i++)
            {
                var row = new CounterRow();
                _counters.Add(row);
                _counterRows.Children.Add(row);
            }
            Children.Add(_counterCard);
        }
    }

    // Two tiles of equal width with a gap of 8 (flex 1 each).
    private static Grid Pair(Control left, Control right)
    {
        (left.Parent as Panel)?.Children.Remove(left);
        (right.Parent as Panel)?.Children.Remove(right);
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,8,*") };
        grid.Children.Add(left);
        Grid.SetColumn(right, 2);
        grid.Children.Add(right);
        return grid;
    }

    private sealed class CounterRow : Grid
    {
        private readonly AppText _name = new() { Size = 10.5, Tone = AppTextTone.Secondary, Lines = 1, VerticalAlignment = VerticalAlignment.Center };
        private readonly StackPanel _values = new() { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };

        public CounterRow()
        {
            ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto");
            _name.LineHeight = 13;
            ColumnDefinitions[1].MinWidth = 20;
            Children.Add(_name);
            Grid.SetColumn(_values, 2);
            Children.Add(_values);
        }

        public void Set(string name, string[] values)
        {
            _name.Text = name;
            while (_values.Children.Count > values.Length) _values.Children.RemoveAt(_values.Children.Count - 1);
            while (_values.Children.Count < values.Length)
                _values.Children.Add(new AppText { Size = 10.5, Weight = Tokens.Weight.Medium, Digits = true, Lines = 1, LineHeight = 13 });
            for (var i = 0; i < values.Length; i++) ((AppText)_values.Children[i]).Text = values[i];
        }
    }
}
