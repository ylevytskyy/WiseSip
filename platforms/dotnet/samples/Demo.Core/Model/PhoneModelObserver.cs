using System.ComponentModel;
using Demo.Core.View;

namespace Demo.Core.Model;

/// <summary>
/// Port of model/usePhoneModel.ts: the view state of a model, kept up to date as the model changes, with the actions its
/// buttons call. State is read off the model again when its Version moved; PropertyChanged("State") follows each notification.
/// </summary>
public sealed class PhoneModelObserver : INotifyPropertyChanged, IDisposable
{
    private readonly PhoneModel _model;
    private readonly Action _unsubscribe;
    private ViewState? _state;
    private int _version = -1;

    public PhoneModelObserver(PhoneModel model)
    {
        _model = model;
        _unsubscribe = model.Subscribe(() => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(State))));
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    public ViewState State
    {
        get
        {
            // The version names what changed; the model itself is read when it did.
            if (_state is null || _version != _model.Version)
            {
                _version = _model.Version;
                _state = ViewStateMapper.ToViewState(_model);
            }
            return _state;
        }
    }

    public IActions Actions => _model.Actions;

    public void Dispose() => _unsubscribe();
}
