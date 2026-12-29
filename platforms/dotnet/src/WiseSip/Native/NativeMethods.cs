using System.Runtime.InteropServices;

namespace WiseSip.Native
{
    /// <summary>
    /// Every function of wisesip.h but the routing ones that do not name the call (<c>ws_bridge_focus</c>, <c>_merge</c>, <c>_split</c>
    /// and <c>_hold</c>): they act on the call a phone has at that moment, which may not be the one the app means. Nor is
    /// <c>ws_callbacks_close</c> bound: it ends every callback of the process for good, and only the Python package uses it, at
    /// interpreter exit. The library is probed as "wisesip_native" (wisesip_native.dll on Windows,
    /// libwisesip_native.so on Linux, next to the assembly or under runtimes/&lt;rid&gt;/native). The name differs from
    /// the managed assembly's WiseSip.dll, which shares a folder with it and wins a case-insensitive file name clash.
    /// The two functions an SDK reaches before it holds a phone, <c>ws_phone_start</c>
    /// and <c>ws_status_text</c>, check the library first (<see cref="AbiCheck"/>), as <c>ws_bridge_start</c> does.
    /// </summary>
    internal static unsafe partial class NativeMethods
    {
        private const string Library = "wisesip_native";

        // ---- Library -------------------------------------------------------------------------------

        [LibraryImport(Library, EntryPoint = "ws_abi_version")]
        internal static partial uint ws_abi_version_unchecked();

        internal static uint ws_abi_version()
        {
            AbiCheck.Ensure();
            return ws_abi_version_unchecked();
        }

        [LibraryImport(Library, EntryPoint = "ws_status_text")]
        private static partial byte* ws_status_text_unchecked(int status);

        internal static byte* ws_status_text(int status)
        {
            AbiCheck.Ensure();
            return ws_status_text_unchecked(status);
        }

        /// <summary>The sentence of a status, copied into a managed string.</summary>
        internal static string StatusText(int status) => Marshal.PtrToStringUTF8((nint)ws_status_text(status)) ?? string.Empty;

        // ---- Phone ---------------------------------------------------------------------------------

        [LibraryImport(Library, EntryPoint = "ws_phone_start")]
        private static partial int ws_phone_start_unchecked(WsPhoneConfig* config, WsCallbacks* callbacks, out PhoneHandle phone);

        internal static int ws_phone_start(WsPhoneConfig* config, WsCallbacks* callbacks, out PhoneHandle phone)
        {
            AbiCheck.Ensure();
            return ws_phone_start_unchecked(config, callbacks, out phone);
        }

        /// <summary>Called by <see cref="PhoneHandle"/> only: dispose the handle to stop a phone.</summary>
        [LibraryImport(Library)]
        internal static partial int ws_phone_stop(nint phone);

        [LibraryImport(Library, StringMarshalling = StringMarshalling.Utf8)]
        internal static partial int ws_phone_dial(PhoneHandle phone, string target, [MarshalAs(UnmanagedType.U1)] bool video, out ulong out_call);

        [LibraryImport(Library)]
        internal static partial int ws_phone_set_muted(PhoneHandle phone, [MarshalAs(UnmanagedType.U1)] bool muted);

        [LibraryImport(Library)]
        internal static partial int ws_phone_set_camera_enabled(PhoneHandle phone, [MarshalAs(UnmanagedType.U1)] bool enabled);

        [LibraryImport(Library)]
        internal static partial int ws_phone_set_inputs(PhoneHandle phone, int audio, int video);

        [LibraryImport(Library)]
        internal static partial int ws_phone_set_ice_servers(PhoneHandle phone, WsIceServer** servers, nuint count);

        [LibraryImport(Library)]
        internal static partial int ws_phone_network_changed(PhoneHandle phone);

        [LibraryImport(Library)]
        internal static partial int ws_phone_push_audio(PhoneHandle phone, short* samples, nuint frames, uint sample_rate, uint channels);

        [LibraryImport(Library)]
        internal static partial int ws_phone_push_video(PhoneHandle phone, WsPicture* picture);

        // ---- Bridge --------------------------------------------------------------------------------

        [LibraryImport(Library, EntryPoint = "ws_bridge_start")]
        private static partial int ws_bridge_start_unchecked(WsBridgeConfig* config, WsBridgeCallbacks* callbacks, out BridgeHandle bridge);

        internal static int ws_bridge_start(WsBridgeConfig* config, WsBridgeCallbacks* callbacks, out BridgeHandle bridge)
        {
            AbiCheck.Ensure();
            return ws_bridge_start_unchecked(config, callbacks, out bridge);
        }

        /// <summary>Called by <see cref="BridgeHandle"/> only: dispose the handle to stop a bridge.</summary>
        [LibraryImport(Library)]
        internal static partial int ws_bridge_stop(nint bridge);

