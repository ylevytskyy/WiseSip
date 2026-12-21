using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace WiseSip.Windows;

/// <summary>An incoming call: who calls, and the answers. The logic is <see cref="CallViewModel"/>'s. Never compiled or run.</summary>
public sealed partial class IncomingCallView : UserControl
{
    private readonly CallViewModel _model;

    public IncomingCallView(Call call)
    {
        InitializeComponent();
        _model = new CallViewModel(call);
        Caller.Text = _model.Remote;
        Initial.Text = _model.Remote.Length > 0 ? char.ToUpperInvariant(_model.Remote[0]).ToString() : "?";
        AnswerWithVideo.Command = _model.AnswerWithVideoCommand;
        Answer.Command = _model.AnswerCommand;
        Decline.Command = _model.DeclineCommand;
        _model.PropertyChanged += (_, _) => Refresh();
        Unloaded += (_, _) => _model.Dispose();
        Refresh();
    }

    private void Refresh()
    {
        Subtitle.Text = _model.IncomingSubtitle;
        Error.Text = _model.ErrorText ?? "";
        AnswerWithVideo.Visibility = _model.ShowsAnswerWithVideo ? Visibility.Visible : Visibility.Collapsed;
    }
}
