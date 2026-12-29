using System.Runtime.InteropServices;
using WiseSip.Native;

namespace WiseSip.Internal
{
    /// <summary>A list of ICE servers in native memory, as the library reads it; it copies what it needs before its function returns.</summary>
    internal sealed unsafe class NativeIceServers : IDisposable
    {
        private readonly List<nint> _memory = new();

        /// <exception cref="PhoneException">
        /// <see cref="PhoneError.InvalidArgument"/>: what the library's types cannot hold. All else is for the library to refuse.
        /// </exception>
        public NativeIceServers(IReadOnlyList<IceServer> servers)
        {
            ArgumentNullException.ThrowIfNull(servers);
            IceServer[] copy = servers.ToArray(); // what is checked is what is sent, whatever the app does with its list
            foreach (IceServer server in copy) Check(server);
            Count = (nuint)copy.Length;
            List = (WsIceServer**)Allocate(copy.Length * sizeof(WsIceServer*));
            for (int n = 0; n < copy.Length; n++)
            {
                List[n] = (WsIceServer*)Allocate(sizeof(WsIceServer));
                *List[n] = new WsIceServer
                {
                    struct_size = (uint)sizeof(WsIceServer),
                    kind = (int)copy[n].Kind,
                    host = Text(copy[n].Host),
                    port = (ushort)copy[n].Port,
                    username = Text(copy[n].User),
                    password = Text(copy[n].Password),
                };
            }
        }

        public nuint Count { get; }

        public WsIceServer** List { get; }

        public void Dispose()
        {
            foreach (nint memory in _memory) Marshal.FreeCoTaskMem(memory);
            _memory.Clear();
        }

        /// <summary>The texts name no password: they go to the app's logs.</summary>
        private static void Check(IceServer? server)
        {
            if (server is null) throw new PhoneException(PhoneError.InvalidArgument, "an ICE server is null");
            if (server.Port is < 0 or > ushort.MaxValue) throw new PhoneException(PhoneError.InvalidArgument, "the port of an ICE server is 0 to 65535");
            foreach (string? text in new[] { server.Host, server.User, server.Password })
            {
                // The library would read the text up to there.
                if (text?.Contains('\0') == true) throw new PhoneException(PhoneError.InvalidArgument, "a text of an ICE server has a NUL");
            }
        }

        private nint Allocate(int size)
        {
            nint memory = Marshal.AllocCoTaskMem(size);
            _memory.Add(memory);
            return memory;
        }

        private byte* Text(string? text)
        {
            nint memory = Marshal.StringToCoTaskMemUTF8(text);
            _memory.Add(memory);
            return (byte*)memory;
        }
    }
}
