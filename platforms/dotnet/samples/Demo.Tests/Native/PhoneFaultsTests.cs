using Demo.Core;
using Demo.Core.Phone;
using Demo.Native;
using Xunit;

namespace Demo.Tests.Native;

public class PhoneFaultsTests
{
    [Fact(DisplayName = "a phone fault is described by its kind, a PhoneException by its error, never by its message")]
    public void FaultDescription()
    {
        var plain = PhoneFaults.Describe(new InvalidOperationException("hunter2-secret"));
        Assert.Contains("InvalidOperationException", plain, StringComparison.Ordinal);
        Assert.DoesNotContain("hunter2", plain, StringComparison.Ordinal);
        var phone = PhoneFaults.Describe(new PhoneException(PhoneError.Stopped));
        Assert.Contains(PhoneError.Stopped.TsName(), phone, StringComparison.Ordinal);
    }
}
