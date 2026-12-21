using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Templates;
using Avalonia.Input.Platform;
using Avalonia.Layout;
using Demo.Core;
using Demo.Core.Design;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Mvvm;

namespace Demo.Inspector;

/// <summary>A button with no chrome that only draws its content (TS Pressable); disabled it draws at 0.3.</summary>
public class PlainButton : Button
{
    public PlainButton()
    {
        Padding = new Thickness(0);
        BorderThickness = new Thickness(0);
        Focusable = false;
        HorizontalContentAlignment = HorizontalAlignment.Center;
        VerticalContentAlignment = VerticalAlignment.Center;
    }

    protected override Type StyleKeyOverride => typeof(ContentControl);
}

/// <summary>
/// Swift EventLogView (EventsLog.tsx): the phone's events with their count, Copy and Clear, newest last. Shown on its own it needs
/// <see cref="Show"/>, <see cref="Actions"/> and <see cref="Clipboard"/>; inside the inspector those come from the model. The rows go
/// through <see cref="ListSync"/>, so a scrolled log keeps its offset while a new second ticks in.
/// </summary>
public partial class EventsLogView : UserControl
{
    private readonly SyncedList<LogEntryView, int> _entries = new(e => e.Id);
    private IReadOnlyList<LogEntryView> _log = [];

    public EventsLogView()
    {
        InitializeComponent();
        Rows.ItemsSource = _entries.Items;
        Rows.ItemTemplate = new FuncDataTemplate<LogEntryView>((entry, _) => entry is null ? null : Row(entry));
        CopyButton.Click += (_, _) => _ = CopyAsync();
        ClearButton.Click += (_, _) => Actions?.ClearLog();
        Show([]);
    }

    /// <summary>What the trash button calls (the model's actions).</summary>
    public IActions? Actions { get; set; }

    /// <summary>Where Copy puts the text; null is the system clipboard of the window this view is in.</summary>
    public IClipboardService? Clipboard { get; set; }

    /// <summary>Shows the log: the count, the buttons (off while it is empty) and the rows.</summary>
    public void Show(IReadOnlyList<LogEntryView> log)
    {
        _log = log;
        Count.Text = log.Count.ToString(System.Globalization.CultureInfo.InvariantCulture);
        foreach (var button in new[] { CopyButton, ClearButton })
        {
            button.IsEnabled = log.Count > 0;
            button.Opacity = log.Count > 0 ? 1 : 0.3;
        }
        _entries.Update(log);
    }

    /// <summary>A report line is long: the event's words stay, its counters go to the call report (Swift LogRow.text).</summary>
    public static string LogText(string text)
    {
        var cut = text.IndexOf(": ENDED ", StringComparison.Ordinal);
        return cut < 0 ? text : text[..cut];
    }

    // Swift logText: one line per event, its time and its whole text (the report line too).
    private async Task CopyAsync()
    {
        var text = string.Join("\n", _log.Select(e => e.Time + " " + e.Text));
        await ClipboardCopy.Put(this, Clipboard, text);
    }

    private static (string Symbol, string Tint, double Size) Look(LogKind kind) => kind switch
    {
        LogKind.Registration => ("antenna.radiowaves.left.and.right", "Green", 9),
        LogKind.Call => ("phone.fill", "Cyan", 9),
        LogKind.Hold => ("pause.fill", "Amber", 9),
        LogKind.Warning => ("exclamationmark.triangle.fill", "Amber", 9),
        LogKind.Error => ("xmark.octagon.fill", "Red", 9),
        _ => ("circle.fill", "Gray", 5),
    };

    private static Control Row(LogEntryView entry)
    {
        var (symbol, tint, size) = Look(entry.Kind);
        var icon = new Icon { Symbol = symbol, Size = size };
        ThemeTint.BindBrush(icon, Icon.ForegroundProperty, tint);
        var time = new AppText { Text = entry.Time, Size = 9.5, Mono = true, Tone = AppTextTone.Tertiary, Tracking = 0.1, LineHeight = 12 };
        var text = new AppText { Text = LogText(entry.Text), Size = 11.5, LineHeight = 14 };
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("12,*"), VerticalAlignment = VerticalAlignment.Top };
        grid.Children.Add(new Border { Width = 12, Height = 14, VerticalAlignment = VerticalAlignment.Top, Child = new Panel { Children = { icon } } });
        icon.HorizontalAlignment = HorizontalAlignment.Center;
        icon.VerticalAlignment = VerticalAlignment.Center;
        var words = new StackPanel { Children = { text, time } };
        Grid.SetColumn(words, 1);
        words.Margin = new Thickness(7, 0, 0, 0);
        grid.Children.Add(words);
        return grid;
    }
}
