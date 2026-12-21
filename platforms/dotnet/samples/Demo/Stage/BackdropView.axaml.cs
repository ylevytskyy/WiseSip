using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Shapes;
using Demo.Design;

namespace Demo.Stage;

/// <summary>
/// Backdrop.tsx: a circle of 0.7 of the longer side in violet at 0.28, centred at (0.2, 0.12) of the stage, and one of 0.6 in cyan at
/// 0.16 centred at (0.88, 0.92). The stage colour under them is the stage's own background.
/// </summary>
public partial class BackdropView : UserControl
{
    public BackdropView()
    {
        InitializeComponent();
        ThemeTint.Bind(Violet, Shape.FillProperty, "Violet", 0.28);
        ThemeTint.Bind(Cyan, Shape.FillProperty, "Cyan", 0.16);
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == BoundsProperty) Place();
    }

    private void Place()
    {
        double width = Bounds.Width, height = Bounds.Height;
        var d = Math.Max(width, height);
        Put(Violet, d * 0.7, width * 0.2, height * 0.12);
        Put(Cyan, d * 0.6, width * 0.88, height * 0.92);
    }

    private static void Put(Ellipse circle, double size, double cx, double cy)
    {
        circle.Width = size;
        circle.Height = size;
        Canvas.SetLeft(circle, cx - size / 2);
        Canvas.SetTop(circle, cy - size / 2);
    }
}
