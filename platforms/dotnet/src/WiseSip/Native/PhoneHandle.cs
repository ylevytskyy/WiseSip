using Microsoft.Win32.SafeHandles;

namespace WiseSip.Native
{
    /// <summary>
    /// The <c>WsPhone*</c> of the Core. Releasing it calls <c>ws_phone_stop</c>, which ends any call, unregisters and
    /// waits until the stopped event has been delivered. The handle's reference count keeps the phone alive while a
    /// native call on it is running, so a stop never overlaps another function on the same phone.
    /// </summary>
    internal sealed class PhoneHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        public PhoneHandle() : base(ownsHandle: true) { }

        /// <summary>What <c>ws_phone_stop</c> answered; only after <c>WS_OK</c> do no more callbacks arrive.</summary>
        internal int StopStatus { get; private set; } = NativeConstants.WS_OK;

        protected override bool ReleaseHandle()
        {
            StopStatus = NativeMethods.ws_phone_stop(handle);
            return StopStatus == NativeConstants.WS_OK;
        }
    }

    /// <summary>
    /// The check of the native library against the one this package was written against: its ABI version, and the functions that were
    /// added without a new version.
    /// </summary>
    internal static class AbiCheck
    {
        private static readonly object Gate = new();
        private static bool _checked;

        /// <summary>Throws <see cref="WiseSipException"/> naming the functions that the library does not export.</summary>
        private static void VerifyFunctions()
        {
            IReadOnlyList<string> missing = NativeMethods.MissingFunctions();
            if (missing.Count == 0) return;
            throw new WiseSipException(
                $"The native library \"wisesip_native\" does not export {string.Join(", ", missing)}: it is older than this package. Use the library that comes with the package.");
        }

        /// <summary>Throws <see cref="WiseSipException"/> naming both versions when they differ.</summary>
        public static void Verify(uint library, uint expected)
        {
            if (library != expected)
            {
                throw new WiseSipException(
                    $"The native library speaks WiseSip C ABI version {library}; this package was written against version {expected}.");
            }
        }

        /// <summary>The check at first use; later uses cost one flag read.</summary>
        public static void Ensure()
        {
            if (Volatile.Read(ref _checked)) return;
            lock (Gate)
            {
                if (_checked) return;
                uint library;
                try
                {
                    library = NativeMethods.ws_abi_version_unchecked();
                }
                catch (Exception e) when (e is DllNotFoundException or EntryPointNotFoundException or BadImageFormatException)
                {
                    throw new WiseSipException($"The native library \"wisesip\" cannot be loaded: {e.Message}", e);
                }
                Verify(library, NativeConstants.WS_ABI_VERSION);
                VerifyFunctions(); // now, not at the app's first command
                Volatile.Write(ref _checked, true);
            }
        }
    }
}
