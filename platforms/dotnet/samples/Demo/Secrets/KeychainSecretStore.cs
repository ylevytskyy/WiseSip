using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;
using Demo.Core.Kit;

namespace Demo.Secrets;

/// <summary>Runs /usr/bin/security (the seam of the Keychain store).</summary>
public interface ISecurityTool
{
    /// <summary>Runs the tool with these arguments, feeds <paramref name="stdin"/> (null: closed at once) and waits at most <paramref name="timeout"/>; throws TimeoutException after killing it.</summary>
    Task<(int ExitCode, string Output, string Error)> Run(IReadOnlyList<string> args, string? stdin, TimeSpan timeout);
}

/// <summary>The real /usr/bin/security: a process without a shell, every argument its own token.</summary>
public sealed class SecurityTool : ISecurityTool
{
    private const string Path = "/usr/bin/security";

    public async Task<(int ExitCode, string Output, string Error)> Run(IReadOnlyList<string> args, string? stdin, TimeSpan timeout)
    {
        var info = new ProcessStartInfo(Path)
        {
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
            StandardInputEncoding = new UTF8Encoding(false),
        };
        foreach (var a in args) info.ArgumentList.Add(a);

        using var process = new Process { StartInfo = info };
        using var cts = new CancellationTokenSource(timeout);
        try
        {
            process.Start();
        }
        catch (Exception e) when (e is Win32Exception or InvalidOperationException)
        {
            throw new SecretStoreException("security could not be started", e);
        }

        try
        {
            cts.Token.ThrowIfCancellationRequested();
            var output = process.StandardOutput.ReadToEndAsync(cts.Token);
            var error = process.StandardError.ReadToEndAsync(cts.Token);
            try
            {
                if (stdin is not null) await process.StandardInput.WriteAsync(stdin.AsMemory(), cts.Token);
                process.StandardInput.Close();
            }
            catch (IOException)
            {
                // security exited before it read everything: its exit code says why
            }
            await process.WaitForExitAsync(cts.Token);
            return (process.ExitCode, await output, await error);
        }
        catch (OperationCanceledException)
        {
            try
            {
                process.Kill(entireProcessTree: true);
            }
            catch (InvalidOperationException)
            {
                // it ended by itself in the meantime
            }
            throw new TimeoutException("security did not finish in " + timeout.TotalSeconds.ToString("0.###", CultureInfo.InvariantCulture) + " s");
        }
    }
}

/// <summary>
/// The macOS Keychain through the security CLI. A save goes through "security -i" with the command on stdin and the
/// password as hex (-X), so it is never in a process's argument list; a read uses find-generic-password -w.
/// </summary>
public sealed partial class KeychainSecretStore : ISecretStore
{
    /// <summary>
    /// The longest password Save accepts, in UTF-8 bytes. "security -i" reads its input in pieces of about 4096 characters and runs each
    /// piece as a command; measured on this Mac (temporary keychain), a line with 2000 password bytes (4000 hex characters) still worked
    /// and one with 2040 was cut. 1000 bytes (2000 hex characters) leaves room for the service, the account and a keychain path of up to
    /// PATH_MAX (1024) characters.
    /// </summary>
    public const int MaxPasswordBytes = 1000;

    private const int ItemNotFound = 44;
    private const int MaxLineChars = 3500;
    private static readonly TimeSpan Timeout = TimeSpan.FromSeconds(10);

    private readonly string _service;
    private readonly ISecurityTool _tool;
    private readonly string? _keychainPath;

    /// <param name="keychainPath">A keychain file (tests use a temporary one); null is the default (login) keychain.</param>
    public KeychainSecretStore(string service = global::Demo.Core.Kit.Secrets.KeychainService, ISecurityTool? tool = null, string? keychainPath = null)
    {
        _service = service;
        _tool = tool ?? new SecurityTool();
        _keychainPath = keychainPath;
    }

    [GeneratedRegex(@"returned (-?[0-9]+)")]
    private static partial Regex ReturnedLine();

    public async Task<string?> Load(string account)
    {
        var args = new List<string> { "find-generic-password", "-a", account, "-s", _service, "-g" };
        AddKeychain(args);
        var (exit, output, error) = await Call(args, null, "find-generic-password");
        if (exit == ItemNotFound) return null;
        if (exit != 0) throw Failure("find-generic-password", exit);
        return ParsePassword(output + "\n" + error);
    }

