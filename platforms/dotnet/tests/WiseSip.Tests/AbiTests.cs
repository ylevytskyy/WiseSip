using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using WiseSip.Native;
using Xunit;

namespace WiseSip.Tests;

public sealed unsafe class AbiTests
{
    private static readonly BindingFlags Declared =
        BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly;

    private static IEnumerable<Type> HeaderStructs() =>
        typeof(WsRegistration).Assembly.GetTypes()
            .Where(t => t.Namespace == "WiseSip.Native" && t.IsValueType && t.Name.StartsWith("Ws", StringComparison.Ordinal));

    [Fact]
    public void Layout_file_agrees_with_every_struct_field_and_constant()
    {
        string path = Environment.GetEnvironmentVariable("WISESIP_ABI_LAYOUT")
            ?? throw new InvalidOperationException("WISESIP_ABI_LAYOUT is not set (run the tests through scripts/dotnet.sh)");
        var structs = HeaderStructs().ToDictionary(t => t.Name);
        var constants = typeof(NativeConstants).GetFields(Declared).Where(f => f.IsLiteral).ToDictionary(f => f.Name);

        var problems = new List<string>();
        var seen = new HashSet<string>();
        int lines = 0;
        foreach (string line in File.ReadAllLines(path).Where(l => l.Length > 0))
        {
            lines++;
            int eq = line.IndexOf('=');
            string name = line[..eq];
            ulong expected = ulong.Parse(line[(eq + 1)..]);
            seen.Add(name);
            int dot = name.IndexOf('.');
            if (dot < 0)
            {
                if (!constants.TryGetValue(name, out FieldInfo? constant))
                {
                    problems.Add($"{line}: no constant of that name");
                    continue;
                }
                ulong actual = Convert.ToUInt64(constant.GetRawConstantValue());
                if (actual != expected) problems.Add($"{line}: the constant is {actual}");
                continue;
            }
            string typeName = name[..dot], member = name[(dot + 1)..];
            if (!structs.TryGetValue(typeName, out Type? type))
            {
                problems.Add($"{line}: no struct of that name");
                continue;
            }
            ulong found;
            if (member == "size")
            {
                found = (ulong)(int)typeof(Unsafe).GetMethod(nameof(Unsafe.SizeOf))!.MakeGenericMethod(type).Invoke(null, null)!;
            }
            else if (type.GetField(member) is null)
            {
                problems.Add($"{line}: no field of that name");
                continue;
            }
            else
            {
                found = (ulong)(long)Marshal.OffsetOf(type, member);
            }
            if (found != expected) problems.Add($"{line}: C# has {found}");
        }

        // The other direction: nothing in C# that the layout file does not name.
        foreach (string constant in constants.Keys.Where(c => !seen.Contains(c))) problems.Add($"constant {constant} has no line");
        foreach (Type type in structs.Values)
        {
            if (!seen.Contains(type.Name + ".size")) problems.Add($"{type.Name}.size has no line");
            foreach (FieldInfo field in type.GetFields(BindingFlags.Public | BindingFlags.Instance))
            {
                if (!seen.Contains($"{type.Name}.{field.Name}")) problems.Add($"{type.Name}.{field.Name} has no line");
            }
        }

        Assert.True(lines > 100, $"the layout file holds {lines} lines");
        Assert.True(problems.Count == 0, string.Join(Environment.NewLine, problems));
    }

    [Fact]
    public void Status_text_gives_eleven_distinct_sentences()
    {
        var texts = Enumerable.Range(0, 11).Select(NativeMethods.StatusText).ToList();
        Assert.All(texts, text => Assert.False(string.IsNullOrWhiteSpace(text)));
        Assert.Equal(11, texts.Distinct().Count());
        Assert.Equal(PhoneError.Merged, (PhoneError)NativeConstants.WS_ERR_MERGED);
        Assert.Equal(PhoneError.NotMerged, (PhoneError)NativeConstants.WS_ERR_NOT_MERGED);
    }

