using System.Text;
using Demo.Core.Kit;
using Demo.Secrets;
using Xunit;

namespace Demo.Tests.Secrets;

/// <summary>A keychain file made for one test (never the login keychain), deleted afterwards.</summary>
public sealed class TempKeychain : IAsyncDisposable
{
    private const string FakeKeychainPassword = "fake-keychain-pw";
    private readonly string _dir;

    private TempKeychain(string dir, string path)
    {
        _dir = dir;
        Path = path;
    }

    public string Path { get; }

    public string Service { get; } = "WiseSipDemoTest." + Guid.NewGuid().ToString("N");

    public static async Task<TempKeychain> Create()
    {
        Assert.True(OperatingSystem.IsMacOS(), "TempKeychain needs macOS");
        var dir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "wisesip-kc-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        var path = System.IO.Path.Combine(dir, "test.keychain-db");
        // The keychain's own throw-away password goes on stdin, never in argv.
        var script = $"create-keychain -p {FakeKeychainPassword} \"{path}\"\nunlock-keychain -p {FakeKeychainPassword} \"{path}\"\n";
        var (exit, _, err) = await new SecurityTool().Run(["-i"], script, TimeSpan.FromSeconds(20));
        if (exit != 0 || !File.Exists(path))
        {
            Directory.Delete(dir, recursive: true);
            Assert.Fail("could not create the temporary keychain (unlock the login keychain, then rerun): " + err);
        }
        return new TempKeychain(dir, path);
    }

    public async ValueTask DisposeAsync()
    {
        try
        {
            await new SecurityTool().Run(["delete-keychain", Path], null, TimeSpan.FromSeconds(20));
        }
        finally
        {
            if (Directory.Exists(_dir)) Directory.Delete(_dir, recursive: true);
        }
    }
}

public class KeychainSecretStoreTests
{
    private const string Password = "s3cret-Pa55-w0rd";
    private const string Account = "0f8e5c1a-1111-4222-8333-444455556666";

    private sealed class SpyTool : ISecurityTool
    {
        public List<(IReadOnlyList<string> Args, string? Stdin)> Calls { get; } = [];

        public Func<IReadOnlyList<string>, (int, string, string)> Reply { get; set; } = _ => (0, "", "");

        public Exception? Throw { get; set; }

        public Task<(int ExitCode, string Output, string Error)> Run(IReadOnlyList<string> args, string? stdin, TimeSpan timeout)
        {
            Calls.Add((args, stdin));
            if (Throw is not null) throw Throw;
            var (code, output, error) = Reply(args);
            return Task.FromResult((code, output, error));
        }
    }

    private static string Hex(string s) => Convert.ToHexStringLower(Encoding.UTF8.GetBytes(s));

    [Fact(DisplayName = "save sends the password to security on stdin as hex and never in an argument")]
    public async Task SaveKeepsThePasswordOutOfArgv()
    {
        var spy = new SpyTool();
        await new KeychainSecretStore("svc", spy).Save(Password, Account);
        var call = Assert.Single(spy.Calls);
        Assert.Equal(["-i"], call.Args);
        Assert.NotNull(call.Stdin);
        Assert.True(call.Stdin!.StartsWith("add-generic-password ", StringComparison.Ordinal), "stdin starts with the add command");
        Assert.True(call.Stdin.Contains(Hex(Password), StringComparison.Ordinal), "stdin carries the password as hex");
        Assert.False(call.Stdin.Contains(Password, StringComparison.Ordinal), "stdin must not carry the plain password");
        Assert.False(call.Args.Any(a => a.Contains(Password, StringComparison.Ordinal) || a.Contains(Hex(Password), StringComparison.Ordinal)), "no argument carries the password");
        Assert.Contains(" -X ", call.Stdin, StringComparison.Ordinal);
        Assert.DoesNotContain(" -w ", call.Stdin, StringComparison.Ordinal);
        Assert.DoesNotContain(" -p ", call.Stdin, StringComparison.Ordinal);
    }

