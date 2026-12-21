using Microsoft.Win32.SafeHandles;

namespace WiseSip.Native
{
    /// <summary>
    /// The <c>WsBridge*</c> of the Core. Releasing it calls <c>ws_bridge_stop</c>, which answers
    /// <c>WS_ERR_WRONG_STATE</c> (and frees nothing) while a started phone still names the bridge: every phone
    /// is stopped first. The handle's reference count keeps the bridge alive while a native call on it runs.
    /// </summary>
    internal sealed class BridgeHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        public BridgeHandle() : base(ownsHandle: true) { }

        protected override bool ReleaseHandle() => NativeMethods.ws_bridge_stop(handle) == NativeConstants.WS_OK;
    }
}
