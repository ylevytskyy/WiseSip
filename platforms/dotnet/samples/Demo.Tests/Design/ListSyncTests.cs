using System.Collections.ObjectModel;
using System.ComponentModel;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Threading;
using Demo.Mvvm;
using Xunit;

namespace Demo.Tests.Design;

public class ListSyncTests
{
    private sealed record Item(string Id, int Value);

    private static ObservableCollection<Item> Target(params Item[] items) => new(items);

    private static string[] Ids(IEnumerable<Item> items) => items.Select(i => i.Id).ToArray();

    [Fact(DisplayName = "an unchanged item stays the same object and raises no change")]
    public void UnchangedStays()
    {
        var a = new Item("a", 1);
        var target = Target(a, new Item("b", 2));
        var changes = 0;
        target.CollectionChanged += (_, _) => changes++;
        ListSync.Update(target, [new Item("a", 1), new Item("b", 2)], i => i.Id);
        Assert.Same(a, target[0]);
        Assert.Equal(0, changes);
    }

    [Fact(DisplayName = "a changed record replaces the item in place")]
    public void ChangedReplaces()
    {
        var target = Target(new Item("a", 1), new Item("b", 2), new Item("c", 3));
        var actions = new List<System.Collections.Specialized.NotifyCollectionChangedAction>();
        target.CollectionChanged += (_, e) => actions.Add(e.Action);
        ListSync.Update(target, [new Item("a", 1), new Item("b", 20), new Item("c", 3)], i => i.Id);
        Assert.Equal(20, target[1].Value);
        Assert.Equal([System.Collections.Specialized.NotifyCollectionChangedAction.Replace], actions);
    }

    [Fact(DisplayName = "an added key is inserted and a removed key removed")]
    public void AddsAndRemoves()
    {
        var target = Target(new Item("a", 1), new Item("b", 2), new Item("c", 3));
        ListSync.Update(target, [new Item("a", 1), new Item("x", 9), new Item("c", 3)], i => i.Id);
        Assert.Equal(["a", "x", "c"], Ids(target));
        ListSync.Update(target, [new Item("c", 3)], i => i.Id);
        Assert.Equal(["c"], Ids(target));
        ListSync.Update(target, [], i => i.Id);
        Assert.Empty(target);
    }

    [Fact(DisplayName = "the order follows the source")]
    public void OrderFollowsTheSource()
    {
        var a = new Item("a", 1);
        var b = new Item("b", 2);
        var c = new Item("c", 3);
        var target = Target(a, b, c);
        ListSync.Update(target, [c, new Item("n", 0), a], i => i.Id);
        Assert.Equal(["c", "n", "a"], Ids(target));
        Assert.Same(c, target[0]);
        Assert.Same(a, target[2]);
    }

    [AvaloniaFact(DisplayName = "an unchanged item keeps its container in a list control")]
    public void ContainerSurvives()
    {
        var target = Target(new Item("a", 1), new Item("b", 2));
        var list = new ListBox { ItemsSource = target };
        var window = new Window { Width = 200, Height = 200, Content = list };
        window.Show();
        Dispatcher.UIThread.RunJobs();
        var first = list.ContainerFromIndex(0);
        var second = list.ContainerFromIndex(1);
        Assert.NotNull(first);
        ListSync.Update(target, [new Item("a", 1), new Item("b", 3), new Item("c", 4)], i => i.Id);
        Dispatcher.UIThread.RunJobs();
        Assert.Same(first, list.ContainerFromIndex(0));
        Assert.Equal(3, list.ItemCount);
        window.Close();
        _ = second;
    }

    private sealed class Source : INotifyPropertyChanged
    {
        private IReadOnlyList<Item> _items = [];
        public event PropertyChangedEventHandler? PropertyChanged;
        public IReadOnlyList<Item> Items
        {
            get => _items;
            set { _items = value; PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Items))); }
        }
    }

    [Fact(DisplayName = "a SyncedList follows the property of its owner")]
    public void SyncedListFollows()
    {
        var owner = new Source { Items = [new Item("a", 1)] };
        var list = new SyncedList<Item, string>(i => i.Id);
        using var follow = list.Follow(owner, nameof(Source.Items), () => owner.Items);
        Assert.Equal(["a"], Ids(list.Items));
        owner.Items = [new Item("a", 1), new Item("b", 2)];
        Assert.Equal(["a", "b"], Ids(list.Items));
    }
}