    [Fact(DisplayName = "load reads the password line of find-generic-password -g")]
    public async Task LoadReadsThePassword()
    {
        var spy = new SpyTool { Reply = _ => (0, "keychain: \"x\"\n", "password: \"" + Password + "\"\n") };
        var got = await new KeychainSecretStore("svc", spy).Load(Account);
        Assert.True(got == Password, "load returns the stored password");
        var call = Assert.Single(spy.Calls);
        Assert.Equal(["find-generic-password", "-a", Account, "-s", "svc", "-g"], call.Args);
        Assert.Null(call.Stdin);
    }

    [Fact(DisplayName = "load keeps leading and trailing spaces of the password")]
    public async Task LoadKeepsSpaces()
    {
        var spy = new SpyTool { Reply = _ => (0, "", "password: \" a b \"\n") };
        Assert.Equal(" a b ", await new KeychainSecretStore("svc", spy).Load(Account));
    }

    [Fact(DisplayName = "load decodes the hex form security prints for a non-ASCII password")]
    public async Task LoadDecodesHex()
    {
        var spy = new SpyTool { Reply = _ => (0, "", "password: 0xC3BC6EC3AF2DF09F9880  \"\\303\\274n\\303\\257-\\360\\237\\230\\200\"\n") };
        Assert.Equal("ünï-😀", await new KeychainSecretStore("svc", spy).Load(Account));
    }

    [Fact(DisplayName = "load of a quoted password that looks like hex text keeps it as text")]
    public async Task LoadKeepsHexLookingText()
    {
        var spy = new SpyTool { Reply = _ => (0, "", "password: \"0x4142\"\n") };
        Assert.Equal("0x4142", await new KeychainSecretStore("svc", spy).Load(Account));
    }

    [Fact(DisplayName = "load with no password line throws")]
    public async Task LoadWithoutPasswordLineThrows()
    {
        var spy = new SpyTool { Reply = _ => (0, "keychain: \"x\"\n", "") };
        await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", spy).Load(Account));
    }

    [Fact(DisplayName = "load of a missing item (exit 44) is null")]
    public async Task LoadMissingIsNull()
    {
        var spy = new SpyTool { Reply = _ => (44, "", "security: SecKeychainSearchCopyNext: The specified item could not be found in the keychain.") };
        Assert.Null(await new KeychainSecretStore("svc", spy).Load(Account));
    }

    [Fact(DisplayName = "load that fails for another reason throws without secret text")]
    public async Task LoadFailureThrows()
    {
        var spy = new SpyTool { Reply = _ => (36, "", "security: User interaction is not allowed.") };
        var e = await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", spy).Load(Account));
        Assert.Contains("36", e.Message, StringComparison.Ordinal);
    }

    [Fact(DisplayName = "delete of a missing item (exit 44) is fine")]
    public async Task DeleteMissingIsFine()
    {
        var spy = new SpyTool { Reply = _ => (44, "", "not found") };
        await new KeychainSecretStore("svc", spy).Delete(Account);
        Assert.Equal(["delete-generic-password", "-a", Account, "-s", "svc"], Assert.Single(spy.Calls).Args);
    }

    [Fact(DisplayName = "delete that fails for another reason throws")]
    public async Task DeleteFailureThrows()
    {
        var spy = new SpyTool { Reply = _ => (1, "", "boom") };
        await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", spy).Delete(Account));
    }

    [Fact(DisplayName = "a timeout of security becomes a SecretStoreException without the password")]
    public async Task TimeoutThrows()
    {
        var spy = new SpyTool { Throw = new TimeoutException("security did not finish") };
        var e = await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", spy).Save(Password, Account));
        Assert.False(e.ToString().Contains(Password, StringComparison.Ordinal), "the exception text must not hold the password");
    }

