using System.Text.Json;

namespace Loom.Core;

// The shapes the desktop operations answer with (loom/src/contract, loom/src/domain/ops/today_board.rs). Names follow
// the JSON through the snake_case policy in Envelope.Options; fields the app never reads are left out.

public sealed record ChangePage
{
    public long NextSeq { get; init; }
    public bool Changed { get; init; }
    public bool HasMore { get; init; }
}

/// <summary>An item as Today and the agent board list it: its stage (from facts), its PR and that PR's CI, who is on it.</summary>
public sealed record AgentCard
{
    public string Id { get; init; } = "";
    public string Title { get; init; } = "";
    /// <summary>The item as people call it.</summary>
    public string Short { get; init; } = "";
    public string Stage { get; init; } = "";
    /// <summary>Where it sits: worked_on, in_review, ready_to_ship or not_moving; null when planned or finished. An ask is beside it, in Ask.</summary>
    public string? Place { get; init; }
    public RowPr? Pr { get; init; }
    public string? On { get; init; }
    public string? State { get; init; }
    public string? Horizon { get; init; }
    public double? PlanRank { get; init; }
    public string? Repo { get; init; }
    public string? ParentId { get; init; }
    public List<string>? Areas { get; init; }
    public string? AccountableId { get; init; }
    /// <summary>When it reached its stage.</summary>
    public string? StageSince { get; init; }
    public StageCause? StageCause { get; init; }
    /// <summary>The open ask waiting on it (merge_gate, gate, review, approval, decision): the owner's window only.</summary>
    public string? Ask { get; init; }
    /// <summary>What the open ask asks, in a few words.</summary>
    public string? AskName { get; init; }
    public SessionHealth? Health { get; init; }
    /// <summary>The shared item it carries out.</summary>
    public string? SharedId { get; init; }
}

public sealed record StageCause
{
    public string Kind { get; init; } = "";
    public string Actor { get; init; } = "";
}

/// <summary>The live session on an item: working, quiet for <see cref="Minutes"/>, or waiting on the owner.</summary>
public sealed record SessionHealth
{
    public string Session { get; init; } = "";
    public string State { get; init; } = "";
    public int Minutes { get; init; }

    public string Words => State switch
    {
        "quiet" => $"{Session} quiet {Minutes} min",
        "waits" => $"{Session} waits on you",
        _ => $"{Session} working",
    };
}

/// <summary>agent.list: the agent board's items, the live sessions and the builder slots in use.</summary>
public sealed record AgentBoard
{
    public List<AgentCard> Items { get; init; } = [];
    public List<LiveSession> Sessions { get; init; } = [];
    public Builders? Builders { get; init; }
}

public sealed record LiveSession
{
    public string Id { get; init; } = "";
    public string Name { get; init; } = "";
    public string State { get; init; } = "";
    public int Minutes { get; init; }
    /// <summary>What it waits for or is on, in one line.</summary>
    public string Line { get; init; } = "";
    public WorkRef? Work { get; init; }
}

public sealed record Builders
{
    public int Load { get; init; }
    public int? Limit { get; init; }
    public bool Full { get; init; }
}

public sealed record RowPr
{
    public long Number { get; init; }
    public string Url { get; init; } = "";
    public string State { get; init; } = "";
    public string Ci { get; init; } = "";
}

public sealed record TodaySnapshot
{
    public string Date { get; init; } = "";
    public bool Owner { get; init; }
    public List<OwnerAsk> Decisions { get; init; } = [];
    public List<RoomAsk> Asks { get; init; } = [];
    public List<ReviewLink> Reviews { get; init; } = [];
    public List<AgentCard> Blocked { get; init; } = [];
    public List<AgentCard> Today { get; init; } = [];
    public List<AgentCard> InProgress { get; init; } = [];
    public List<AgentCard> DoneToday { get; init; } = [];
    public List<string> Warnings { get; init; } = [];
    /// <summary>The owner's answers no session has read yet.</summary>
    public List<JsonElement> NotPickedUp { get; init; } = [];
    /// <summary>The owner's open asks as full cards (the core's ask card), answerable where they are shown.</summary>
    public List<JsonElement> Cards { get; init; } = [];
    /// <summary>Why this window shows no decisions: agent_session (with the session's name), no_owner or not_owner.</summary>
    public HiddenReason? Hidden { get; init; }
    public InFlight InFlight { get; init; } = new();
    public Flight Flight { get; init; } = new();
    public List<Moved> MovedToday { get; init; } = [];

    /// <summary>Asks, room questions and reviews: the one count every surface shows.</summary>
    public int NeedsYouCount => Cards.Count + Asks.Count + Reviews.Count;
}

/// <summary>In-flight work by what it waits on: a run, a review, or a release.</summary>
public sealed record InFlight
{
    public List<AgentCard> Building { get; init; } = [];
    public List<AgentCard> InReview { get; init; } = [];
    public List<AgentCard> Merged { get; init; } = [];
    public int Count => Building.Count + InReview.Count + Merged.Count;
}

