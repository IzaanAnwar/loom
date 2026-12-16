// Board items, lanes and filters, adapted from OpenBoard's AppModel (MIT). See THIRD_PARTY_NOTICES.md.
namespace Loom.Core;

/// <summary>A configured repo, a space in the app (spaces.list).</summary>
public sealed record Space
{
    public string Key { get; init; } = "";
    public string Repo { get; init; } = "";
    public string Name { get; init; } = "";

    /// <summary>Whether an item's repo (a key, a bare name or owner/name) is this space's.</summary>
    public bool Holds(string? repo) =>
        repo is not null && (repo == Key || repo == Name || string.Equals(repo, Repo, StringComparison.OrdinalIgnoreCase));
}

/// <summary>One card on a board, a shared item or a local agent item, in one shape for lanes, filters and progress.
/// Lanes are plans (now, next, later): moving a card changes its plan, never its stage, which comes from facts.</summary>
public sealed record BoardItem
{
    public enum Kinds { Shared, Agent }

    public static readonly string[] Lanes = ["now", "next", "later"];

    public Kinds Kind { get; init; }
    public string Id { get; init; } = "";
    public string Title { get; init; } = "";
    public string Stage { get; init; } = "";
    public string Lane { get; init; } = "now";
    public double Rank { get; init; }
    public string? Assignee { get; init; }
    public IReadOnlyList<string> Labels { get; init; } = [];
    /// <summary>The item it is part of (its parent): its module.</summary>
    public string? Module { get; init; }
    public string? Repo { get; init; }
    public string? Ended { get; init; }
    public bool IsArchived { get; init; }
    public bool IsDone { get; init; }
    public RowPr? Pr { get; init; }
    /// <summary>The open ask waiting on it, owner only.</summary>
    public string? Ask { get; init; }
    /// <summary>The live session on it and how it is doing.</summary>
    public SessionHealth? Health { get; init; }
    public string? SharedId { get; init; }

    /// <summary>The link that opens it from chat or a session.</summary>
    public string Link => $"loom://work/{Id}";

    /// <summary>What an open ask on a card says.</summary>
    public static string AskWords(string ask) => ask switch
    {
        "merge_gate" or "gate" or "approval" => "Waits on you",
        "review" => "Review waits",
        _ => "Decision open",
    };

    /// <summary>Copy for an agent: id, title, stage, what it waits on and its links, as Markdown.</summary>
    public string AgentBrief()
    {
        var lines = new List<string> { $"**{Id}**: {Title}", "", $"- Stage: {Stages.Name(Stage)} (from facts)", $"- Plan: {Lane[..1].ToUpperInvariant()}{Lane[1..]}" };
        if (Ask is { } ask) lines.Add($"- Waits on: the owner ({AskWords(ask).ToLowerInvariant()})");
        if (Health is { } health) lines.Add($"- Session: {health.Words}");
        if (Pr is { } pr) lines.Add($"- PR: {pr.Url}");
        if (SharedId is { } shared) lines.Add($"- Carries out: {shared}");
        lines.Add($"- Link: {Link}");
        lines.Add($"- Show it: `loom work show {Id}`");
        return string.Join("\n", lines);
    }

    /// <summary>A short id to show: the local key, or the shared id's last characters.</summary>
    public string ShortId => Kind == Kinds.Agent ? Id : "S-" + Id[Math.Max(0, Id.Length - 5)..];

    public AppModel.Selection Selection => Kind == Kinds.Shared ? new AppModel.Selection.Shared(Id) : new AppModel.Selection.Agent(Id);

    public static BoardItem From(SharedCard card) => new()
    {
        Kind = Kinds.Shared,
        Id = card.Id,
        Title = card.Title,
        Stage = card.Stage,
        Lane = Lanes.Contains(card.Horizon) ? card.Horizon : "now",
        Rank = card.Rank,
        Assignee = card.Assignee,
        Labels = card.Labels,
        Module = card.Parent,
        Repo = card.Repo,
        Ended = card.Ended,
        IsArchived = card.ArchivedAt is not null,
        IsDone = card.Ended == "closed" || card.Stage == "in_prod",
        Ask = card.Ask,
        Health = card.Health,
    };

    public static BoardItem From(AgentCard card) => new()
    {
        Kind = Kinds.Agent,
        Id = card.Id,
        Title = card.Title,
        Stage = card.Stage,
        Lane = card.Horizon is { } horizon && Lanes.Contains(horizon) ? horizon : "now",
        Rank = card.PlanRank ?? 0,
        // The session on it shows as its health, not as an owner chip: on this laptop every item is the owner's.
        Assignee = null,
        Labels = card.Areas ?? [],
        Module = card.ParentId,
        Repo = card.Repo,
        Ended = card.State == "cancelled" ? "cancelled" : null,
        IsDone = card.State == "done" || card.Stage == "in_prod",
        Pr = card.Pr,
        Ask = card.Ask,
        Health = card.Health,
        SharedId = card.SharedId,
    };