    [Fact(DisplayName = "a non-zero exit of the add throws and its message never holds the password or its hex")]
    public async Task NonZeroAddThrowsWithoutSecret()
    {
        var spy = new SpyTool { Reply = _ => (2, "", "failure for " + Password + " " + Hex(Password)) };
        var e = await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", spy).Save(Password, Account));
        Assert.False(e.ToString().Contains(Password, StringComparison.Ordinal), "the exception text must not hold the password");
        Assert.False(e.ToString().Contains(Hex(Password), StringComparison.Ordinal), "the exception text must not hold the hex");
    }

    [Fact(DisplayName = "an add that security -i reports as 'returned N' with exit 0 still throws")]
    public async Task ReturnedLineThrows()
    {
        var spy = new SpyTool { Reply = _ => (0, "add-generic-password: returned 2\n", "") };
        await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", spy).Save(Password, Account));
    }

    [Fact(DisplayName = "an add that returned 0 succeeds")]
    public async Task ReturnedZeroSucceeds()
    {
        var spy = new SpyTool { Reply = _ => (0, "add-generic-password: returned 0\n", "") };
        await new KeychainSecretStore("svc", spy).Save(Password, Account);
    }

    [Fact(DisplayName = "a keychain path that does not exist is refused before security runs (security would use the login keychain)")]
    public async Task MissingKeychainFileRefused()
    {
        var spy = new SpyTool();
        var store = new KeychainSecretStore("svc", spy, Path.Combine(Path.GetTempPath(), "no-such-" + Guid.NewGuid().ToString("N") + ".keychain-db"));
        await Assert.ThrowsAsync<SecretStoreException>(() => store.Save(Password, Account));
        await Assert.ThrowsAsync<SecretStoreException>(() => store.Load(Account));
        await Assert.ThrowsAsync<SecretStoreException>(() => store.Delete(Account));
        Assert.Empty(spy.Calls);
    }

    /// <summary>Echoes the whole stdin back on stderr, as the tail fragment of a split line does ("unknown command").</summary>
    private sealed class EchoTool : ISecurityTool
    {
        public int Calls;

        public Task<(int ExitCode, string Output, string Error)> Run(IReadOnlyList<string> args, string? stdin, TimeSpan timeout)
        {
            Calls++;
            return Task.FromResult((2, "", "unknown command \"" + stdin + "\""));
        }
    }

    private static bool HoldsAnySlice(string text, string secret, int width)
    {
        for (var i = 0; i + width <= secret.Length; i++)
            if (text.Contains(secret.Substring(i, width), StringComparison.OrdinalIgnoreCase)) return true;
        return false;
    }

    [Fact(DisplayName = "a failed save whose security stderr echoes the input never puts any slice of the password or its hex in the message")]
    public async Task EchoedStderrNeverReachesTheMessage()
    {
        var tool = new EchoTool();
        var e = await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", tool).Save(Password, Account));
        Assert.Equal(1, tool.Calls);
        Assert.False(HoldsAnySlice(e.ToString(), Password, 6), "the exception holds a slice of the password");
        Assert.False(HoldsAnySlice(e.ToString(), Hex(Password), 6), "the exception holds a slice of the hex");
        Assert.Contains("2", e.Message, StringComparison.Ordinal);
    }

    [Fact(DisplayName = "a failed load or delete never puts security's stderr in the message")]
    public async Task LoadAndDeleteMessagesCarryNoToolText()
    {
        var spy = new SpyTool { Reply = _ => (7, "", "TOOLTEXT-xyz") };
        var load = await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", spy).Load(Account));
        var del = await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore("svc", spy).Delete(Account));
        Assert.DoesNotContain("TOOLTEXT", load.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("TOOLTEXT", del.Message, StringComparison.Ordinal);
        Assert.Contains("7", load.Message, StringComparison.Ordinal);
    }

    [Fact(DisplayName = "a password over the limit is refused before security runs, with a message that holds no secret")]
    public async Task OverlongPasswordRefused()
    {
        var spy = new SpyTool();
        var store = new KeychainSecretStore("svc", spy);
        var tooLong = new string('q', KeychainSecretStore.MaxPasswordBytes + 1);
        var e = await Assert.ThrowsAsync<SecretStoreException>(() => store.Save(tooLong, Account));
        Assert.Empty(spy.Calls);
        Assert.False(e.ToString().Contains("qqqq", StringComparison.Ordinal), "the exception holds password text");
        Assert.False(e.ToString().Contains("7777", StringComparison.Ordinal), "the exception holds hex text");
    }

