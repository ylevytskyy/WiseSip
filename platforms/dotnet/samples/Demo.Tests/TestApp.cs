using Avalonia;
using Avalonia.Headless;
using Demo;

[assembly: AvaloniaTestApplication(typeof(Demo.Tests.TestAppBuilder))]

namespace Demo.Tests;

public static class TestAppBuilder
{
    // Real Skia drawing (UseHeadlessDrawing = false), so frames hold the pixels a window would show.
    public static AppBuilder BuildAvaloniaApp() =>
        App.CreateBuilder()
            .UseSkia()
            .UseHeadless(new AvaloniaHeadlessPlatformOptions { UseHeadlessDrawing = false });
}
