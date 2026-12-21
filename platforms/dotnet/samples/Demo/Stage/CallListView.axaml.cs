using System.ComponentModel;
using Avalonia.Controls;
using Avalonia.Layout;
using Demo.Core.L10n;
using Demo.Design;
using Demo.Core.Model;
using Demo.Core.View;

namespace Demo.Stage;

/// <summary>Every account's call, one card each, with the Merge calls button above them when two or more can join (Swift CallListView).</summary>
public partial class CallListView : UserControl
{
    private PhoneModelObserver? _observer;
    private readonly Dictionary<string, CallRowView> _rows = [];
    private RowButton? _merge;
    private string? _mergeTitle;

    public CallListView()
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

    private void OnLanguage(object? sender, PropertyChangedEventArgs e) => Refresh();

    private void Refresh()
    {
        if (_observer is null) return;
        var call = _observer.State.Call;
        var actions = _observer.Actions;

        var wantMerge = call.CanMerge;
        var title = Strings.T("callsActionMerge");
        if (!wantMerge || _mergeTitle != title)
        {
            if (_merge is not null) Column.Children.Remove(_merge);
            _merge = null;
        }
        if (wantMerge && _merge is null)
        {
            _mergeTitle = title;
            _merge = new RowButton("arrow.triangle.merge", title, "Cyan", regular: true) { HorizontalAlignment = HorizontalAlignment.Center };
            Column.Children.Insert(0, _merge);
        }
        if (_merge is not null) _merge.OnPress = () => actions.Merge();

        var ids = call.Rows.Select(r => r.Id).ToHashSet();
        foreach (var gone in _rows.Keys.Where(id => !ids.Contains(id)).ToList())
        {
            Column.Children.Remove(_rows[gone]);
            _rows.Remove(gone);
        }
        var index = _merge is null ? 0 : 1;
        foreach (var row in call.Rows)
        {
            if (!_rows.TryGetValue(row.Id, out var view))
            {
                view = new CallRowView();
                _rows[row.Id] = view;
                Column.Children.Insert(index, view);
            }
            else if (Column.Children.IndexOf(view) != index)
            {
                Column.Children.Remove(view);
                Column.Children.Insert(index, view);
            }
            view.Show(row, actions);
            index++;
        }
    }
}
