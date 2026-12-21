using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.View;

// New tests: no TS counterpart (UrlSearchParams stands in for the browser's URLSearchParams).
public class UrlSearchParamsTests
{
    private static readonly UrlSearchParams P = new("a=1&a=2&b=x+y&c=%41&d=%E0%A4%A&e");

    [Fact(DisplayName = "Get returns the first value of a repeated key")]
    public void FirstValue() => Assert.Equal("1", P.Get("a"));

    [Fact(DisplayName = "plus decodes to a space")]
    public void Plus() => Assert.Equal("x y", P.Get("b"));

    [Fact(DisplayName = "percent escapes are decoded")]
    public void Percent() => Assert.Equal("A", P.Get("c"));

    [Fact(DisplayName = "an invalid escape stays literal")]
    public void BadEscape() => Assert.Equal("\uFFFD%A", P.Get("d"));

    [Fact(DisplayName = "a key without = has an empty value")]
    public void NoEquals() => Assert.Equal("", P.Get("e"));

    [Fact(DisplayName = "an absent key gives null")]
    public void Absent() => Assert.Null(P.Get("zz"));

    [Fact(DisplayName = "a leading ? is optional")]
    public void LeadingQuestion() => Assert.Equal("1", new UrlSearchParams("?a=1").Get("a"));

    [Fact(DisplayName = "only the first = splits key from value")]
    public void FirstEquals() => Assert.Equal("wait=3", new UrlSearchParams("script=wait=3").Get("script"));
}
