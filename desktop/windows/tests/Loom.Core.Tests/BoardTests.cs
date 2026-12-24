using Loom.Core;
using Xunit;

namespace Loom.Core.Tests;

public class BoardTests
{
    private static SharedCard Card(string id, string horizon = "now", string? repo = null, string? assignee = null, string[]? labels = null) => new()
    {
        Id = id, Title = id, Stage = "building", Horizon = horizon, Repo = repo, Assignee = assignee, Labels = [.. labels ?? []],
    };

    private static readonly List<Space> Spaces =
    [
        new() { Key = "app", Repo = "acme/app", Name = "app" },
        new() { Key = "api", Repo = "acme/api", Name = "api" },
    ];

    [Fact]
    public void Lanes_are_plans_and_moving_stops_at_either_end()
    {
        Assert.Equal("next", BoardItem.MovedLane("now", 1));
        Assert.Equal("now", BoardItem.MovedLane("next", -1));
        Assert.Null(BoardItem.MovedLane("later", 1));
        Assert.Null(BoardItem.MovedLane("now", -1));
        Assert.Equal("now", BoardItem.From(Card("shared:x", horizon: "someday")).Lane);
    }

    [Fact]
    public void A_space_holds_its_key_name_or_slug()
    {
        Assert.True(Spaces[0].Holds("app"));
        Assert.True(Spaces[0].Holds("ACME/app"));
        Assert.False(Spaces[0].Holds("acme/api"));
        Assert.False(Spaces[0].Holds(null));
    }

    [Fact]
    public void Filters_combine_space_assignee_label_and_stage()
    {
        var filter = new BoardFilter { SpaceKey = "app" };
        var inApp = BoardItem.From(Card("shared:a", repo: "acme/app", assignee: "alex", labels: ["release"]));
        var inApi = BoardItem.From(Card("shared:b", repo: "api", assignee: "sam"));
        Assert.True(filter.Matches(inApp, Spaces));
        Assert.False(filter.Matches(inApi, Spaces));
        filter.SpaceKey = null;
        filter.Assignees.Add("sam");
        Assert.False(filter.Matches(inApp, Spaces));
        Assert.True(filter.Matches(inApi, Spaces));
        filter.Clear();
        filter.Labels.Add("release");
        Assert.True(filter.Matches(inApp, Spaces));
        Assert.False(filter.Matches(inApi, Spaces));
        filter.Clear();
        filter.Stages.Add("in_prod");
        Assert.False(filter.Matches(inApp, Spaces));
        Assert.True(filter.HasFilters);
    }

    [Fact]
    public void Spaces_cycle_with_every_space_first()
    {
        var filter = new BoardFilter();
        Assert.Equal("app", filter.Adjacent(Spaces, 1));
        filter.SpaceKey = "api";
        Assert.Equal("api", filter.Adjacent(Spaces, 1));
        Assert.Equal("app", filter.Adjacent(Spaces, -1));
        filter.SpaceKey = "app";
        Assert.Null(filter.Adjacent(Spaces, -1));
    }

    [Fact]
    public void Modules_and_labels_count_what_is_done()
    {
        var items = new[]
        {
            BoardItem.From(Card("shared:p") with { Title = "Parent" }),
            BoardItem.From(Card("shared:c1", labels: ["release"]) with { Parent = "shared:p", Stage = "in_prod" }),
            BoardItem.From(Card("shared:c2", labels: ["release"]) with { Parent = "shared:p" }),
        };
        var module = Assert.Single(GroupProgress.Modules(items, id => id == "shared:p" ? "Parent" : null));
        Assert.Equal(("Parent", 1, 2), (module.Title, module.Done, module.Total));
        var label = Assert.Single(GroupProgress.Labels(items));
        Assert.Equal(("release", 1, 2), (label.Key, label.Done, label.Total));
    }

    [Fact]
    public void Agent_rows_carry_plan_rank_repo_and_parent()
    {
        var item = BoardItem.From(new AgentCard
        {
            Id = "ACME-7", Title = "t", Stage = "in_pr", Horizon = "next", PlanRank = 2.5, Repo = "app", ParentId = "ACME-1",
            State = "in_review", Areas = ["billing"],
        });
        Assert.Equal(("next", 2.5, "app", "ACME-1", "ACME-7"), (item.Lane, item.Rank, item.Repo, item.Module, item.ShortId));
        Assert.Equal(["billing"], item.Labels);
    }