    [Fact]
    public void A_library_of_another_version_is_named_with_both_versions()
    {
        var error = Assert.Throws<WiseSipException>(() => AbiCheck.Verify(library: 3, expected: NativeConstants.WS_ABI_VERSION));
        Assert.Contains("version 3", error.Message);
        Assert.Contains($"version {NativeConstants.WS_ABI_VERSION}", error.Message);
        AbiCheck.Verify(NativeConstants.WS_ABI_VERSION, NativeConstants.WS_ABI_VERSION);
        Assert.Equal(NativeConstants.WS_ABI_VERSION, NativeMethods.ws_abi_version());
    }

    /// <summary>Loads WiseSip again, apart from the one the tests use, with a native library of its own.</summary>
    private sealed class OtherLibrary(string native) : System.Runtime.Loader.AssemblyLoadContext("with another native library")
    {
        protected override Assembly? Load(AssemblyName name) =>
            name.Name == "WiseSip" ? LoadFromAssemblyPath(typeof(Accounts).Assembly.Location) : null;

        protected override nint LoadUnmanagedDll(string name) => name == "wisesip_native" ? LoadUnmanagedDllFromPath(native) : 0;
    }

    /// <summary>What making the object of the copy says: null when it was made (and disposed).</summary>
    private static string? StartWith(string native, string type)
    {
        Assembly copy = new OtherLibrary(native).LoadFromAssemblyName(new AssemblyName("WiseSip"));
        Assert.NotSame(typeof(Accounts).Assembly, copy);
        object media = Enum.ToObject(copy.GetType("WiseSip.MediaOptions", true)!, (int)MediaOptions.Custom);
        Type account = copy.GetType("WiseSip.Account", true)!;
        object transport = Enum.ToObject(copy.GetType("WiseSip.Transport", true)!, 0);
        object?[] arguments = type == "Accounts"
            ? new[] { media, 0 }
            : new[] { Activator.CreateInstance(account, "2001", "x", "127.0.0.1", 9, transport, null)!, media, 0 };
        try
        {
            object made = Activator.CreateInstance(copy.GetType("WiseSip." + type, true)!, arguments)!;
            ((IAsyncDisposable)made).DisposeAsync().AsTask().GetAwaiter().GetResult();
            return null;
        }
        catch (TargetInvocationException e)
        {
            return $"{e.InnerException!.GetType().Name}: {e.InnerException.Message}";
        }
    }

    [Theory]
    [InlineData("ws_bridge_focus_call")]
    [InlineData("ws_bridge_split_call")]
    [InlineData("ws_bridge_hold_call")]
    [InlineData("ws_bridge_merge_calls")]
    [InlineData("ws_phone_set_ice_servers")] // a library without it would call without ICE, past the relay too
    [InlineData("ws_phone_network_changed")]
    [InlineData(null)]
    public void A_library_without_a_function_added_since_is_refused_when_the_accounts_or_a_phone_start(string? missing)
    {
        string built = new[] { "libwisesip_native.so", "wisesip_native.dll" }.Select(f => Path.Combine(AppContext.BaseDirectory, f)).First(File.Exists);
        string older = Path.Combine(Directory.CreateTempSubdirectory("wisesip-older").FullName, Path.GetFileName(built));
        byte[] bytes = File.ReadAllBytes(built);
        if (missing is not null)
        {
            // The library of a release before: the version is the same, but the function has another name.
            byte[] name = System.Text.Encoding.ASCII.GetBytes("\0" + missing + "\0");
            int at, found = 0;
            while ((at = bytes.AsSpan().IndexOf(name)) >= 0)
            {
                bytes[at + missing.Length]--;
                found++;
            }
            Assert.True(found > 0, $"{missing} is not in {built}");
        }
        File.WriteAllBytes(older, bytes);

        foreach (string type in new[] { "Accounts", "Phone" })
        {
            string? why = StartWith(older, type);
            if (missing is null)
            {
                Assert.Null(why);
                continue;
            }
            Assert.StartsWith("WiseSipException: ", why);
            Assert.Contains(missing, why);
            Assert.Contains("older than this package", why);
        }
    }