        [LibraryImport(Library)]
        internal static partial int ws_bridge_push_audio(BridgeHandle bridge, short* samples, nuint frames, uint sample_rate, uint channels);

        // `phone` is a `WsPhone*` (the raw value of a PhoneHandle) and `call` the id of its call.

        [LibraryImport(Library)]
        internal static partial int ws_bridge_focus_call(BridgeHandle bridge, nint phone, ulong call);

        [LibraryImport(Library)]
        internal static partial int ws_bridge_merge_calls(BridgeHandle bridge, nint* phones, ulong* calls, nuint count);

        [LibraryImport(Library)]
        internal static partial int ws_bridge_split_call(BridgeHandle bridge, nint phone, ulong call);

        [LibraryImport(Library)]
        internal static partial int ws_bridge_hold_call(BridgeHandle bridge, nint phone, ulong call);

        // The same four, and the one for the ICE servers, for the check below: a NULL bridge or phone is refused and nothing else happens.

        [LibraryImport(Library, EntryPoint = "ws_bridge_focus_call")]
        private static partial int focus_call_of_null(nint bridge, nint phone, ulong call);

        [LibraryImport(Library, EntryPoint = "ws_bridge_split_call")]
        private static partial int split_call_of_null(nint bridge, nint phone, ulong call);

        [LibraryImport(Library, EntryPoint = "ws_bridge_hold_call")]
        private static partial int hold_call_of_null(nint bridge, nint phone, ulong call);

        [LibraryImport(Library, EntryPoint = "ws_bridge_merge_calls")]
        private static partial int merge_calls_of_null(nint bridge, nint phones, nint calls, nuint count);

        [LibraryImport(Library, EntryPoint = "ws_phone_set_ice_servers")]
        private static partial int set_ice_servers_of_null(nint phone, nint servers, nuint count);

        [LibraryImport(Library, EntryPoint = "ws_phone_network_changed")]
        private static partial int network_changed_of_null(nint phone);

        /// <summary>
        /// The functions that an older library with the same <c>ws_abi_version</c> lacks. One without <c>ws_phone_set_ice_servers</c> does not know the ICE of an
        /// account either: a phone of <see cref="Ice.RelayOnly"/> would call without ICE, past the relay. They are called, as only a call
        /// finds a function the way every later call does (also when the app resolves the library itself).
        /// </summary>
        internal static IReadOnlyList<string> MissingFunctions()
        {
            var missing = new List<string>();
            void Check(string name, Func<int> call)
            {
                try
                {
                    call();
                }
                catch (EntryPointNotFoundException)
                {
                    missing.Add(name);
                }
            }
            Check("ws_bridge_focus_call", static () => focus_call_of_null(0, 0, 0));
            Check("ws_bridge_split_call", static () => split_call_of_null(0, 0, 0));
            Check("ws_bridge_hold_call", static () => hold_call_of_null(0, 0, 0));
            Check("ws_bridge_merge_calls", static () => merge_calls_of_null(0, 0, 0, 0));
            Check("ws_phone_set_ice_servers", static () => set_ice_servers_of_null(0, 0, 0));
            Check("ws_phone_network_changed", static () => network_changed_of_null(0));
            return missing;
        }

        // ---- Calls ---------------------------------------------------------------------------------

        [LibraryImport(Library)]
        internal static partial int ws_call_answer(PhoneHandle phone, ulong call, [MarshalAs(UnmanagedType.U1)] bool video);

        [LibraryImport(Library)]
        internal static partial int ws_call_decline(PhoneHandle phone, ulong call);

        [LibraryImport(Library)]
        internal static partial int ws_call_hang_up(PhoneHandle phone, ulong call);

        [LibraryImport(Library)]
        internal static partial int ws_call_hold(PhoneHandle phone, ulong call);

        [LibraryImport(Library)]
        internal static partial int ws_call_resume(PhoneHandle phone, ulong call);

        [LibraryImport(Library, StringMarshalling = StringMarshalling.Utf8)]
        internal static partial int ws_call_send_dtmf(PhoneHandle phone, ulong call, string digits);

        [LibraryImport(Library)]
        internal static partial int ws_call_stats(PhoneHandle phone, ulong call, WsStats* @out);

        // ---- Frames --------------------------------------------------------------------------------

        [LibraryImport(Library)]
        internal static partial nint ws_frame_retain(nint frame);

        [LibraryImport(Library)]
        internal static partial void ws_frame_release(nint frame);

        [LibraryImport(Library)]
        internal static partial uint ws_frame_width(nint frame);

        [LibraryImport(Library)]
        internal static partial uint ws_frame_height(nint frame);

        [LibraryImport(Library)]
        internal static partial byte* ws_frame_plane(nint frame, int plane, nuint* stride);

        [LibraryImport(Library)]
        internal static partial int ws_frame_copy(nint frame, int format, byte* dst, nuint dst_size, nuint dst_stride);
    }
}
