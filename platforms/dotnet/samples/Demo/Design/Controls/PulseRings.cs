using Avalonia;
using Avalonia.Animation;
using Avalonia.Animation.Easings;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Styling;

namespace Demo.Design.Controls;

/// <summary>
/// Three rings that leave an avatar while a call rings (design/components.tsx PulseRings). Still, each stands part of the way out
/// (index / 3 of the way: scale 1 to 1.9, opacity 0.8 to 0); animated, each repeats 2100 ms out with a quad ease, the ring i waiting
/// 700 ms * i before every run.
/// </summary>
public class PulseRings : Panel
{
    public static readonly StyledProperty<Color> ColorProperty = AvaloniaProperty.Register<PulseRings, Color>(nameof(Color));
    public static readonly StyledProperty<double> SizeProperty = AvaloniaProperty.Register<PulseRings, double>(nameof(Size));
    public static readonly StyledProperty<bool> AnimatedProperty = AvaloniaProperty.Register<PulseRings, bool>(nameof(Animated), true);

    private readonly Ring[] _rings = [new(0), new(1), new(2)];

    public PulseRings()
    {
        IsHitTestVisible = false;
        foreach (var ring in _rings) Children.Add(ring);
        Refresh();
    }

    public Color Color { get => GetValue(ColorProperty); set => SetValue(ColorProperty, value); }

    public double Size { get => GetValue(SizeProperty); set => SetValue(SizeProperty, value); }

    public bool Animated { get => GetValue(AnimatedProperty); set => SetValue(AnimatedProperty, value); }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == ColorProperty || change.Property == SizeProperty || change.Property == AnimatedProperty) Refresh();
    }

    private void Refresh()
    {
        // withOpacity(color, 0.5)
        var ring = Color.FromArgb((byte)Math.Round(Color.A * 0.5, MidpointRounding.AwayFromZero), Color.R, Color.G, Color.B);
        for (var i = 0; i < _rings.Length; i++)
        {
            _rings[i].Look(Size, new SolidColorBrush(ring));
            _rings[i].Running = Animated;
        }
    }

    // A ring leaving the avatar: progress 0 to 1 is scale 1 to 1.9 and opacity 0.8 to 0 (linear in the progress, as the interpolation is).
    private sealed class Ring : Border
    {
        public static readonly StyledProperty<double> ProgressProperty = AvaloniaProperty.Register<Ring, double>(nameof(Progress));

        private readonly int _index;

        // The loop is a style animation (an infinite one cannot go through Animation.RunAsync), live while the ring has the :running class:
        // 2100 ms with a quad ease out, the ring waiting 700 ms * index before every run.
        public Ring(int index)
        {
            _index = index;
            var wait = TimeSpan.FromMilliseconds(700 * index);
            var loop = new Animation
            {
                Duration = TimeSpan.FromMilliseconds(2100),
                Delay = wait,
                DelayBetweenIterations = wait,
                IterationCount = IterationCount.Infinite,
                Easing = new QuadraticEaseOut(),
                Children =
                {
                    new KeyFrame { Cue = new Cue(0), Setters = { new Setter(ProgressProperty, 0.0) } },
                    new KeyFrame { Cue = new Cue(1), Setters = { new Setter(ProgressProperty, 1.0) } },
                },
            };
            Styles.Add(new Style(x => x.OfType<Ring>().Class(RunningClass)) { Animations = { loop } });
            BorderThickness = new Thickness(2);
            HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Center;
            VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center;
            Apply();
        }

        private const string RunningClass = ":running";

        public bool Running
        {
            set
            {
                // Still, the ring stands index / 3 of the way out; running, the animation sets the progress.
                Progress = value ? 0 : _index / 3.0;
                PseudoClasses.Set(RunningClass, value);
            }
        }

        public double Progress { get => GetValue(ProgressProperty); set => SetValue(ProgressProperty, value); }

        public void Look(double size, IBrush brush)
        {
            Width = size;
            Height = size;
            CornerRadius = new CornerRadius(size / 2);
            BorderBrush = brush;
        }

        protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
        {
            base.OnPropertyChanged(change);
            if (change.Property == ProgressProperty) Apply();
        }

        private void Apply()
        {
            var scale = 1 + 0.9 * Progress;
            RenderTransform = new ScaleTransform(scale, scale);
            Opacity = 0.8 * (1 - Progress);
        }
    }
}
