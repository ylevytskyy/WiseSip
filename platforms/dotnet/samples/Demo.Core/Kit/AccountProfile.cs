using System.Globalization;
using System.Text.Encodings.Web;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace Demo.Core.Kit;

/// <summary>A saved SIP account configuration in the sample app; its register switch says whether it is registered.</summary>
public sealed record AccountProfile(
    string Id,
    string Label,
    string User,
    string Domain,
    int Port,
    Transport Transport,
    string? OutboundProxy,
    bool Register);

/// <summary>Swift Phone.Account.</summary>
public sealed record PhoneAccount(string User, string Password, string Domain, int Port, Transport Transport, string? OutboundProxy)
{
    private bool PrintMembers(System.Text.StringBuilder b)
    {
        b.Append($"User = {User}, Password = ***, Domain = {Domain}, Port = {Port}, Transport = {Transport}, OutboundProxy = {OutboundProxy}");
        return true;
    }
}

public enum AccountValidationError { EmptyUser, EmptyDomain, InvalidPort }

public sealed class AccountValidationFailure : Exception
{
    public AccountValidationFailure(IReadOnlyList<AccountValidationError> errors)
        : base("invalid account: " + string.Join(", ", errors.Select(e => e.TsName()))) => Errors = errors;

    public IReadOnlyList<AccountValidationError> Errors { get; }
}

/// <summary>Editable form state for creating or modifying an AccountProfile.</summary>
public sealed record AccountDraft
{
    public string? Id { get; set; }
    public string Label { get; set; } = "";
    public string User { get; set; } = "";
    public string Password { get; set; } = "";
    public string Domain { get; set; } = "";
    public string PortText { get; set; } = "5060";
    public Transport Transport { get; set; } = Transport.Udp;
    public string OutboundProxyText { get; set; } = "";
    public bool Register { get; set; }

    private bool PrintMembers(System.Text.StringBuilder b)
    {
        b.Append($"Id = {Id}, Label = {Label}, User = {User}, Password = ***, Domain = {Domain}, PortText = {PortText}, Transport = {Transport}, OutboundProxyText = {OutboundProxyText}, Register = {Register}");
        return true;
    }
}

public abstract record ValidationResult
{
    public sealed record Ok(AccountProfile Profile, string Password) : ValidationResult
    {
        protected override bool PrintMembers(System.Text.StringBuilder b)
        {
            b.Append($"Profile = {Profile}, Password = ***");
            return true;
        }
    }

    public sealed record Failed(IReadOnlyList<AccountValidationError> Errors) : ValidationResult;
}

public static partial class AccountProfiles
{
    [GeneratedRegex(@"^\+?[0-9]+\z")]
    private static partial Regex PortTextPattern();

    /// <summary>JS String.prototype.trim: no U+0085 (NEL), but U+FEFF.</summary>
    internal static string JsTrim(string s)
    {
        static bool Space(char c) => (char.IsWhiteSpace(c) && c != '\u0085') || c == '\uFEFF';
        var start = 0;
        var end = s.Length;
        while (start < end && Space(s[start])) start++;
        while (end > start && Space(s[end - 1])) end--;
        return s[start..end];
    }

    /// <summary>A version-4 UUID, upper case.</summary>
    public static string NewProfileId() => Guid.NewGuid().ToString("D").ToUpperInvariant();

    public static AccountProfile MakeProfile(
        string user,
        string domain,
        string? id = null,
        string label = "",
        int port = 5060,
        Transport transport = Transport.Udp,
        string? outboundProxy = null,
        bool register = false) =>
        new(id ?? NewProfileId(), label, user, domain, port, transport, outboundProxy, register);

    /// <summary>Writes both register keys: older builds read autoRegister.</summary>
    public static JsonObject ProfileToJson(AccountProfile p)
    {
        var json = new JsonObject
        {
            ["id"] = p.Id,
            ["label"] = p.Label,
            ["user"] = p.User,
            ["domain"] = p.Domain,
            ["port"] = p.Port,
            ["transport"] = p.Transport.TsName(),
        };
        if (p.OutboundProxy is not null) json["outboundProxy"] = p.OutboundProxy;
        json["register"] = p.Register;
        json["autoRegister"] = p.Register;
        return json;
    }