    /// <summary>
    /// Reads the "password:" line of find-generic-password -g. (-w would do for ASCII, but it prints non-ASCII passwords as
    /// hex, indistinguishable from a password that is hex text.) The line is 'password: "text"' for printable ASCII and
    /// 'password: 0xHEX  "escaped"' otherwise.
    /// </summary>
    private static string ParsePassword(string text)
    {
        const string Prefix = "password: ";
        var line = text.Split('\n').FirstOrDefault(l => l.StartsWith(Prefix, StringComparison.Ordinal));
        if (line is null) throw new SecretStoreException("security find-generic-password printed no password line");
        var rest = line[Prefix.Length..].TrimEnd('\r');
        if (rest.StartsWith("0x", StringComparison.Ordinal))
        {
            var digits = new string(rest.Skip(2).TakeWhile(Uri.IsHexDigit).ToArray());
            if (digits.Length % 2 != 0) throw new SecretStoreException("security printed an odd-length hex password");
            return Encoding.UTF8.GetString(Convert.FromHexString(digits));
        }
        if (rest.Length >= 2 && rest[0] == '"' && rest[^1] == '"') return rest[1..^1];
        if (rest == "<NULL>") return "";
        throw new SecretStoreException("security printed a password line in an unknown form");
    }

    public async Task Save(string secret, string account)
    {
        if (secret == "")
        {
            await Delete(account);
            return;
        }
        RequireQuotable(account);
        RequireQuotable(_service);
        var bytes = Encoding.UTF8.GetBytes(secret);
        if (bytes.Length > MaxPasswordBytes)
            throw new SecretStoreException($"the password is too long for the Keychain (the limit is {MaxPasswordBytes} bytes)");
        var hex = Convert.ToHexStringLower(bytes);
        var line = new StringBuilder("add-generic-password -a \"").Append(account).Append("\" -s \"").Append(_service).Append("\" -U -X ").Append(hex);
        if (KeychainFile() is { } file)
        {
            RequireQuotable(file);
            line.Append(" \"").Append(file).Append('"');
        }
        line.Append('\n');
        if (line.Length > MaxLineChars)
            throw new SecretStoreException("the keychain command is too long for security -i (shorten the service, account or keychain path)");
        var (exit, output, error) = await Call(["-i"], line.ToString(), "add-generic-password");
        // "security -i" prints "<command>: returned N" for a failed command and may still end with 0.
        var returned = ReturnedLine().Match(output + "\n" + error);
        var code = exit != 0 ? exit : returned.Success ? int.Parse(returned.Groups[1].Value, CultureInfo.InvariantCulture) : 0;
        if (code != 0) throw Failure("add-generic-password", code);
    }

    public async Task Delete(string account)
    {
        var args = new List<string> { "delete-generic-password", "-a", account, "-s", _service };
        AddKeychain(args);
        var (exit, _, _) = await Call(args, null, "delete-generic-password");
        if (exit != 0 && exit != ItemNotFound) throw Failure("delete-generic-password", exit);
    }

    /// <summary>The keychain file to use, which must exist and be a keychain: security silently falls back to the login keychain otherwise.</summary>
    private string? KeychainFile()
    {
        if (_keychainPath is null) return null;
        if (!Path.IsPathFullyQualified(_keychainPath) || !File.Exists(_keychainPath))
            throw new SecretStoreException("the keychain file does not exist (security would use the login keychain instead)");
        if (!HasKeychainMagic(_keychainPath))
            throw new SecretStoreException("the keychain path is not a keychain file (security would use the login keychain instead)");
        return _keychainPath;
    }

    /// <summary>A keychain file starts with the bytes "kych".</summary>
    private static bool HasKeychainMagic(string path)
    {
        try
        {
            using var stream = File.OpenRead(path);
            Span<byte> head = stackalloc byte[4];
            return stream.ReadAtLeast(head, 4, throwOnEndOfStream: false) == 4 && head.SequenceEqual("kych"u8);
        }
        catch (IOException)
        {
            return false;
        }
    }

    private void AddKeychain(List<string> args)
    {
        if (KeychainFile() is { } file) args.Add(file);
    }

    private async Task<(int ExitCode, string Output, string Error)> Call(IReadOnlyList<string> args, string? stdin, string what)
    {
        try
        {
            return await _tool.Run(args, stdin, Timeout);
        }
        catch (TimeoutException)
        {
            throw new SecretStoreException("security " + what + " timed out (is the login keychain locked? unlock it)");
        }
    }

    // The interactive tokenizer takes double-quoted tokens; refuse what would end or escape the quote.
    private static void RequireQuotable(string value)
    {
        if (value == "" || value.IndexOfAny(['"', '\\', '\n', '\r']) >= 0)
            throw new SecretStoreException("a keychain account, service or path must be non-empty without quotes, backslashes or line breaks");
    }

    // What security printed is never copied into the message: its text can echo the command line, hex password included.
    private static SecretStoreException Failure(string what, int exit) =>
        new($"security {what} failed with exit code {exit}");
}
