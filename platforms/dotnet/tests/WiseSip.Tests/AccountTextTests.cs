using System.Reflection;
using System.Text.Json;
using Xunit;

namespace WiseSip.Tests;

/// <summary>The text of an account, which is what a log gets of it: everything but the password.</summary>
public sealed class AccountTextTests
{
    private const string Password = "s3cret-pw";

    private static readonly Account Full = new("1001", Password, "pbx.test", 5070, Transport.Tls, "edge.test:5061")
    {
        CaFile = "/etc/myapp/ca.pem",
        MediaEncryption = MediaEncryption.Required,
        KeyExchange = KeyExchange.Dtls,
        Ice = Ice.On,
        FollowsNetworkChanges = true,
    };

    private static readonly IceServer Turn = new(IceServerKind.TurnTls, "turn.test", 443, "anna", Password);

    [Fact]
    public void The_text_of_an_account_leaves_the_password_out()
    {
        Account relayed = Full with { IceServers = [Turn] };
        foreach (string text in new[] { Full.ToString(), $"{Full}", new { Account = Full }.ToString()!, relayed.ToString() })
        {
            Assert.DoesNotContain(Password, text);
            Assert.DoesNotContain("Password", text);
        }
    }

    [Fact]
    public void The_text_of_an_account_has_every_other_property()
    {
        string text = Full.ToString();

        Assert.StartsWith("Account { User = 1001, Domain = pbx.test, ", text);
        Assert.EndsWith(" }", text);
        // A property that is added later has to be put in the text, or left out here with a reason.
        string[] others = [nameof(Account.Password), nameof(Account.IceServers)];
        foreach (PropertyInfo property in typeof(Account).GetProperties().Where(p => !others.Contains(p.Name)))
            Assert.Contains($" {property.Name} = {property.GetValue(Full)}", text);
    }

    [Fact]
    public void The_text_of_an_account_names_its_ice_servers()
    {
        var stun = new IceServer(IceServerKind.Stun, "stun.test");

        Assert.Contains($" IceServers = [{stun}, {Turn}]", (Full with { IceServers = [stun, Turn] }).ToString());
        Assert.Contains(" IceServers = []", Full.ToString());
        Assert.Contains(" IceServers = []", (Full with { IceServers = null! }).ToString());
    }

    [Fact]
    public void The_password_still_counts_when_accounts_are_compared_copied_and_saved()
    {
        Account copy = Full with { Port = 5071 };
        Assert.Equal(Password, copy.Password);
        Assert.Equal(Full, copy with { Port = 5070 });
        Assert.NotEqual(Full, Full with { Password = "another" });

        Account? restored = JsonSerializer.Deserialize<Account>(JsonSerializer.Serialize(Full));
        Assert.Equal(Full, restored);
    }

    [Fact]
    public void An_account_that_an_earlier_version_saved_has_no_ice_servers()
    {
        // System.Text.Json's source generator gives null for a property that the text does not have.
        Account restored = Full with { IceServers = null! };

        Assert.Empty(restored.IceServers);
        Assert.Equal(Full, restored);
    }
}