    /// <summary>Reads register, else autoRegister, else false. Throws when a required field is missing or of a wrong type.</summary>
    public static AccountProfile ProfileFromJson(JsonNode? json)
    {
        var o = json as JsonObject;
        string Str(string k)
        {
            if (o?[k] is JsonValue v && v.TryGetValue<string>(out var s)) return s;
            throw new FormatException($"profile: {k} is not a string");
        }

        if (o?["port"] is not JsonValue pv || !pv.TryGetValue<double>(out var portNumber)
            || portNumber != Math.Floor(portNumber) || portNumber < 0 || portNumber > 65535)
            throw new FormatException("profile: bad port");

        var transport = o?["transport"] is JsonValue tv && tv.TryGetValue<string>(out var ts)
            ? ts switch { "udp" => Transport.Udp, "tcp" => Transport.Tcp, _ => (Transport?)null }
            : null;
        if (transport is null) throw new FormatException("profile: bad transport");

        string? proxy = null;
        var proxyNode = o?["outboundProxy"];
        if (proxyNode is not null)
        {
            if (proxyNode is JsonValue pxv && pxv.TryGetValue<string>(out var px)) proxy = px;
            else throw new FormatException("profile: bad outboundProxy");
        }

        bool? Flag(string k) => o?[k] is JsonValue v && v.TryGetValue<bool>(out var b) ? b : null;

        return new AccountProfile(
            Str("id"),
            Str("label"),
            Str("user"),
            Str("domain"),
            (int)portNumber,
            transport.Value,
            proxy,
            Flag("register") ?? Flag("autoRegister") ?? false);
    }

    public static string ProfileDisplayName(AccountProfile p)
    {
        var trimmed = JsTrim(p.Label);
        return trimmed == "" ? $"{p.User}@{p.Domain}" : trimmed;
    }

    public static PhoneAccount MakePhoneAccount(AccountProfile p, string password) =>
        new(p.User, password, p.Domain, p.Port, p.Transport, p.OutboundProxy);

    public static AccountDraft MakeDraft(
        string? id = null,
        string label = "",
        string user = "",
        string password = "",
        string domain = "",
        string portText = "5060",
        Transport transport = Transport.Udp,
        string outboundProxyText = "",
        bool register = false) =>
        new()
        {
            Id = id,
            Label = label,
            User = user,
            Password = password,
            Domain = domain,
            PortText = portText,
            Transport = transport,
            OutboundProxyText = outboundProxyText,
            Register = register,
        };

    public static AccountDraft DraftFromProfile(AccountProfile p, string password = "") =>
        new()
        {
            Id = p.Id,
            Label = p.Label,
            User = p.User,
            Password = password,
            Domain = p.Domain,
            PortText = p.Port.ToString(CultureInfo.InvariantCulture),
            Transport = p.Transport,
            OutboundProxyText = p.OutboundProxy ?? "",
            Register = p.Register,
        };

    public static ValidationResult ValidateDraft(AccountDraft d)
    {
        var user = JsTrim(d.User);
        var domain = JsTrim(d.Domain);
        var portText = JsTrim(d.PortText);
        var label = JsTrim(d.Label);
        var proxy = JsTrim(d.OutboundProxyText);

        var errors = new List<AccountValidationError>();
        if (user == "") errors.Add(AccountValidationError.EmptyUser);
        if (domain == "") errors.Add(AccountValidationError.EmptyDomain);
        // Swift UInt16(text), at least 1.
        var port = PortTextPattern().IsMatch(portText) ? double.Parse(portText, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture) : double.NaN;
        if (!(port >= 1 && port <= 65535)) errors.Add(AccountValidationError.InvalidPort);
        if (errors.Count > 0) return new ValidationResult.Failed(errors);

        return new ValidationResult.Ok(
            new AccountProfile(d.Id ?? NewProfileId(), label, user, domain, (int)port, d.Transport, proxy == "" ? null : proxy, d.Register),
            d.Password);
    }
}
