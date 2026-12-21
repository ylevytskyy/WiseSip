using System.ComponentModel;
using Avalonia.Data;
using Avalonia.Data.Converters;
using Avalonia.Markup.Xaml;
using Demo.Core.L10n;
using Demo.Launch;

namespace Demo.Design;

/// <summary>
/// The live localizer for bindings: <c>this[key]</c> is <see cref="Strings.T"/> in the current language and raises
/// <c>Item[]</c> (and <see cref="Language"/>) when the language changes, so {loc:T key} text updates without being recreated.
/// </summary>
public sealed class Loc : INotifyPropertyChanged
{
    public static Loc Instance { get; } = new();

    public event PropertyChangedEventHandler? PropertyChanged;

    public string this[string key] => Strings.T(key);

    public Language Language => Strings.GetLanguage();

    /// <summary>Follows the launch: its language sets the localizer now and on every change. Disposing stops following.</summary>
    public static IDisposable Bind(AppLaunch launch)
    {
        void Apply()
        {
            if (Strings.GetLanguage() == launch.Language) return;
            Strings.SetLanguage(launch.Language);
            Instance.Raise();
        }
        void OnChanged(object? sender, PropertyChangedEventArgs e)
        {
            if (e.PropertyName == nameof(AppLaunch.Language)) Apply();
        }
        Strings.SetLanguage(launch.Language);
        Instance.Raise();
        launch.PropertyChanged += OnChanged;
        return new Release(() => launch.PropertyChanged -= OnChanged);
    }

    private void Raise()
    {
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs("Item[]"));
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Language)));
    }

    private sealed class Release(Action release) : IDisposable
    {
        public void Dispose() => release();
    }
}

/// <summary>
/// <c>{loc:T key}</c> and <c>{loc:T key, Arg0={Binding ..}, Arg1=.., Arg2=..}</c>: the text of a key in the current language, live.
/// The arguments fill %@, %d and %lld in order (<see cref="Strings.T"/>).
/// </summary>
public sealed class TExtension(string key) : MarkupExtension
{
    public string Key { get; } = key;

    [AssignBinding]
    public BindingBase? Arg0 { get; set; }

    [AssignBinding]
    public BindingBase? Arg1 { get; set; }

    [AssignBinding]
    public BindingBase? Arg2 { get; set; }

    public override object ProvideValue(IServiceProvider serviceProvider)
    {
        var args = new[] { Arg0, Arg1, Arg2 }.Where(a => a is not null).Cast<BindingBase>().ToList();
        if (args.Count == 0) return new Binding($"[{Key}]") { Source = Loc.Instance, Mode = BindingMode.OneWay };
        // The first part is the language: it only makes the whole text re-evaluate when the language changes.
        var multi = new MultiBinding
        {
            Mode = BindingMode.OneWay,
            Converter = new FuncMultiValueConverter<object?, string>(values => Strings.T(Key, values.Skip(1).Select(Plain).ToArray())),
        };
        multi.Bindings.Add(new Binding(nameof(Loc.Language)) { Source = Loc.Instance, Mode = BindingMode.OneWay });
        foreach (var a in args) multi.Bindings.Add(a);
        return multi;
    }

    private static object Plain(object? value) => value ?? "";
}