/// <summary>The per-person limit (Building plus In review) and the nudge for merged work waiting to ship.</summary>
public sealed record Flight
{
    public int Limit { get; init; } = 4;
    public int ShipDays { get; init; } = 2;
    public List<FlightWarning> Warnings { get; init; } = [];
}

public sealed record FlightWarning
{
    public string Kind { get; init; } = "";
    public string Title { get; init; } = "";
    public string Detail { get; init; } = "";
}

/// <summary>One of the day's moves: a stage reached, a merge, a failed CI.</summary>
public sealed record Moved
{
    public string At { get; init; } = "";
    public string Work { get; init; } = "";
    public string Title { get; init; } = "";
    public string Tone { get; init; } = "";
    public string What { get; init; } = "";
    public string? Detail { get; init; }
}

public sealed record HiddenReason
{
    public string Reason { get; init; } = "";
    public string? Session { get; init; }
    public string? Me { get; init; }
}

/// <summary>A decision waiting on the owner, with everything loom wrote for it.</summary>
public sealed record OwnerAsk
{
    public string Id { get; init; } = "";
    public string What { get; init; } = "";
    public string Ask { get; init; } = "";
    public string Unblocks { get; init; } = "";
    public List<string> Options { get; init; } = [];
    public AskContext Context { get; init; } = new();
    public string? GateFor { get; init; }
    public WorkRef? Work { get; init; }
    public string? SessionName { get; init; }
    public string OpenedAt { get; init; } = "";

    /// <summary>The answers offered: the decision's own options, or Approve and Reject.</summary>
    public IReadOnlyList<string> Answers => Options.Count > 0 ? Options : ["Approve", "Reject"];
}

public sealed record AskContext
{
    public string? Situation { get; init; }
    public List<string> Descriptions { get; init; } = [];
    public List<AskField>? Fields { get; init; }
    public AskDiff? Diff { get; init; }
    public string? Verify { get; init; }
}

public sealed record AskField
{
    public string Name { get; init; } = "";
    public string Value { get; init; } = "";
}

public sealed record AskDiff
{
    public string Before { get; init; } = "";
    public string After { get; init; } = "";
}

public sealed record WorkRef
{
    public string Id { get; init; } = "";
    public string Title { get; init; } = "";
}

public sealed record RoomAsk
{
    public string Id { get; init; } = "";
    public string Text { get; init; } = "";
    public string? FromName { get; init; }
    public string At { get; init; } = "";
    public string? Work { get; init; }
}

public sealed record ReviewLink
{
    public string? Title { get; init; }
    public string Url { get; init; } = "";
    public long? Number { get; init; }
    public string? Ci { get; init; }
    public string? OpenedAt { get; init; }
}

public sealed record Teammate
{
    public string Id { get; init; } = "";
    public string? Name { get; init; }
    public string Label => Name ?? Id;
}

public sealed record SharedCard
{
    public string Id { get; init; } = "";
    public string Title { get; init; } = "";
    /// <summary>The item as people call it.</summary>
    public string Short { get; init; } = "";
    public string Body { get; init; } = "";
    public string? Assignee { get; init; }
    public string? Parent { get; init; }
    public string Stage { get; init; } = "";
    public string Horizon { get; init; } = "now";
    public long Rank { get; init; }
    public List<string> Labels { get; init; } = [];
    public string Link { get; init; } = "";
    /// <summary>The ask waiting on this laptop's items that carry it out (owner only).</summary>
    public string? Ask { get; init; }
    /// <summary>The live session on this laptop's item that carries it out.</summary>
    public SessionHealth? Health { get; init; }
    public List<SharedPart> Parts { get; init; } = [];
    public List<FieldChange> History { get; init; } = [];
    public List<SharedComment> Comments { get; init; } = [];
    /// <summary>"cancelled" or "closed" once it ended: shown apart from its stage, which comes only from facts.</summary>
    public string? Ended { get; init; }
    public string? Repo { get; init; }
    public string? ArchivedAt { get; init; }

    public bool IsOpen => Ended is null;
}

public sealed record SharedPart
{
    public AgentLink Link { get; init; } = new();
    public string Stage { get; init; } = "";
}

public sealed record AgentLink
{
    public string Laptop { get; init; } = "";
    public string LocalId { get; init; } = "";
}

public sealed record SharedComment
{
    public string Id { get; init; } = "";
    public string Author { get; init; } = "";
    public string Body { get; init; } = "";
    public string At { get; init; } = "";
}

public sealed record FieldChange
{
    public string Field { get; init; } = "";
    public JsonElement Old { get; init; }
    public JsonElement New { get; init; }
    public string Actor { get; init; } = "";
    public string At { get; init; } = "";
}

public sealed record SharedDraft(string Title, string Body, string? Parent, string? Assignee, List<string> Labels, string Horizon);

public sealed record SharedOrder(string Id, string? Before, string Horizon);

