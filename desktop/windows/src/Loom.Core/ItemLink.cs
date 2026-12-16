using System.Text.RegularExpressions;

namespace Loom.Core;

/// <summary>
/// The <c>loom://item/shared:&lt;id&gt;</c> links the apps copy and the hub's Jira links open. Only a well-formed
/// shared id is taken from one; anything else in a link is ignored.
/// </summary>
public static partial class ItemLink
{
    public const string Scheme = "loom";

    /// <summary>The shared item a launch argument links to, or null when it is no item link.</summary>
    public static string? SharedId(string argument)
    {
        var match = Link().Match(argument.Trim());
        return match.Success ? "shared:" + match.Groups["id"].Value.ToUpperInvariant() : null;
    }

    /// <summary>The first item link among the launch arguments.</summary>
    public static string? FromArguments(IEnumerable<string> arguments) =>
        arguments.Select(SharedId).FirstOrDefault(id => id is not null);

    [GeneratedRegex("^loom://item/shared:(?<id>[0-9A-HJKMNP-TV-Za-hjkmnp-tv-z]{26})/?$", RegexOptions.CultureInvariant)]
    private static partial Regex Link();
}
