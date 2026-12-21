using Demo.Core.Model;
using Xunit;

namespace Demo.Core.Tests.Model;

public class PhoneChoiceTests
{
    [Theory(DisplayName = "picks the simulated phone for a simulated flag or a web-only key")]
    [InlineData("clock=2026-01-01T07:05:13")]
    [InlineData("--clock=2026-01-01T07:05:13")]
    [InlineData("--simulated")]
    [InlineData("simulated=1")]
    [InlineData("simulated=true")]
    [InlineData("preview=2")]
    [InlineData("profiles=2")]
    [InlineData("incoming=1")]
    [InlineData("editor=1")]
    public void Simulated(string token) => Assert.Equal(PhoneKind.Simulated, PhoneChoice.For(["script=call=1003", token]));

    [Theory(DisplayName = "picks the real phone otherwise")]
    [InlineData("")]
    [InlineData("script=call=1003")]
    [InlineData("accounts=1001:x")]
    [InlineData("server=127.0.0.1 port=5070")]
    [InlineData("simulated=0")]
    public void Real(string joined) =>
        Assert.Equal(PhoneKind.Real, PhoneChoice.For(joined.Length == 0 ? [] : joined.Split(' ')));
}
