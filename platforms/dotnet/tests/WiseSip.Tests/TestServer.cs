namespace WiseSip.Tests;

/// <summary>The server the tests register on: <c>WISESIP_TEST_SERVER</c> (host:port), <c>WISESIP_TEST_SERVER_KIND</c> and <c>WISESIP_TEST_USERS</c> (user:password,user:password), as the conformance suite reads them.</summary>
internal sealed record TestServer(string Host, ushort Port, string Kind, IReadOnlyList<(string User, string Password)> Users)
{
    public static TestServer FromEnvironment()
    {
        string server = Required("WISESIP_TEST_SERVER");
        int colon = server.LastIndexOf(':');
        if (colon <= 0 || !ushort.TryParse(server[(colon + 1)..], out ushort port))
        {
            throw new InvalidOperationException($"WISESIP_TEST_SERVER is \"{server}\", not host:port");
        }
        string kind = Required("WISESIP_TEST_SERVER_KIND");
        if (kind is not ("testproxy" or "pbx"))
        {
            throw new InvalidOperationException($"WISESIP_TEST_SERVER_KIND is \"{kind}\", not testproxy or pbx");
        }
        var users = new List<(string, string)>();
        foreach (string pair in Required("WISESIP_TEST_USERS").Split(',', StringSplitOptions.RemoveEmptyEntries))
        {
            int split = pair.IndexOf(':');
            if (split <= 0) throw new InvalidOperationException($"WISESIP_TEST_USERS has \"{pair}\", not user:password");
            users.Add((pair[..split], pair[(split + 1)..]));
        }
        return new TestServer(server[..colon], port, kind, users);
    }

    private static string Required(string name) =>
        Environment.GetEnvironmentVariable(name) is { Length: > 0 } value
            ? value
            : throw new InvalidOperationException($"{name} is not set (run the tests through scripts/dotnet.sh --with-testproxy)");
}
