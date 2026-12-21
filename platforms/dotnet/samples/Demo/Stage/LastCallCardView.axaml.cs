using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input.Platform;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Core.View.Stage;
using Demo.Design;
using Demo.Inspector;
using CorePeer = Demo.Core.Kit.Peer;

namespace Demo.Stage;

/// <summary>
/// How the last call went: who, the outcome and a line under it, the Report button of an answered call and, while it is on, the
/// call report as a table of counters (AudioCallView.tsx LastCall, LastCallCard, CallReport). With a PhoneModelObserver as
/// DataContext it follows State.Recents.Records[0] and State.Call.LastReport; without one, Record and Report are set by hand.
/// A new call starts with the report closed (the TS keys the view by the call).
/// </summary>
public partial class LastCallCardView : UserControl
{
    public static readonly StyledProperty<RecentView?> RecordProperty = AvaloniaProperty.Register<LastCallCardView, RecentView?>(nameof(Record));
    public static readonly StyledProperty<string?> ReportProperty = AvaloniaProperty.Register<LastCallCardView, string?>(nameof(Report));

    private PhoneModelObserver? _observer;
    private bool _showReport;
    private int? _shownFor;
    private IDisposable? _tint;

    static LastCallCardView()
    {
        RecordProperty.Changed.AddClassHandler<LastCallCardView>((v, _) => v.Refresh());
        ReportProperty.Changed.AddClassHandler<LastCallCardView>((v, _) => v.Refresh());
    }

    public LastCallCardView()
    {
        InitializeComponent();
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
            Refresh();
        };
        DetachedFromVisualTree += (_, _) => Loc.Instance.PropertyChanged -= OnLanguage;
    }

    /// <summary>The newest call of the session; null shows nothing.</summary>
    public RecentView? Record { get => GetValue(RecordProperty); set => SetValue(RecordProperty, value); }

    /// <summary>The Core's report line of the last answered call.</summary>
    public string? Report { get => GetValue(ReportProperty); set => SetValue(ReportProperty, value); }

    /// <summary>Puts text on the system clipboard (Copy of the report); defaults to the clipboard of the window the card is in.</summary>
    public IClipboardService? Clipboard { get; set; }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_observer is not null) _observer.PropertyChanged -= OnChanged;
        _observer = DataContext as PhoneModelObserver;
        if (_observer is not null) _observer.PropertyChanged += OnChanged;
        FollowObserver();
    }

    private void OnChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PhoneModelObserver.State)) FollowObserver();
    }

    private void OnLanguage(object? sender, PropertyChangedEventArgs e) => Refresh();

    private void FollowObserver()
    {
        if (_observer is null) return;
        Record = _observer.State.Recents.Records.FirstOrDefault();
        Report = _observer.State.Call.LastReport;
    }

    private async Task CopyAsync(string line)
    {
        await ClipboardCopy.Put(this, Clipboard, line);
    }

    private void Refresh()
    {
        var record = Record;
        if (record is null)
        {
            Card.IsVisible = false;
            ReportCard.IsVisible = false;
            _shownFor = null;
            return;
        }
        if (_shownFor != record.Id)
        {
            _shownFor = record.Id;
            _showReport = false;
        }
        var peer = new CorePeer(record.Peer);
        var (title, line, tint) = record.Outcome switch
        {
            CallOutcome.Answered a => (Strings.T("stageLastCallEnded"), Strings.T("stageLastCallLasted", StageClock.FormatClock(a.Seconds)), null),
            CallOutcome.Missed => (Strings.T("stageLastCallMissed"), Strings.T("stageLastCallMissedSubtitle"), "Red"),
            CallOutcome.Declined => (Strings.T("stageLastCallDeclined"), Strings.T("stageLastCallDeclinedSubtitle"), "Amber"),
            CallOutcome.Cancelled => (Strings.T("stageLastCallCancelled"), Strings.T("stageLastCallCancelledSubtitle"), null),
            CallOutcome.Failed f => (Strings.T("stageLastCallFailed"), f.Why, "Amber"),
            _ => throw new InvalidOperationException("unknown outcome"),
        };
        Face.Peer = record.Peer;
        Title.Text = title;
        _tint?.Dispose();
        _tint = null;
        if (tint is not null) _tint = ThemeTint.BindBrush(Title, TextBlock.ForegroundProperty, tint);
        PeerName.Text = peer.Name;
        Line.Text = line;
        Card.IsVisible = true;

        // Swift reportIsOfLastCall: the report is of the last call only when that call was answered.
        var report = record.Outcome is CallOutcome.Answered && !string.IsNullOrEmpty(Report) ? Report : null;
        if (report is null)
        {
            ReportSlot.Content = null;
            ReportCard.IsVisible = false;
            return;
        }
        ReportSlot.Content ??= new SmallButton(Strings.T("stageReportButton"), "list.bullet.rectangle", () =>
        {
            _showReport = !_showReport;
            Refresh();
        });
        ((SmallButton)ReportSlot.Content).Retitle(Strings.T("stageReportButton"));
        ReportCard.IsVisible = _showReport;
        if (!_showReport) return;
        CopySlot.Content = new SmallButton(Strings.T("stageReportCopy"), "doc.on.doc", () => _ = CopyAsync(report));
        Counters.Children.Clear();
        foreach (var (key, value) in ReportFields(report))
        {
            var row = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto") };
            row.Children.Add(new AppText { Text = key, Size = 11, Tone = AppTextTone.Secondary, Lines = 1 });
            var number = new AppText { Text = value, Size = 11, Weight = Tokens.Weight.Medium, Digits = true, Margin = new Thickness(6, 0, 0, 0) };
            Grid.SetColumn(number, 1);
            row.Children.Add(number);
            Counters.Children.Add(row);
        }
    }

    /// <summary>The Core's report line ("ENDED reason=local-bye duration=2.0 ...") as its key=value pairs, underscores read as spaces (Swift ReportView.fields).</summary>
    internal static IEnumerable<(string Key, string Value)> ReportFields(string line)
    {
        foreach (var part in line.Split(' '))
        {
            var at = part.IndexOf('=', StringComparison.Ordinal);
            if (at > 0 && at < part.Length - 1) yield return (part[..at].Replace('_', ' '), part[(at + 1)..]);
        }
    }
}