    [UnmanagedCallersOnly]
    private static void OnBridgeAudio(void* context, short* samples, nuint count, uint sampleRate)
    {
        // The test only needs a valid callback pointer; the Bridge may call it from its events thread.
    }

    [Fact]
    public void A_bridge_with_a_tone_starts_and_disposing_the_handle_stops_it()
    {
        var config = new WsBridgeConfig { struct_size = (uint)sizeof(WsBridgeConfig), playback_rate = 8000, tone_hz = 1000 };
        var callbacks = new WsBridgeCallbacks { struct_size = (uint)sizeof(WsBridgeCallbacks), on_audio = &OnBridgeAudio };
        int status = NativeMethods.ws_bridge_start(&config, &callbacks, out BridgeHandle bridge);
        Assert.Equal(NativeConstants.WS_OK, status);
        Assert.False(bridge.IsInvalid);
        bridge.Dispose();
        Assert.True(bridge.IsClosed);
    }

    private sealed class Collector
    {
        public readonly object Gate = new();
        public readonly List<(int Kind, int Change, int RegistrationState)> Events = new();
        public readonly ManualResetEventSlim Registered = new();

        public void Add(int kind, int change, int registrationState)
        {
            lock (Gate) Events.Add((kind, change, registrationState));
            if (kind == NativeConstants.WS_EVENT_REGISTRATION && registrationState == NativeConstants.WS_REG_REGISTERED) Registered.Set();
        }
    }

    [UnmanagedCallersOnly]
    private static void OnEvent(void* context, WsEvent* ev)
    {
        try
        {
            var collector = (Collector)GCHandle.FromIntPtr((nint)context).Target!;
            collector.Add(ev->kind, ev->change, ev->registration->state);
        }
        catch
        {
            // An exception must not cross into the Core; the test sees the missing event.
        }
    }

    [Fact]
    public void A_phone_started_with_an_unmanaged_callback_sees_registered_and_last_stopped()
    {
        TestServer server = TestServer.FromEnvironment();
        var collector = new Collector();
        GCHandle context = GCHandle.Alloc(collector);
        nint user = Marshal.StringToCoTaskMemUTF8(server.Users[0].User);
        nint password = Marshal.StringToCoTaskMemUTF8(server.Users[0].Password);
        nint domain = Marshal.StringToCoTaskMemUTF8(server.Host);
        try
        {
            var config = new WsPhoneConfig
            {
                struct_size = (uint)sizeof(WsPhoneConfig),
                transport = NativeConstants.WS_TRANSPORT_UDP,
                user = (byte*)user,
                password = (byte*)password,
                domain = (byte*)domain,
                port = server.Port,
            };
            var callbacks = new WsCallbacks
            {
                struct_size = (uint)sizeof(WsCallbacks),
                context = (void*)GCHandle.ToIntPtr(context),
                on_event = &OnEvent,
            };
            int status = NativeMethods.ws_phone_start(&config, &callbacks, out PhoneHandle phone);
            Assert.Equal(NativeConstants.WS_OK, status);
            using (phone)
            {
                Assert.True(collector.Registered.Wait(TimeSpan.FromSeconds(15)), "no registered event within 15 s");
            }

            lock (collector.Gate)
            {
                Assert.Contains(collector.Events, e => e.Kind == NativeConstants.WS_EVENT_REGISTRATION && e.RegistrationState == NativeConstants.WS_REG_REGISTERED);
                Assert.Equal(NativeConstants.WS_EVENT_STOPPED, collector.Events[^1].Kind);
            }
        }
        finally
        {
            Marshal.FreeCoTaskMem(user);
            Marshal.FreeCoTaskMem(password);
            Marshal.FreeCoTaskMem(domain);
            context.Free();
        }
    }
}
