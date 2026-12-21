using Demo.Core.Kit;
using Xunit;

namespace Demo.Core.Tests.Kit;

public class PeerTests
{
    // describe: CallClock
    [Fact(DisplayName = "minutes and hours")]
    public void MinutesAndHours()
    {
        Assert.Equal("0:00", CallClock.Format(0));
        Assert.Equal("0:03", CallClock.Format(3.9));
        Assert.Equal("1:05", CallClock.Format(65));
        Assert.Equal("1:02:03", CallClock.Format(3723));
        Assert.Equal("0:00", CallClock.Format(-4));
    }

    // describe: Peer
    [Fact(DisplayName = "reads a SIP From value without scheme and parameters")]
    public void ReadsSipFrom()
    {
        var p = new Peer("sip:1173@172.20.0.2");
        Assert.Equal("1173", p.Name);
        Assert.Equal("1173@172.20.0.2", p.Address);
    }

    [Fact(DisplayName = "prefers the display name and takes two initials")]
    public void PrefersDisplayName()
    {
        var p = new Peer("\"Bob Marley\" <sip:bob@example.com:5060;transport=tcp>");
        Assert.Equal("Bob Marley", p.Name);
        Assert.Equal("bob@example.com", p.Address);
        Assert.Equal("BM", p.Initials);
    }

    [Fact(DisplayName = "keeps a bare number and gives it no initials")]
    public void KeepsBareNumber()
    {
        var p = new Peer("1003");
        Assert.Equal("1003", p.Name);
        Assert.Equal("1003", p.Address);
        Assert.Equal("", p.Initials);
    }

    [Fact(DisplayName = "names an empty value Unknown")]
    public void EmptyIsUnknown()
    {
        Assert.Equal("Unknown", new Peer("").Name);
    }

    // Swift PeerTests, in order.
    [Fact(DisplayName = "a bare number is its own name")]
    public void BareNumberIsItsOwnName()
    {
        var p = new Peer("1003");
        Assert.Equal("1003", p.Name);
        Assert.Equal("1003", p.Address);
        Assert.Equal("", p.Initials);
    }

    [Fact(DisplayName = "a sip uri gives user and host without port or parameters")]
    public void SipUriUserAndHost()
    {
        var p = new Peer("sip:1001@192.168.1.10:5070;transport=udp");
        Assert.Equal("1001", p.Name);
        Assert.Equal("1001@192.168.1.10", p.Address);
    }

    [Fact(DisplayName = "a display name wins over the user")]
    public void DisplayNameWins()
    {
        var p = new Peer("\"Alice Cooper\" <sip:alice@example.org>;tag=abc");
        Assert.Equal("Alice Cooper", p.Name);
        Assert.Equal("alice@example.org", p.Address);
        Assert.Equal("AC", p.Initials);
    }

    [Fact(DisplayName = "an unquoted display name and angle brackets")]
    public void UnquotedDisplayName()
    {
        var p = new Peer("Bob <sips:bob@example.org?subject=x>");
        Assert.Equal("Bob", p.Name);
        Assert.Equal("bob@example.org", p.Address);
        Assert.Equal("B", p.Initials);
    }

    [Fact(DisplayName = "a uri without user is named by its host")]
    public void UriWithoutUser()
    {
        var p = new Peer("<sip:pbx.example.org>");
        Assert.Equal("pbx.example.org", p.Name);
        Assert.Equal("pbx.example.org", p.Address);
    }

    [Fact(DisplayName = "an IPv6 host keeps its brackets and loses its port")]
    public void Ipv6Host()
    {
        Assert.Equal("a@[2001:db8::1]", new Peer("sip:a@[2001:db8::1]:5060").Address);
        Assert.Equal("a@[2001:db8::1]", new Peer("sip:a@[2001:db8::1]").Address);
    }

    [Fact(DisplayName = "the hue is stable and in range")]
    public void HueStableAndInRange()
    {
        var a = new Peer("sip:1001@host");
        var b = new Peer("sip:1001@host");
        var c = new Peer("sip:1003@host");
        Assert.Equal(b.Hue, a.Hue);
        Assert.NotEqual(c.Hue, a.Hue);
        Assert.True(a.Hue >= 0);
        Assert.True(a.Hue < 1);
        Assert.Equal(c.Hue, new Peer("1003").Hue);
        // Neighbouring numbers must not look alike.
        Assert.True(Math.Abs(new Peer("1001").Hue - new Peer("1003").Hue) > 0.05);
        Assert.True(Math.Abs(new Peer("1001").Hue - new Peer("1002").Hue) > 0.05);
    }

    [Fact(DisplayName = "empty text does not crash")]
    public void EmptyTextDoesNotCrash()
    {
        Assert.Equal("Unknown", new Peer("  ").Name);
    }
}
