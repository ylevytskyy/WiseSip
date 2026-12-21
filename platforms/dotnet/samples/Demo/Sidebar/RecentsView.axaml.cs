using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Templates;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Shell;
using Demo.Mvvm;

namespace Demo.Sidebar;

/// <summary>
/// The calls of this session, newest first (Recents.tsx): the header with its missed count, the empty line, and a row per call
/// that redials it while no account has a call. The rows are kept in place by id, so hover and scroll survive a notification.
/// </summary>
public partial class RecentsView : UserControl
{
    private readonly SyncedList<RecentView, int> _records = new(r => r.Id);
    private PhoneModelObserver? _observer;
    private IDisposable? _follow;

    public RecentsView()
    {
        InitializeComponent();
        Rows.ItemTemplate = new FuncDataTemplate<RecentView>((record, _) => record is null ? null : new RecentRow(record, Redial), true);
        Rows.ItemsSource = _records.Items;
        Loc.Instance.PropertyChanged += OnLanguage;
        DetachedFromVisualTree += (_, _) => Loc.Instance.PropertyChanged -= OnLanguage;
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
            Refresh();
        };
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_observer is not null) _observer.PropertyChanged -= OnChanged;
        _follow?.Dispose();
        _follow = null;
        _observer = DataContext as PhoneModelObserver;
        if (_observer is { } observer)
        {
            observer.PropertyChanged += OnChanged;
            _follow = _records.Follow(observer, nameof(PhoneModelObserver.State), () => observer.State.Recents.Records);
        }
        Refresh();
    }

    private void OnChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PhoneModelObserver.State)) Refresh();
    }

    // The words of a row are taken when it is built: a new language builds them again.
    private void OnLanguage(object? sender, PropertyChangedEventArgs e)
    {
        Rows.ItemsSource = null;
        Rows.ItemsSource = _records.Items;
        Refresh();
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var state = _observer.State;
        var recents = state.Recents;
        Header.Trailing = recents.MissedCount > 0 ? Strings.T("recentsMissedCount", recents.MissedCount) : null;
        Empty.IsVisible = recents.Records.Count == 0;
        Scroll.IsVisible = recents.Records.Count > 0;
        // A press redials only while no account has a call.
        Rows.IsEnabled = ViewStates.IsCallIdle(state.Call);
    }

    /// <summary>RecentRow of Recents.tsx: the outcome icon, the peer and "outcome · time", the call kind in a faint white.</summary>
    // A redial from the sidebar panel hands the window to the stage (Shell.tsx narrowActions.redial).
    private void Redial(int id)
    {
        var observer = _observer;
        ShellState.Close(this);
        observer?.Actions.Redial(id);
    }

    private sealed class RecentRow : PressableScale
    {
        public RecentRow(RecentView record, Action<int> redial)
        {
            AutomationProperties.SetAutomationId(this, "recent-row");
            Padding = new Thickness(Tokens.Spacing.Sm, 5);
            CornerRadius = new CornerRadius(Tokens.Radius.Sm);
            var outgoing = record.Direction == Direction.Outgoing;
            var (symbol, tint, text) = record.Outcome switch
            {
                CallOutcome.Answered a => (outgoing ? "arrow.up.right" : "arrow.down.left", "Secondary", CallClock.Format(a.Seconds)),
                CallOutcome.Missed => ("phone.arrow.down.left", "Red", Strings.T("recentsOutcomeMissed")),
                CallOutcome.Declined => ("phone.down", "Amber", Strings.T("recentsOutcomeDeclined")),
                CallOutcome.Cancelled => ("arrow.up.right", "Secondary", Strings.T("recentsOutcomeCancelled")),
                CallOutcome.Failed f => ("exclamationmark.triangle", "Amber", f.Why),
                _ => throw new InvalidOperationException("unknown outcome"),
            };
            var icon = new Icon { Symbol = symbol, Size = 11, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
            ThemeTint.BindBrush(icon, Icon.ForegroundProperty, tint);
            var name = new AppText { Text = new Peer(record.Peer).Name, Size = 12.5, Weight = Tokens.Weight.Medium, Lines = 1 };
            if (record.Outcome is CallOutcome.Missed) ThemeTint.BindBrush(name, AppText.ForegroundProperty, "Red");
            var detail = new AppText { Text = text + " · " + record.Time, Size = 10.5, Tone = AppTextTone.Secondary, Lines = 1 };
            var kind = new Icon { Symbol = record.Video ? "video.fill" : "phone.fill", Size = 11, Foreground = new SolidColorBrush(Color.FromArgb(51, 255, 255, 255)), VerticalAlignment = VerticalAlignment.Center };
            var texts = new StackPanel { Margin = new Thickness(Tokens.Spacing.Sm, 0), VerticalAlignment = VerticalAlignment.Center, Children = { name, detail } };
            var box = new Panel { Width = 16, VerticalAlignment = VerticalAlignment.Center, Children = { icon } };
            var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("16,*,Auto") };
            Grid.SetColumn(texts, 1);
            Grid.SetColumn(kind, 2);
            grid.Children.Add(box);
            grid.Children.Add(texts);
            grid.Children.Add(kind);
            Content = grid;
            var id = record.Id;
            Click += (_, _) => redial(id);
        }
    }
}
