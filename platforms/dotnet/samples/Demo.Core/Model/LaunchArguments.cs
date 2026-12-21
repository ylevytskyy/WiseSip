using Demo.Core.View;

namespace Demo.Core.Model;

/// <summary>The launch of the .NET demo from command-line arguments: tokens key=value or --key=value, read as an address query.</summary>
public sealed record LaunchArguments(WebLaunch Web, Query Query)
{
    /// <summary>Strips one leading "--" from each token and joins them as a query; the escaping is the address's.</summary>
    public static string ToSearch(IReadOnlyList<string> args) =>
        "?" + string.Join("&", args.Select(a => a.StartsWith("--", StringComparison.Ordinal) ? a[2..] : a));

    public static LaunchArguments Parse(IReadOnlyList<string> args)
    {
        var search = ToSearch(args);
        return new LaunchArguments(Model.Web.ParseWebLaunch(search), Query.ParseQuery(search));
    }
}