    [Fact]
    public void Agent_rows_show_their_session_not_an_owner_and_copy_as_a_brief()
    {
        var item = BoardItem.From(new AgentCard
        {
            Id = "ACME-9", Title = "Export invoices", Stage = "in_pr", Horizon = "now", On = "Tide", AccountableId = "owner",
            Ask = "merge_gate", Health = new SessionHealth { Session = "Tide", State = "quiet", Minutes = 38 },
            SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV",
        });
        Assert.Null(item.Assignee);
        Assert.Equal("Tide quiet 38 min", item.Health!.Words);
        Assert.Equal("Waits on you", BoardItem.AskWords(item.Ask!));
        var brief = item.AgentBrief();
        Assert.Contains("**ACME-9**: Export invoices", brief);
        Assert.Contains("- Stage: In PR (from facts)", brief);
        Assert.Contains("- Link: loom://work/ACME-9", brief);
        Assert.Contains("- Carries out: shared:01ARZ3NDEKTSV4RRFFQ69G5FAV", brief);
        Assert.Equal(("Verified", "someday"), (Stages.Name("qa_verified"), Stages.Name("someday")));
    }

    [Fact]
    public void The_stage_block_says_what_moved_it_and_what_it_waits_on()
    {
        Assert.Equal("when PR #418 opened", StageWords.Cause(new StageCause { Kind = "pr.opened" }, 418));
        Assert.Equal("when a PR merged", StageWords.Cause(new StageCause { Kind = "pr.merged" }, null));
        Assert.Equal("when a release took it", StageWords.Cause(new StageCause { Kind = "release.recorded" }, 1));
        Assert.Null(StageWords.Cause(new StageCause { Kind = "work.edited" }, 1));
        Assert.Equal("Next: CI and review pass, then a merge.", StageWords.WaitsFor("in_pr"));
        Assert.Equal("Shipped.", StageWords.WaitsFor("in_prod"));
    }

    [Fact]
    public void The_list_groups_by_module_closest_to_shipping_first_and_archived_is_a_filter()
    {
        var items = new[]
        {
            BoardItem.From(Card("shared:a") with { Parent = "shared:m", Stage = "building" }),
            BoardItem.From(Card("shared:b") with { Parent = "shared:m", Stage = "in_prod" }),
            BoardItem.From(Card("shared:c") with { Stage = "in_pr" }),
        };
        var groups = GroupProgress.ByModule(items, id => id == "shared:m" ? "Billing" : null);
        Assert.Equal(["Billing", "No module"], groups.Select(g => g.Title));
        Assert.Equal((1, 2), (groups[0].Done, groups[0].Total));
        Assert.Equal(["shared:b", "shared:a"], groups[0].Items.Select(i => i.Id));
        var filter = new BoardFilter { ShowsArchived = true };
        Assert.True(filter.HasFilters);
        filter.Clear();
        Assert.False(filter.ShowsArchived);
    }

    [Fact]
    public void An_edit_sends_only_what_changed_and_null_clears()
    {
        var item = Card("shared:e", assignee: "alex", labels: ["release"]) with { Body = "b", Parent = "shared:p" };
        Assert.Empty(SharedEdit.Changes(item, "shared:e", "b", "alex", "shared:p", "release"));
        var changes = SharedEdit.Changes(item, " New title ", "b", null, "shared:p", "release, docs, docs");
        Assert.Equal("New title", changes["title"]);
        Assert.True(changes.ContainsKey("assignee"));
        Assert.Null(changes["assignee"]);
        Assert.Equal(["release", "docs"], (List<string>)changes["labels"]!);
        Assert.Equal("""{"title":"New title","assignee":null,"labels":["release","docs"]}""", Envelope.Encode(changes));
        Assert.Equal("app", SharedEdit.Changes(item, "shared:e", "b", "alex", "shared:p", "release", "app", repoShown: true)["repo"]);
    }
}