    [Fact(DisplayName = "the limit counts UTF-8 bytes: a password of exactly the limit is saved, one byte more is refused")]
    public async Task LimitCountsBytes()
    {
        var spy = new SpyTool();
        var store = new KeychainSecretStore("svc", spy);
        await store.Save(new string('q', KeychainSecretStore.MaxPasswordBytes), Account);
        await store.Save(new string('ü', KeychainSecretStore.MaxPasswordBytes / 2), Account);
        Assert.Equal(2, spy.Calls.Count);
        Assert.True(spy.Calls.All(c => c.Stdin!.Length < 3500), "the whole line stays well under the 4096 characters security -i reads at a time");
        await Assert.ThrowsAsync<SecretStoreException>(() => store.Save(new string('ü', KeychainSecretStore.MaxPasswordBytes / 2) + "x", Account));
        Assert.Equal(2, spy.Calls.Count);
    }

    [Fact(DisplayName = "a keychain path that is a file but not a keychain is refused before security runs")]
    public async Task NonKeychainFileRefused()
    {
        var path = Path.Combine(Path.GetTempPath(), "notkc-" + Guid.NewGuid().ToString("N") + ".keychain-db");
        File.WriteAllText(path, "just some text, not a keychain");
        try
        {
            var spy = new SpyTool();
            var store = new KeychainSecretStore("svc", spy, path);
            await Assert.ThrowsAsync<SecretStoreException>(() => store.Save(Password, Account));
            await Assert.ThrowsAsync<SecretStoreException>(() => store.Load(Account));
            await Assert.ThrowsAsync<SecretStoreException>(() => store.Delete(Account));
            Assert.Empty(spy.Calls);
        }
        finally
        {
            File.Delete(path);
        }
    }

    [Fact(DisplayName = "an account with a quote, backslash or line break is refused for save")]
    public async Task UnsafeAccountRefused()
    {
        var spy = new SpyTool();
        var store = new KeychainSecretStore("svc", spy);
        foreach (var bad in new[] { "a\"b", "a\\b", "a\nb", "a\rb", "" })
            await Assert.ThrowsAsync<SecretStoreException>(() => store.Save(Password, bad));
        Assert.Empty(spy.Calls);
    }

    [Fact(DisplayName = "a keychain path is added as the last token of every command")]
    public async Task KeychainPathIsLast()
    {
        await using var kc = await TempKeychainStub.Existing();
        var spy = new SpyTool { Reply = _ => (0, "", "password: \"x\"") };
        var store = new KeychainSecretStore("svc", spy, kc);
        await store.Save(Password, Account);
        await store.Load(Account);
        await store.Delete(Account);
        string path = kc;
        Assert.EndsWith($"\"{path}\"", spy.Calls[0].Stdin!.TrimEnd(), StringComparison.Ordinal);
        Assert.Equal(path, spy.Calls[1].Args[^1]);
        Assert.Equal(path, spy.Calls[2].Args[^1]);
    }

    private sealed class TempKeychainStub : IAsyncDisposable
    {
        private readonly string _path;

        private TempKeychainStub(string path) => _path = path;

        public static Task<TempKeychainStub> Existing()
        {
            var path = Path.Combine(Path.GetTempPath(), "stub-" + Guid.NewGuid().ToString("N") + ".keychain-db");
            File.WriteAllText(path, "kych"); // the magic of a keychain file
            return Task.FromResult(new TempKeychainStub(path));
        }

        public static implicit operator string(TempKeychainStub s) => s._path;

        public ValueTask DisposeAsync()
        {
            File.Delete(_path);
            return ValueTask.CompletedTask;
        }
    }

