using System.Text.RegularExpressions;

namespace Loom.Core;

/// <summary>
/// The <c>loom://</c> links the apps copy and open (ITEM-850): <c>loom://work/&lt;id&gt;</c> for a local item or a
/// shared one (<c>shared:&lt;ULID&gt;</c>), the older <c>loom://item/shared:&lt;id&gt;</c>, <c>loom://decision/D-n</c>,
/// <c>loom://session/&lt;name&gt;</c>, a place (<c>loom://today</c>, board, agents, room, insights) and
/// <c>loom://settings</c>. Only a well-formed value is taken from one; anything else in a link opens nothing.
/// </summary>
public static partial class ItemLink
{
    public const string Scheme = "loom";

    public enum Kinds { Shared, Work, Decision, Session, Place, Settings }

    public sealed record Target(Kinds Kind, string Value);

    private static readonly string[] Places = ["today", "board", "agents", "room", "insights"];

    /// <summary>The shared item a launch argument links to, or null when it is no shared item link.</summary>
    public static string? SharedId(string argument) => Parse(argument) is { Kind: Kinds.Shared } target ? target.Value : null;

    /// <summary>What a link opens, or null when it is no link the app takes.</summary>
    public static Target? Parse(string argument)
    {
        var text = argument.Trim();
        if (Shared().Match(text) is { Success: true } shared) return new(Kinds.Shared, "shared:" + shared.Groups["id"].Value.ToUpperInvariant());
        if (Work().Match(text) is { Success: true } work) return new(Kinds.Work, work.Groups["id"].Value.ToUpperInvariant());
        if (Decision().Match(text) is { Success: true } decision) return new(Kinds.Decision, decision.Groups["id"].Value.ToUpperInvariant());
        if (Session().Match(text) is { Success: true } session && !session.Groups["name"].Value.Contains("..", StringComparison.Ordinal))
        {
            return new(Kinds.Session, session.Groups["name"].Value);
        }
        if (Place().Match(text) is { Success: true } place)
        {
            var name = place.Groups["name"].Value.ToLowerInvariant();
            if (name == "settings") return new(Kinds.Settings, name);
            if (Places.Contains(name)) return new(Kinds.Place, name);
        }
        return null;
    }

    /// <summary>The first item link among the launch arguments.</summary>
    public static string? FromArguments(IEnumerable<string> arguments) =>
        arguments.Select(SharedId).FirstOrDefault(id => id is not null);

    /// <summary>The first link the app takes among the launch arguments.</summary>
    public static Target? TargetFromArguments(IEnumerable<string> arguments) =>
        arguments.Select(Parse).FirstOrDefault(target => target is not null);

    [GeneratedRegex("^loom://(item|work)/shared:(?<id>[0-9A-HJKMNP-TV-Za-hjkmnp-tv-z]{26})/?$", RegexOptions.CultureInvariant)]
    private static partial Regex Shared();

    [GeneratedRegex("^loom://work/(?<id>[A-Za-z][A-Za-z0-9]{0,15}-[0-9]{1,9})/?$", RegexOptions.CultureInvariant)]
    private static partial Regex Work();

    [GeneratedRegex("^loom://decision/(?<id>[Dd]-[0-9]{1,9})/?$", RegexOptions.CultureInvariant)]
    private static partial Regex Decision();

    [GeneratedRegex("^loom://session/(?<name>[A-Za-z0-9][A-Za-z0-9_./-]{0,63})/?$", RegexOptions.CultureInvariant)]
    private static partial Regex Session();

    [GeneratedRegex("^loom://(?<name>[a-z]{4,10})/?$", RegexOptions.CultureInvariant | RegexOptions.IgnoreCase)]
    private static partial Regex Place();
}
