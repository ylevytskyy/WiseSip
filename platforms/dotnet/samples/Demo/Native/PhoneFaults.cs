using Demo.Core;
using Demo.Core.Phone;

namespace Demo.Native;

/// <summary>A phone that reports faults of its event stream or of a listener (from any thread).</summary>
public interface IPhoneFaultSource
{
    event Action<Exception>? Fault;
}

/// <summary>The text a fault gets in the events log: never the exception's message (it could name an account), only its kind.</summary>
public static class PhoneFaults
{
    public static string Describe(Exception e) =>
        e is PhoneException phone ? "phone fault: " + phone.Error.TsName() : "phone fault: " + e.GetType().Name;
}
