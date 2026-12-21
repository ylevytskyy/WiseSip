using Avalonia.Controls;
using Avalonia.Input.Platform;

namespace Demo.Inspector;

/// <summary>The system clipboard as the events log and the last-call card need it; a test passes a fake (the headless platform has none).</summary>
public interface IClipboardService
{
    Task SetText(string text);
}

/// <summary>Copy for every view that has a Copy button: the given service, else the clipboard of the window the view is in.</summary>
public static class ClipboardCopy
{
    public static async Task Put(Control view, IClipboardService? service, string text)
    {
        try
        {
            if (service is not null) await service.SetText(text);
            else if (TopLevel.GetTopLevel(view)?.Clipboard is { } clipboard) await clipboard.SetTextAsync(text);
        }
        catch (Exception)
        {
            // The TS swallows a refused clipboard too.
        }
    }
}
