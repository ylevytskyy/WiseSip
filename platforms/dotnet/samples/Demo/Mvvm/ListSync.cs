using System.Collections.ObjectModel;
using System.ComponentModel;

namespace Demo.Mvvm;

/// <summary>
/// View state is rebuilt as a new record after every change, so a list bound straight to it would rebuild its containers (and lose
/// hover and scroll position) each time. <see cref="Update"/> brings an ObservableCollection to the source with the fewest changes.
/// </summary>
public static class ListSync
{
    /// <summary>
    /// Makes target equal to source, in the source's order: an item with the same key and an equal value is left alone (same
    /// object, no event), an item whose record differs is replaced at its place, a new key is inserted, a missing key removed.
    /// Keys must be unique within the source.
    /// </summary>
    public static void Update<T, TKey>(ObservableCollection<T> target, IReadOnlyList<T> source, Func<T, TKey> key) where TKey : notnull
    {
        for (var i = 0; i < source.Count; i++)
        {
            var item = source[i];
            var k = key(item);
            if (i < target.Count && EqualityComparer<TKey>.Default.Equals(key(target[i]), k))
            {
                if (!EqualityComparer<T>.Default.Equals(target[i], item)) target[i] = item;
                continue;
            }
            var found = -1;
            for (var j = i + 1; j < target.Count; j++)
                if (EqualityComparer<TKey>.Default.Equals(key(target[j]), k))
                {
                    found = j;
                    break;
                }
            if (found < 0)
            {
                target.Insert(i, item);
                continue;
            }
            target.Move(found, i);
            if (!EqualityComparer<T>.Default.Equals(target[i], item)) target[i] = item;
        }
        while (target.Count > source.Count) target.RemoveAt(target.Count - 1);
    }
}

/// <summary>
/// An ObservableCollection kept in step with a source list. Bind a list control's ItemsSource to <see cref="Items"/>;
/// <see cref="Follow"/> re-reads the source whenever its owner raises PropertyChanged for the property.
/// </summary>
public sealed class SyncedList<T, TKey> where TKey : notnull
{
    private readonly Func<T, TKey> _key;

    public SyncedList(Func<T, TKey> key) => _key = key;

    public ObservableCollection<T> Items { get; } = [];

    public void Update(IReadOnlyList<T> source) => ListSync.Update(Items, source, _key);

    /// <summary>Updates now and after each change of the owner's property; disposing stops.</summary>
    public IDisposable Follow(INotifyPropertyChanged owner, string property, Func<IReadOnlyList<T>> read)
    {
        void OnChanged(object? sender, PropertyChangedEventArgs e)
        {
            if (e.PropertyName == property || string.IsNullOrEmpty(e.PropertyName)) Update(read());
        }
        Update(read());
        owner.PropertyChanged += OnChanged;
        return new Release(() => owner.PropertyChanged -= OnChanged);
    }

    private sealed class Release(Action release) : IDisposable
    {
        public void Dispose() => release();
    }
}
