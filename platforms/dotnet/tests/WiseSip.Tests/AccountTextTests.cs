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
    };

    [Fact]
    public void The_text_of_an_account_leaves_the_password_out()
    {
        foreach (string text in new[] { Full.ToString(), $"{Full}", new { Account = Full }.ToString()! })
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
        foreach (PropertyInfo property in typeof(Account).GetProperties().Where(p => p.Name != nameof(Account.Password)))
            Assert.Contains($" {property.Name} = {property.GetValue(Full)}", text);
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
}
