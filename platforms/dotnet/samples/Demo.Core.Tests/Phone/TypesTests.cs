using Demo.Core.Phone;
using Xunit;

namespace Demo.Core.Tests.Phone;

// New tests: the TS has none for phone/types.ts (it is covered by simulated.test, ported in S7).
public class TypesTests
{
    [Fact(DisplayName = "phoneIdOf joins user and domain with an at sign")]
    public void PhoneIdOfJoins() => Assert.Equal("1001@127.0.0.1", PhoneTypes.PhoneIdOf("1001", "127.0.0.1"));

    [Fact(DisplayName = "PhoneException carries the error and the Core refusal message")]
    public void PhoneExceptionMessage()
    {
        var e = new PhoneException(PhoneError.NoSuchCall);
        Assert.Equal(PhoneError.NoSuchCall, e.Error);
        Assert.Equal("The Core refused the command: noSuchCall", e.Message);
    }

    [Theory(DisplayName = "PhoneError TsName gives the TS union string")]
    [InlineData(PhoneError.InvalidArgument, "invalidArgument")]
    [InlineData(PhoneError.InCallback, "inCallback")]
    [InlineData(PhoneError.AbiMismatch, "abiMismatch")]
    public void PhoneErrorNames(PhoneError error, string expected) => Assert.Equal(expected, error.TsName());

    [Fact(DisplayName = "the unions have the members of types.ts")]
    public void UnionSizes()
    {
        Assert.Equal(11, Enum.GetValues<PhoneError>().Length);
        Assert.Equal(19, Enum.GetValues<CallEndKind>().Length);
        Assert.Equal("registrationLost", CallEndKind.RegistrationLost.TsName());
    }
}
