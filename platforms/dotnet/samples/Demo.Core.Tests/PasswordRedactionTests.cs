using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.View;
using Xunit;
using Account = Demo.Core.Phone.Account;

namespace Demo.Core.Tests;

// New tests: a record's ToString (logs, assertion messages, debugger) must not print a password.
public class PasswordRedactionTests
{
    private const string Secret = "s3cr3t-pw";

    public static TheoryData<string, object> Holders => new()
    {
        { "Phone.Account", new Account("1001", Secret, "pbx", 5060, Transport.Udp, null) },
        { "Kit.PhoneAccount", new PhoneAccount("1001", Secret, "pbx", 5060, Transport.Udp, null) },
        { "AccountDraft", new AccountDraft { User = "1001", Password = Secret, Domain = "pbx" } },
        { "ValidationResult.Ok", new ValidationResult.Ok(new AccountProfile("p1", "Label", "1001", "pbx", 5060, Transport.Udp, null, true), Secret) },
        { "LaunchAccount", new LaunchAccount("1001", Secret) },
        { "WebProfile", new WebProfile("Label", "1001", Secret, true) },
        { "SignInFields", new SignInFields(User: "1001", Password: Secret) },
        { "SignInView", new SignInView("1001", Secret, "pbx", "5060", false, false, true, null, [], null, false) },
    };

    [Theory(DisplayName = "prints a password as *** in ToString and keeps the other members")]
    [MemberData(nameof(Holders))]
    public void ToStringHidesThePassword(string name, object holder)
    {
        var text = holder.ToString()!;
        Assert.True(!text.Contains(Secret, StringComparison.Ordinal), $"{name}.ToString() printed the password: {text}");
        Assert.Contains("Password = ***", text);
        Assert.Contains("1001", text);
    }

    [Fact(DisplayName = "keeps the password readable as a property")]
    public void PropertyStaysReadable()
    {
        Assert.Equal(Secret, new LaunchAccount("1001", Secret).Password);
        Assert.Equal(Secret, new Account("1001", Secret, "pbx", 5060, Transport.Udp, null).Password);
    }
}