public sealed record AgentDetail
{
    public AgentDetailBody Detail { get; init; } = new();
    public string? SharedId { get; init; }
    public List<FieldChange> History { get; init; } = [];
    /// <summary>Facts, edits and stage changes with their causes, newest first.</summary>
    public List<TimelineEntry> Timeline { get; init; } = [];
}

/// <summary>One line of an item's Activity: a fact, an edit, a stage change with its cause, or a message.</summary>
public sealed record TimelineEntry
{
    public string At { get; init; } = "";
    /// <summary>fact, edit, stage or message.</summary>
    public string Kind { get; init; } = "";
    /// <summary>ok, bad, merged, ask, stage or plain.</summary>
    public string Tone { get; init; } = "";
    public string Title { get; init; } = "";
    public string? Detail { get; init; }
}

public sealed record AgentDetailBody
{
    public AgentWork Work { get; init; } = new();
    public List<ReviewLink> Prs { get; init; } = [];
}

public sealed record AgentWork
{
    public string Id { get; init; } = "";
    public string Title { get; init; } = "";
    public string Stage { get; init; } = "";
    public string? BodyMd { get; init; }
    public string? Repo { get; init; }
    public string? Horizon { get; init; }
    public List<string>? Areas { get; init; }
    public string? StageSince { get; init; }
    public StageCause? StageCause { get; init; }
}

/// <summary>What a stage waits on to move, and the fact that moved it, in words.</summary>
public static class StageWords
{
    public static string WaitsFor(string stage) => stage switch
    {
        "planned" => "Next: a run starts on it.",
        "building" => "Next: a PR opens.",
        "in_pr" => "Next: CI and review pass, then a merge.",
        "merged" => "Next: a QA deploy or a release takes it.",
        "on_qa" => "Next: QA evidence is recorded.",
        "qa_verified" => "Next: a prod release takes it.",
        "in_prod" => "Shipped.",
        _ => "Its stage moves as facts arrive.",
    };

    /// <summary>"when PR #418 opened", from the fact that last moved the stage.</summary>
    public static string? Cause(StageCause? cause, long? pr)
    {
        var name = pr is { } n ? $"PR #{n}" : "a PR";
        return cause?.Kind switch
        {
            "pr.opened" or "pr.linked" => $"when {name} opened",
            "pr.merged" => $"when {name} merged",
            "pr.ci" => $"when CI reported on {name}",
            "run.started" => "when a run started",
            "deploy.finished" => "when a deploy finished",
            "evidence.added" => "when evidence was recorded",
            { } kind when kind.StartsWith("release.", StringComparison.Ordinal) => "when a release took it",
            _ => null,
        };
    }
}

public sealed record GithubStatus
{
    public string Host { get; init; } = "";
    public string Via { get; init; } = "none";
    public string? Login { get; init; }
    public string? Error { get; init; }
    public bool ClientIdSet { get; init; }
    public List<string> Repos { get; init; } = [];

    public bool Connected => Via is "api" or "gh";
}

public sealed record GithubSignIn
{
    public string UserCode { get; init; } = "";
    public string VerificationUri { get; init; } = "";
    public long ExpiresIn { get; init; }
    public long Interval { get; init; }
}

public sealed record GithubPoll
{
    public string State { get; init; } = "";
    public string? Login { get; init; }
    public long Interval { get; init; }
}

public sealed record GithubRepo
{
    public string FullName { get; init; } = "";
    public bool Private { get; init; }
    public bool Archived { get; init; }
    public string? Key { get; init; }
}

public sealed record RepoPick(List<string> Repos);

/// <summary>This laptop's item linked to a shared item (shared.links).</summary>
public sealed record LinkedWork
{
    public string Id { get; init; } = "";
    public string Title { get; init; } = "";
    public string Stage { get; init; } = "";
    public List<JsonElement> Prs { get; init; } = [];
    public List<JsonElement> Evidence { get; init; } = [];
    public JsonElement? Handoff { get; init; }
}

public sealed record PickResult
{
    public List<PickAdded> Added { get; init; } = [];
}

public sealed record PickAdded
{
    public string Key { get; init; } = "";
    public string Repo { get; init; } = "";
}

/// <summary>Stages as loom orders them; every stage comes only from facts.</summary>
public static class Stages
{
    public static readonly string[] Order = ["planned", "building", "in_pr", "merged", "on_qa", "qa_verified", "in_prod", "cancelled"];
    private static readonly string[] Names = ["Planned", "Building", "In PR", "Merged", "On QA", "Verified", "In prod", "Cancelled"];

    /// <summary>A stage as the stage track names it: "in_pr" is "In PR".</summary>
    public static string Name(string stage)
    {
        var index = Array.IndexOf(Order, stage);
        return index >= 0 ? Names[index] : stage.Replace('_', ' ');
    }

    /// <summary>Known stages in order, then any stage loom adds later, alphabetically.</summary>
    public static IEnumerable<string> Present(IEnumerable<string> stages)
    {
        var seen = stages.ToHashSet(StringComparer.Ordinal);
        return Order.Where(seen.Contains).Concat(seen.Except(Order).OrderBy(s => s, StringComparer.Ordinal));
    }
}