    private static readonly string[] RoundTripTable =
    [
        "p", "with space", "a\"q'q\\b", "$HOME `x` %s", "ünï-😀", new string('x', 70), " lead and trail ", "-X -w", "new\nline",
    ];

    [Fact(DisplayName = "real keychain: every password of the table reads back intact after a save")]
    [Trait("Category", "Secrets")]
    public async Task RealRoundTrip()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "the Keychain test runs on macOS only");
        await using var kc = await TempKeychain.Create();
        var store = new KeychainSecretStore(kc.Service, keychainPath: kc.Path);
        for (var i = 0; i < RoundTripTable.Length; i++)
        {
            await store.Save(RoundTripTable[i], Account);
            var got = await store.Load(Account);
            Assert.True(got == RoundTripTable[i], $"table entry {i} did not round-trip");
        }
    }

    [Fact(DisplayName = "real keychain: saving again replaces the password and delete removes it")]
    [Trait("Category", "Secrets")]
    public async Task RealOverwriteAndDelete()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "the Keychain test runs on macOS only");
        await using var kc = await TempKeychain.Create();
        var store = new KeychainSecretStore(kc.Service, keychainPath: kc.Path);
        await store.Save("first", Account);
        await store.Save("second", Account);
        Assert.Equal("second", await store.Load(Account));
        // The item is in the temporary keychain only: a read of the default keychain with our test service finds nothing.
        var (loginExit, _, _) = await new SecurityTool().Run(["find-generic-password", "-a", Account, "-s", kc.Service], null, TimeSpan.FromSeconds(10));
        Assert.Equal(44, loginExit);
        await store.Delete(Account);
        Assert.Null(await store.Load(Account));
        await store.Delete(Account);
    }

    [Fact(DisplayName = "real keychain: a 2500 character password is refused and no item is created in the temporary or the login keychain")]
    [Trait("Category", "Secrets")]
    public async Task RealOverlongPasswordCreatesNothing()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "the Keychain test runs on macOS only");
        await using var kc = await TempKeychain.Create();
        var store = new KeychainSecretStore(kc.Service, keychainPath: kc.Path);
        var e = await Assert.ThrowsAsync<SecretStoreException>(() => store.Save(new string('a', 2500), Account));
        Assert.False(e.ToString().Contains("aaaa", StringComparison.Ordinal), "the exception holds password text");
        Assert.False(e.ToString().Contains("6161", StringComparison.Ordinal), "the exception holds hex text");
        Assert.Null(await store.Load(Account));
        var (loginExit, _, _) = await new SecurityTool().Run(["find-generic-password", "-a", Account, "-s", kc.Service], null, TimeSpan.FromSeconds(10));
        Assert.Equal(44, loginExit);
    }

    [Fact(DisplayName = "real keychain: a text file as the keychain path is refused and nothing lands in the login keychain")]
    [Trait("Category", "Secrets")]
    public async Task RealNonKeychainFileCreatesNothing()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "the Keychain test runs on macOS only");
        var service = "WiseSipDemoTest." + Guid.NewGuid().ToString("N");
        var path = Path.Combine(Path.GetTempPath(), "notkc-" + Guid.NewGuid().ToString("N") + ".keychain-db");
        File.WriteAllText(path, "not a keychain");
        try
        {
            await Assert.ThrowsAsync<SecretStoreException>(() => new KeychainSecretStore(service, keychainPath: path).Save(Password, Account));
            var (loginExit, _, _) = await new SecurityTool().Run(["find-generic-password", "-a", Account, "-s", service], null, TimeSpan.FromSeconds(10));
            Assert.Equal(44, loginExit);
        }
        finally
        {
            File.Delete(path);
        }
    }

    [Fact(DisplayName = "real security tool: a process that outlives its timeout is killed and reported")]
    public async Task RealToolTimesOut()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "needs /usr/bin/security on macOS");
        // "-i" with a stdin that never ends cannot be built here, so use the tool's own timeout on a zero budget.
        await Assert.ThrowsAsync<TimeoutException>(() => new SecurityTool().Run(["-i"], null, TimeSpan.Zero));
    }
}