    /// <summary>The lane <paramref name="offset"/> steps away, or null past either end.</summary>
    public static string? MovedLane(string lane, int offset)
    {
        var index = Array.IndexOf(Lanes, lane) + offset;
        return index >= 0 && index < Lanes.Length && Array.IndexOf(Lanes, lane) >= 0 ? Lanes[index] : null;
    }
}

/// <summary>The board's filters: the space (null is every space), assignees, labels, a module and stages.</summary>
public sealed class BoardFilter
{
    public string? SpaceKey { get; set; }
    public HashSet<string> Assignees { get; } = [];
    public HashSet<string> Labels { get; } = [];
    public HashSet<string> Stages { get; } = [];
    public string? Module { get; set; }
    /// <summary>The board shows archived items only, instead of the open ones.</summary>
    public bool ShowsArchived { get; set; }

    public bool HasFilters => Assignees.Count > 0 || Labels.Count > 0 || Stages.Count > 0 || Module is not null || ShowsArchived;

    public void Clear()
    {
        Assignees.Clear();
        Labels.Clear();
        Stages.Clear();
        Module = null;
        ShowsArchived = false;
    }

    public bool InSpace(BoardItem item, IReadOnlyList<Space> spaces) =>
        SpaceKey is null || spaces.FirstOrDefault(s => s.Key == SpaceKey) is not { } space || space.Holds(item.Repo);

    public bool Matches(BoardItem item, IReadOnlyList<Space> spaces)
    {
        if (!InSpace(item, spaces)) return false;
        if (Assignees.Count > 0 && !Assignees.Contains(item.Assignee ?? "")) return false;
        if (Labels.Count > 0 && !item.Labels.Any(Labels.Contains)) return false;
        if (Module is not null && item.Module != Module) return false;
        if (Stages.Count > 0 && !Stages.Contains(item.Stage)) return false;
        return true;
    }

    /// <summary>The space <paramref name="offset"/> steps from the current one; every space sits before the first.</summary>
    public string? Adjacent(IReadOnlyList<Space> spaces, int offset)
    {
        var keys = new List<string?> { null };
        keys.AddRange(spaces.Select(s => s.Key));
        var index = keys.IndexOf(SpaceKey);
        var next = Math.Clamp(index + offset, 0, keys.Count - 1);
        return keys[next];
    }
}

/// <summary>How far a group (a module or a label) has come: its items and how many are done.</summary>
public sealed record GroupProgress(string Key, string Title, int Done, int Total, IReadOnlyList<BoardItem> Items)
{
    public static IReadOnlyList<GroupProgress> Modules(IEnumerable<BoardItem> items, Func<string, string?> titleOf) =>
        items.Where(i => i.Module is not null && !i.IsArchived).GroupBy(i => i.Module!)
            .Select(g => new GroupProgress(g.Key, titleOf(g.Key) ?? g.Key, g.Count(i => i.IsDone), g.Count(), g.ToList()))
            .OrderBy(g => g.Title, StringComparer.CurrentCulture).ToList();

    /// <summary>The board's list: every item under its module ("No module" last), modules by title, each group sorted
    /// closest to shipping first.</summary>
    public static IReadOnlyList<GroupProgress> ByModule(IEnumerable<BoardItem> items, Func<string, string?> titleOf) =>
        items.GroupBy(i => i.Module ?? "")
            .Select(g => new GroupProgress(g.Key, g.Key.Length == 0 ? "No module" : titleOf(g.Key) ?? g.Key, g.Count(i => i.IsDone), g.Count(),
                g.OrderByDescending(i => Array.IndexOf(Loom.Core.Stages.Order, i.Stage)).ThenBy(i => i.Id, StringComparer.Ordinal).ToList()))
            .OrderBy(g => g.Key.Length == 0).ThenBy(g => g.Title, StringComparer.CurrentCulture).ToList();

    public static IReadOnlyList<GroupProgress> Labels(IEnumerable<BoardItem> items) =>
        items.Where(i => !i.IsArchived).SelectMany(i => i.Labels.Select(label => (label, i))).GroupBy(p => p.label)
            .Select(g => new GroupProgress(g.Key, g.Key, g.Count(p => p.i.IsDone), g.Count(), g.Select(p => p.i).ToList()))
            .OrderBy(g => g.Title, StringComparer.CurrentCulture).ToList();
}

/// <summary>A shared item edit (shared.edit): only the fields that changed are sent.</summary>
public static class SharedEdit
{
    /// <summary>The fields that differ from the item; null clears an assignee or parent.</summary>
    public static Dictionary<string, object?> Changes(SharedCard item, string title, string body, string? assignee, string? parent, string labels, string? repo = null, bool repoShown = false)
    {
        var changes = new Dictionary<string, object?>();
        if (title.Trim() != item.Title && title.Trim().Length > 0) changes["title"] = title.Trim();
        if (body != item.Body) changes["body"] = body;
        if (assignee != item.Assignee) changes["assignee"] = assignee;
        if (parent != item.Parent) changes["parent"] = parent;
        if (repoShown && repo != item.Repo) changes["repo"] = repo;
        var list = labels.Split(',', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries).Distinct().ToList();
        if (!list.SequenceEqual(item.Labels)) changes["labels"] = list;
        return changes;
    }
}
