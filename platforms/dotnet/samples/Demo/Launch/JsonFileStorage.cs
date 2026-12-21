using System.Text.Json;
using Demo.Core.Kit;

namespace Demo.Launch;

/// <summary>
/// Key-value storage in one JSON file (settings.json, by default under ApplicationData/WiseSipDemo). It holds the appearance keys and
/// the saved profiles; a password is never kept here (it goes to the OS secret store). A missing or unreadable file reads as empty; a write goes to a temporary file that then replaces the real one.
/// </summary>
public sealed class JsonFileStorage : IKeyValueStorage
{
    private readonly object _lock = new();

    public JsonFileStorage(string? path = null) =>
        Path = path ?? System.IO.Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "WiseSipDemo", "settings.json");

    public string Path { get; }

    public Task<string?> GetItem(string key)
    {
        lock (_lock) return Task.FromResult(Read().TryGetValue(key, out var v) ? v : null);
    }

    public Task SetItem(string key, string value)
    {
        lock (_lock)
        {
            var all = Read();
            all[key] = value;
            Write(all);
        }
        return Task.CompletedTask;
    }

    public Task RemoveItem(string key)
    {
        lock (_lock)
        {
            var all = Read();
            if (all.Remove(key)) Write(all);
        }
        return Task.CompletedTask;
    }

    // Read again each time: the file is small and another instance may have written it.
    private Dictionary<string, string> Read()
    {
        try
        {
            return JsonSerializer.Deserialize<Dictionary<string, string>>(File.ReadAllText(Path)) ?? [];
        }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException or NotSupportedException)
        {
            return [];
        }
    }

    private void Write(Dictionary<string, string> all)
    {
        Directory.CreateDirectory(System.IO.Path.GetDirectoryName(Path)!);
        var temp = Path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            File.WriteAllText(temp, JsonSerializer.Serialize(all));
            File.Move(temp, Path, overwrite: true);
        }
        finally
        {
            if (File.Exists(temp)) File.Delete(temp);
        }
    }
}
