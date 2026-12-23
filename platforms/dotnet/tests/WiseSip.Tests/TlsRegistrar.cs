using System.Collections.Concurrent;
using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;

namespace WiseSip.Tests;

/// <summary>
/// A SIP server over TLS on 127.0.0.1, with a certificate of a CA made for it (<see cref="CaFile"/>). It accepts every REGISTER,
/// keeps every request it reads and refuses an INVITE with 488, so a test can see what a phone offers.
/// </summary>
internal sealed class TlsRegistrar : IDisposable
{
    private readonly DirectoryInfo _directory = Directory.CreateTempSubdirectory("wisesip-tls");
    private readonly TcpListener _listener;
    private readonly X509Certificate2 _certificate;
    private readonly CancellationTokenSource _stop = new();

    public TlsRegistrar(int port = 0)
    {
        using X509Certificate2 ca = MakeCa("the registrar's CA");
        CaFile = Path.Combine(_directory.FullName, "ca.pem");
        File.WriteAllText(CaFile, ca.ExportCertificatePem());
        OtherCaFile = Path.Combine(_directory.FullName, "other-ca.pem");
        using X509Certificate2 other = MakeCa("another CA");
        File.WriteAllText(OtherCaFile, other.ExportCertificatePem());
        _certificate = MakeServer(ca);
        _listener = new TcpListener(IPAddress.Loopback, port);
        _listener.Start();
        _ = Task.Run(AcceptAsync);
    }

    /// <summary>The PEM file of the CA that signed the server's certificate.</summary>
    public string CaFile { get; }

    /// <summary>The PEM file of a CA that did not.</summary>
    public string OtherCaFile { get; }

    public int Port => ((IPEndPoint)_listener.LocalEndpoint).Port;

    /// <summary>The requests that arrived, each with its body.</summary>
    public ConcurrentQueue<string> Requests { get; } = new();

    private static X509Certificate2 MakeCa(string name)
    {
        using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var request = new CertificateRequest($"CN={name}", key, HashAlgorithmName.SHA256);
        request.CertificateExtensions.Add(new X509BasicConstraintsExtension(true, false, 0, true));
        request.CertificateExtensions.Add(new X509KeyUsageExtension(X509KeyUsageFlags.KeyCertSign | X509KeyUsageFlags.CrlSign, true));
        request.CertificateExtensions.Add(new X509SubjectKeyIdentifierExtension(request.PublicKey, false));
        return request.CreateSelfSigned(DateTimeOffset.UtcNow.AddHours(-1), DateTimeOffset.UtcNow.AddDays(2));
    }

    private static X509Certificate2 MakeServer(X509Certificate2 ca)
    {
        using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var request = new CertificateRequest("CN=127.0.0.1", key, HashAlgorithmName.SHA256);
        var names = new SubjectAlternativeNameBuilder();
        names.AddIpAddress(IPAddress.Loopback);
        request.CertificateExtensions.Add(names.Build());
        request.CertificateExtensions.Add(new X509BasicConstraintsExtension(false, false, 0, true));
        request.CertificateExtensions.Add(new X509EnhancedKeyUsageExtension([new Oid("1.3.6.1.5.5.7.3.1")], false));
        using X509Certificate2 signed = request.Create(ca, DateTimeOffset.UtcNow.AddMinutes(-30), DateTimeOffset.UtcNow.AddDays(1), RandomNumberGenerator.GetBytes(8));
        using X509Certificate2 withKey = signed.CopyWithPrivateKey(key);
        return X509CertificateLoader.LoadPkcs12(withKey.Export(X509ContentType.Pfx), null); // Windows takes no key that is only in memory
    }

    private async Task AcceptAsync()
    {
        try
        {
            while (true)
            {
                TcpClient client = await _listener.AcceptTcpClientAsync(_stop.Token);
                _ = Task.Run(() => ServeAsync(client));
            }
        }
        catch (Exception e) when (e is OperationCanceledException or SocketException or ObjectDisposedException)
        {
            // Disposed.
        }
    }

    private async Task ServeAsync(TcpClient client)
    {
        try
        {
            using (client)
            await using (var tls = new SslStream(client.GetStream()))
            {
                await tls.AuthenticateAsServerAsync(new SslServerAuthenticationOptions { ServerCertificate = _certificate }, _stop.Token);
                using var reader = new StreamReader(tls, Encoding.UTF8);
                while (await ReadAsync(reader) is { } request)
                {
                    Requests.Enqueue(request);
                    if (Answer(request) is { } answer) await tls.WriteAsync(Encoding.UTF8.GetBytes(answer), _stop.Token);
                }
            }
        }
        catch (Exception e) when (e is IOException or AuthenticationException or OperationCanceledException or ObjectDisposedException)
        {
            // The phone refused the certificate or went away.
        }
    }

    /// <summary>One request, its head and body (ASCII, as the phone writes it); null at the end of the stream.</summary>
    private async Task<string?> ReadAsync(StreamReader reader)
    {
        var text = new StringBuilder();
        int length = 0;
        while (await reader.ReadLineAsync(_stop.Token) is { } line)
        {
            if (line.Length == 0 && text.Length == 0) continue; // a keep-alive between requests
            text.Append(line).Append("\r\n");
            if (line.StartsWith("Content-Length:", StringComparison.OrdinalIgnoreCase)) length = int.Parse(line[15..]);
            if (line.Length > 0) continue;
            if (length == 0) return text.ToString(); // a read of nothing would wait for the next request
            var body = new char[length];
            await reader.ReadBlockAsync(body, _stop.Token);
            return text.Append(body).ToString();
        }
        return null;
    }

    private static string? Answer(string request)
    {
        string[] lines = request.Split("\r\n");
        string method = lines[0].Split(' ')[0];
        if (method == "ACK") return null;
        string Header(string name) => lines.First(l => l.StartsWith(name + ":", StringComparison.OrdinalIgnoreCase));
        return string.Join("\r\n", new[] { method == "INVITE" ? "SIP/2.0 488 Not Acceptable Here" : "SIP/2.0 200 OK" }
            .Concat(lines.Where(l => l.StartsWith("Via:", StringComparison.OrdinalIgnoreCase)))
            .Concat([Header("From"), Header("To") + ";tag=r", Header("Call-ID"), Header("CSeq"), "Expires: 300", "Content-Length: 0", "", ""]));
    }

    public void Dispose()
    {
        _stop.Cancel();
        _listener.Dispose();
        _certificate.Dispose();
        _directory.Delete(true);
    }
}