/// <summary>A bordered small button with a symbol (AudioCallView.tsx SmallButton): 24 high, radius 8, the control fill and a hairline.</summary>
internal sealed class SmallButton : PressableScale
{
    private readonly AppText _text = new() { Size = 11, Weight = Tokens.Weight.Medium };

    public SmallButton(string title, string symbol, Action onPress)
    {
        HorizontalAlignment = HorizontalAlignment.Right;
        VerticalAlignment = VerticalAlignment.Center;
        _text.Text = title;
        AutomationProperties.SetName(this, title);
        var outline = new Border { CornerRadius = new CornerRadius(8), BorderThickness = new Thickness(1), IsHitTestVisible = false };
        var face = new Border { Height = 24, CornerRadius = new CornerRadius(8) };
        face.Bind(Border.BackgroundProperty, face.GetResourceObservable("Brush.ControlFill"));
        outline.Bind(Border.BorderBrushProperty, outline.GetResourceObservable("Brush.Hairline"));
        // 1 border + 8 padding either side; the border is its own layer over the fill, as CSS paints it.
        face.Child = new Grid
        {
            Children =
            {
                new StackPanel
                {
                    Orientation = Orientation.Horizontal, Spacing = 4, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(9, 0),
                    Children = { new Icon { Symbol = symbol, Size = 11, VerticalAlignment = VerticalAlignment.Center }, _text },
                },
                outline,
            },
        };
        Content = face;
        Click += (_, _) => onPress();
    }

    public void Retitle(string title)
    {
        _text.Text = title;
        AutomationProperties.SetName(this, title);
    }
}
