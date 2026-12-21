using Xunit;

namespace Demo.Core.Tests.Support;

public class DumpTests
{
    private record Row(string Name, int[] Items);
    private record Holder(Row Row, List<string> Tags);
    private abstract record Shape;
    private sealed record Circle(int Size) : Shape;
    private sealed record Square(int Size) : Shape;

    [Fact(DisplayName = "equal records holding equal lists dump equal")]
    public void EqualRecordsDumpEqual()
    {
        var a = new Holder(new Row("x", [1, 2]), ["p", "q"]);
        var b = new Holder(new Row("x", [1, 2]), ["p", "q"]);
        Assert.NotEqual(a, b); // reference-compared lists: why Dump exists
        Assert.Equal(Dump.Of(a), Dump.Of(b));
    }

    [Fact(DisplayName = "lists differing in one element dump different")]
    public void DifferentElementDiffers()
        => Assert.NotEqual(Dump.Of(new Row("x", [1, 2])), Dump.Of(new Row("x", [1, 3])));

    [Fact(DisplayName = "union members of different kinds with equal fields dump different")]
    public void UnionKindsDiffer()
        => Assert.NotEqual(Dump.Of(new Circle(1)), Dump.Of(new Square(1)));

    [Fact(DisplayName = "an enum is written by name")]
    public void EnumByName() => Assert.Equal("RingingOut", Dump.Of(CallPhase.RingingOut));

    [Fact(DisplayName = "an integral double has no fraction")]
    public void IntegralDouble() => Assert.Equal("1", Dump.Of(1.0));

    [Fact(DisplayName = "a fractional double is invariant")]
    public void FractionalDouble() => Assert.Equal("0.5", Dump.Of(0.5));

    [Fact(DisplayName = "null is written null")]
    public void NullValue() => Assert.Equal("null", Dump.Of(null));

    [Fact(DisplayName = "a string is quoted")]
    public void QuotedString() => Assert.Equal("\"a\"", Dump.Of("a"));

    [Fact(DisplayName = "a DateTimeOffset is ISO 8601 round-trip")]
    public void DateValue()
        => Assert.Equal("2026-01-01T07:05:13.0000000+01:00",
            Dump.Of(new DateTimeOffset(2026, 1, 1, 7, 5, 13, TimeSpan.FromHours(1))));

    [Fact(DisplayName = "a list is written in brackets")]
    public void ListForm() => Assert.Equal("[1, 2]", Dump.Of(new List<int> { 1, 2 }));

    [Fact(DisplayName = "a dictionary is written in enumeration order")]
    public void DictForm()
        => Assert.Equal("{a: 1, b: 2}", Dump.Of(new Dictionary<string, int> { ["a"] = 1, ["b"] = 2 }));

    [Fact(DisplayName = "a record is written as its type name and properties")]
    public void RecordForm() => Assert.Equal("Circle { Size = 3 }", Dump.Of(new Circle(3)));

    // describe: TsName
    [Theory(DisplayName = "TsName lowercases the first letter")]
    [InlineData(CallAction.HangUp, "hangUp")]
    [InlineData(Transport.Udp, "udp")]
    [InlineData(CallPhase.RingingOut, "ringingOut")]
    public void TsNameCases(object value, string expected)
        => Assert.Equal(expected, value switch
        {
            CallAction a => a.TsName(),
            Transport t => t.TsName(),
            CallPhase p => p.TsName(),
            _ => throw new ArgumentException("unmapped"),
        });
}
