# 0009 — The .NET demo is an Avalonia app

The .NET sample that mirrors the Expo sample is an Avalonia app, not WinUI 3, because Avalonia builds, runs and renders headless on macOS and Linux, so its look and logic are proven where the work is done; Windows runs the same app and gets its devices from `WiseSip.Windows`. WinUI 3 lost: it builds only on Windows, so every check would wait on Windows CI. Cost: the WinUI controls in `WiseSip.Windows` (`CallView`, `VideoView`, incoming-call toasts) have no sample using them; revisit if a customer needs a WinUI reference app.
