using System.Text.Json;
using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>Small helpers the pages share for one-off actions: run an operation, show loom's refusal, reload.</summary>
internal static class Act
{
    public static async Task<JsonElement?> Run(MainWindow shell, string operation, object? args)
    {
        try
        {
            return await shell.Model.CallAsync(operation, args);
        }
        catch (LoomException error)
        {
            shell.ShowError(error.Message);
            return null;
        }
    }

    /// <summary>Asks for one line of text; null when cancelled.</summary>
    public static async Task<string?> Ask(MainWindow shell, string title, string header, string text = "", bool multiline = false)
    {
        if (shell.Content.XamlRoot is null) return null;
        var box = new TextBox { Header = header, Text = text, AcceptsReturn = multiline, TextWrapping = TextWrapping.Wrap, MinHeight = multiline ? 100 : 0 }.Id("ask-text");
        var dialog = new ContentDialog
        {
            XamlRoot = shell.Content.XamlRoot,
            Title = title,
            Content = box.Width(440),
            PrimaryButtonText = "OK",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
        }.Id("ask-sheet");
        return await dialog.ShowAsync() == ContentDialogResult.Primary ? box.Text : null;
    }

    /// <summary>Shows any answer in full, read-only.</summary>
    public static async Task Show(MainWindow shell, string title, FrameworkElement content, string close = "Close")
    {
        if (shell.Content.XamlRoot is null) return;
        var dialog = new ContentDialog
        {
            XamlRoot = shell.Content.XamlRoot,
            Title = title,
            Content = Ui.Scroll(content).Width(560),
            CloseButtonText = close,
        }.Id("detail-sheet");
        await dialog.ShowAsync();
    }
}

/// <summary>Decisions: what is open (the owner's answers, a typed answer, Explain more, Done), answered (change the
/// answer, Done, Drop), done and dropped; the owner's away status; a plan an agent approved waits here for the
/// owner's own Approve and create.</summary>
public sealed class DecisionsPage : RemotePage
{
    private readonly Segmented state = new("decisions", ["Open", "Answered", "Done", "Dropped"]);
    private JsonElement? now;

    public DecisionsPage(MainWindow shell) : base(shell, "decisions-page") => state.Changed += Reload;

    protected override (string, object?) Source => ("decision.list", new { state = state.Value.ToLowerInvariant() });

    public override void Shown()
    {
        base.Shown();
        _ = LoadNowAsync();
    }

    private async Task LoadNowAsync()
    {
        now = await Act.Run(Shell, "now.get", null);
        Draw();
    }

    protected override FrameworkElement Build(JsonElement data)
    {
        var rows = data.List().Select(Row).ToList();
        return Paged("Decisions", Ui.Columns("auto, *, auto", state.Element, new Grid(), Away()), Section($"{state.Value} decisions", rows));
    }

    private FrameworkElement Away()
    {
        if (now is { } view && view.Bool("away"))
        {
            var until = view.Field("presence")?.Str("away_until");
            return Ui.Row(8, Ui.Caption($"Away until {until}"), Ui.Button("I’m back", () => _ = SetAway(null)).Id("presence-back"));
        }
        var away = new DropDownButton { Content = "Away" }.Id("presence-away");
        var menu = new MenuFlyout();
        foreach (var span in new[] { "2h", "12h", "1d", "3d" }) menu.Items.Add(Ui.Item($"For {span}", () => _ = SetAway(span), null, $"away-{span}"));
        away.Flyout = menu;
        return away;
    }

    private async Task SetAway(string? span)
    {
        now = await Act.Run(Shell, "presence.set", span is null ? new { } : new { away_for = span }) ?? now;
        Draw();
    }

    private UIElement Row(JsonElement decision)
    {
        var id = decision.Str("id") ?? "";
        var header = Ui.Row(8, Ui.Mono(id));
        if (decision.Str("gate_for") is { } gate) header.Children.Add(Ui.Chip($"{gate.Capitalized()} gate", Ui.CautionSoft));
        header.Children.Add(Ui.Text(decision.Str("what") ?? "", 15, FontWeights.SemiBold, wrap: true));
        var column = Ui.Column(6, Ui.Columns("*, auto", header, Ui.Caption(Ui.Ago(decision.Str("opened_at")))),
            Ui.Prose(decision.Str("ask") ?? ""), Ui.Prose(decision.Str("unblocks") ?? "", Ui.TextSecondary));
        if (decision.Str("answer") is { } answer)
        {
            column.Children.Add(Ui.Caption($"Answered “{answer}” by {decision.Str("answered_by")} {Ui.Ago(decision.Str("answered_at"))}"));
        }
        var actions = Ui.Row(8);
        switch (decision.Str("state"))
        {
            case "open":
                var options = decision.List("options").Select(o => o.GetString() ?? "").ToList();
                if (options.Count == 0) options = ["Approve", "Reject"];
                for (var index = 0; index < options.Count; index++)
                {
                    var label = options[index];
                    var button = Ui.Button(label, () => _ = Answer(id, label), accent: index == 0).Id($"decide-{id}-{index}", label);
                    button.IsEnabled = !Model.IsActing;
                    actions.Children.Add(button);
                }
                actions.Children.Add(Ui.Button("Type an answer…", () => _ = Typed(id)).Id($"typed-{id}"));
                actions.Children.Add(Ui.Button("Explain more", () => _ = Then(Act.Run(Shell, "decision.explain", new { id }))).Id($"explain-{id}"));
                actions.Children.Add(Ui.Button("Done", () => _ = Then(Act.Run(Shell, "decision.done", new { id }))).Id($"done-{id}"));
                break;
            case "answered":
                actions.Children.Add(Ui.Button("Change the answer…", () => _ = Supersede(id)).Id($"supersede-{id}"));
                actions.Children.Add(Ui.Button("Done", () => _ = Then(Act.Run(Shell, "decision.done", new { id }))).Id($"done-{id}"));
                actions.Children.Add(Ui.Button("Drop", () => _ = Then(Act.Run(Shell, "decision.drop", new { id }))).Id($"drop-{id}"));
                break;
        }
        actions.Children.Add(Ui.Button("Details", () => _ = Details(id)).Id($"details-{id}"));
        column.Children.Add(actions);
        return Ui.Card(column).Id($"decision-row-{id}");
    }

    private async Task Then(Task<JsonElement?> act)
    {
        await act;
        Reload();
    }

    private async Task Answer(string id, string answer)
    {
        await Model.AnswerAsync(id, answer);
        Reload();
    }

    private async Task Typed(string id)
    {
        if (await Act.Ask(Shell, $"Answer {id}", "Your answer") is { Length: > 0 } text) await Answer(id, text.Trim());
    }

    private async Task Supersede(string id)
    {
        if (await Act.Ask(Shell, $"Change the answer to {id}", "New answer") is not { Length: > 0 } answer) return;
        var reason = await Act.Ask(Shell, $"Change the answer to {id}", "Why it changed") ?? "";
        await Then(Act.Run(Shell, "decision.supersede", new { id, answer = answer.Trim(), reason = reason.Trim() }));
    }

    /// <summary>The decision with its events and answers; a plan an agent approved waits for the owner's own create.</summary>
    private async Task Details(string id)
    {
        if (await Act.Run(Shell, "decision.get", new { id }) is not { } view) return;
        var content = Ui.Column(10);
        if (view.Bool("owner_confirms") && view.Field("decision")?.Str("work_id") is { } work)
        {
            content.Children.Add(Ui.Prose("An agent approved this plan for you. It waits for your own Approve and create."));
            content.Children.Add(Ui.Button("Approve and create", () => _ = Then(Act.Run(Shell, "plan.approve", new { id = work, decision = id })), accent: true).Id($"plan-approve-{id}"));
        }
        content.Children.Add(JsonView.Build(view));
        await Act.Show(Shell, id, content);
    }
}

/// <summary>Agents and runs: live and recent agents (message a session, its claims, areas and name), coordination,
/// capacity and the team's merged and open PRs.</summary>
public sealed class RunsPage : RemotePage
{
    private readonly Segmented tab = new("runs", ["Agents", "Coordination", "Capacity", "Team"]);

    public RunsPage(MainWindow shell) : base(shell, "runs-page") => tab.Changed += Reload;

    protected override (string, object?) Source => tab.Value switch
    {
        "Coordination" => ("coord.get", null),
        "Capacity" => ("capacity.get", null),
        "Team" => ("team.get", null),
        _ => ("agents.list", null),
    };

    protected override FrameworkElement Build(JsonElement data)
    {
        if (tab.Value == "Capacity")
        {
            var limits = data.List("limits").Select(l => (UIElement)Line(l.Str("name") ?? "", $"{l.Real("load")} of {l.Real("limit")?.ToString() ?? "∞"}",
                l.Str("status"), l.Str("detail"))).ToList();
            return Paged("Agents and runs", tab.Element, Ui.Prose(data.Str("line") ?? "", Ui.TextSecondary), Section("Limits", limits),
                Ui.Button("Change capacity…", () => _ = SetCapacity()).Id("capacity-set"));
        }
        if (tab.Value != "Agents") return Paged("Agents and runs", tab.Element, JsonView.Build(data));
        var rows = (data.ValueKind == JsonValueKind.Array ? data.List() : data.List("agents")).Select(Row).ToList();
        return Paged("Agents and runs", tab.Element, Section("Live and recent", rows, "No agent is running."));
    }

    private UIElement Row(JsonElement run)
    {
        var name = run.First("name", "session_name", "kind") ?? "agent";
        var facts = Ui.Row(12, Ui.Caption(run.Str("exec_state")?.Words() ?? ""), Ui.Caption(run.Str("model") ?? ""), Ui.Caption(Ui.Ago(run.Str("last_seen_at"))));
        var column = Ui.Column(4, Ui.Columns("*, auto", Ui.BodyStrong(name), facts));
        if (run.Field("work") is { } item) column.Children.Add(Ui.Caption($"{item.Str("title")} · {item.Str("id")}"));
        if (run.Field("stop") is { } stop) column.Children.Add(Ui.Prose($"Stopped: {stop.Str("why")?.Words()} {stop.Str("message")}", Ui.Caution));
        if (run.Str("summary") is { } summary) column.Children.Add(Ui.Prose(summary, Ui.TextSecondary));
        var actions = Ui.Row(8);
        if (run.Str("id") is { } id) actions.Children.Add(Ui.Button("Run details", () => _ = Show("run.get", id, name)).Id($"run-details-{id}"));
        if (run.Str("session_id") is { } session)
        {
            actions.Children.Add(Ui.Button("Session…", () => _ = Session(session, name)).Id($"session-{session}"));
            if (run.Str("ended_at") is null) actions.Children.Add(Ui.Button("Message", () => _ = Message(session, name)).Id($"message-{session}"));
        }
        column.Children.Add(actions);
        return Ui.Card(column).Id($"run-{run.Str("id")}");
    }

    private async Task Show(string operation, string id, string title)
    {
        if (await Act.Run(Shell, operation, new { id }) is { } view) await Act.Show(Shell, title, JsonView.Build(view));
    }

    private async Task Message(string session, string name)
    {
        if (await Act.Ask(Shell, $"Message {name}", "Message", multiline: true) is { Length: > 0 } text)
        {
            await Act.Run(Shell, "session.message", new { id = session, text = text.Trim() });
        }
    }

    /// <summary>A session: its claims and areas (each releasable by the owner), its name and its messages.</summary>
    private async Task Session(string id, string name)
    {
        if (await Act.Run(Shell, "session.get", new { id }) is not { } view) return;
        var content = Ui.Column(10);
        content.Children.Add(Ui.Button("Rename…", () => _ = Rename(id, name)).Id($"session-rename-{id}"));
        content.Children.Add(Ui.Heading("Claims", view.List("claims").Count));
        foreach (var claim in view.List("claims"))
        {
            var kind = claim.Str("kind");
            var target = claim.Str("target");
            content.Children.Add(Ui.Columns("*, auto", Ui.Prose($"{kind}: {target}"),
                Ui.Button("Release", () => _ = Act.Run(Shell, "claim.release", new { kind, target }))));
        }
        content.Children.Add(Ui.Heading("Areas", view.List("areas").Count));
        foreach (var area in view.List("areas"))
        {
            var repo = area.Str("repo");
            var glob = area.Str("glob");
            content.Children.Add(Ui.Columns("*, auto", Ui.Prose($"{repo} {glob}"),
                Ui.Button("Release", () => _ = Act.Run(Shell, "area.release", new { repo, glob }))));
        }
        content.Children.Add(Ui.Heading("Messages", view.List("messages").Count));
        foreach (var message in view.List("messages").TakeLast(30))
        {
            content.Children.Add(Ui.Prose($"{message.First("from_name", "from_actor")} → {message.Str("to")}: {message.Str("text")}", null, 13));
        }
        await Act.Show(Shell, name, content);
        Reload();
    }

    private async Task Rename(string id, string name)
    {
        if (await Act.Ask(Shell, "Rename the session", "Name", name) is { Length: > 0 } text) await Act.Run(Shell, "session.name", new { id, name = text.Trim() });
    }

    private async Task SetCapacity()
    {
        if (await Act.Ask(Shell, "Change capacity", "Builders at once") is not { Length: > 0 } text || !int.TryParse(text, out var builders)) return;
        var why = await Act.Ask(Shell, "Change capacity", "Why") ?? "";
        await Act.Run(Shell, "capacity.set", new { builders, why = why.Trim() });
        Reload();
    }
}

/// <summary>What happened, newest first: pushes, PRs, CI, deploys, releases, stage changes, evidence, decisions and
/// room messages, from facts (feed.get).</summary>
public sealed class FeedPage : RemotePage
{
    private readonly Segmented kind = new("feed", ["All", "PR", "CI", "Release", "Decision", "Room"]);

    public FeedPage(MainWindow shell) : base(shell, "feed-page") => kind.Changed += Reload;

    protected override (string, object?) Source => kind.Value == "All"
        ? ("feed.get", new { limit = 100 })
        : ("feed.get", new { limit = 100, kind = kind.Value.ToLowerInvariant() });

    protected override FrameworkElement Build(JsonElement data)
    {
        var lines = (data.ValueKind == JsonValueKind.Array ? data.List() : data.List("lines")).Select(line =>
        {
            var works = string.Join(", ", line.List("works").Select(w => w.Str("id")));
            var row = Ui.Column(2, Ui.Columns("*, auto", Ui.Prose(line.Str("text") ?? ""), Ui.Caption(Ui.Ago(line.Str("at")))),
                Ui.Caption($"{line.Str("who")} · {line.Str("kind")} · {line.Str("repo")} {works}"));
            if (line.Field("pr") is { } pr && pr.Str("url") is { } url)
            {
                var link = new HyperlinkButton { Content = $"#{pr.Num("number")} {pr.Str("title")}", Padding = new Thickness(0) };
                link.Click += (_, _) => Ui.Open(url);
                row.Children.Add(link);
            }
            return (UIElement)row.Margin(8, 4, 8, 4);
        }).ToList();
        return Paged("Feed", kind.Element, Section("Newest first", lines, "Nothing happened yet."));
    }
}

/// <summary>An item's own page: where it stands, the next step, its proofs, PRs, decisions, comments and handoff,
/// with comment, handoff, plan and PR link actions (work.*). Opened from the item panel.</summary>
public sealed class WorkPage : RemotePage
{
    private string id = "";

    public WorkPage(MainWindow shell) : base(shell, "work-page") { }

    public void Show(string item)
    {
        id = item;
        Shown();
    }

    protected override (string, object?) Source => ("work.get", new { id });

    protected override FrameworkElement Build(JsonElement data)
    {
        var work = data.Field("work") ?? data;
        var parts = new List<UIElement>
        {
            Ui.Row(8, Ui.Mono(id), Ui.Chip((data.Field("standing")?.Str("stage") ?? work.Str("stage") ?? "").Words()), Ui.Caption(work.Str("horizon") ?? "")),
        };
        if (work.Str("body_md") is { Length: > 0 } body) parts.Add(Ui.Prose(body));
        if (data.Field("next") is { } next) parts.Add(Ui.Card(Ui.Column(4, Ui.BodyStrong("Next step"), Ui.Prose(next.First("text", "step", "what") ?? Json.Text(next)))));
        var actions = Ui.Row(8,
            Ui.Button("Comment…", () => _ = Comment()).Id("work-comment"),
            Ui.Button("Handoff note…", () => _ = Handoff(data.Field("handoff")?.Str("body_md") ?? "")).Id("work-handoff"),
            Ui.Button("Link a PR…", () => _ = LinkPr()).Id("work-pr-link"),
            Ui.Button("Why this stage", () => _ = Why()).Id("work-why"));
        var plan = new DropDownButton { Content = "Plan" }.Id("work-plan");
        var menu = new MenuFlyout();
        foreach (var lane in BoardItem.Lanes) menu.Items.Add(Ui.Item(lane.Capitalized(), () => _ = Then(Act.Run(Shell, "work.plan", new { id, horizon = lane }))));
        plan.Flyout = menu;
        actions.Children.Add(plan);
        parts.Add(actions);
        var prs = data.List("prs").Select(pr =>
        {
            var url = pr.Str("url") ?? "";
            var link = new HyperlinkButton { Content = $"#{pr.Num("number")} {pr.Str("title")} · {pr.Str("state")} · CI {pr.Str("ci")}" };
            link.Click += (_, _) => Ui.Open(url);
            return (UIElement)Ui.Columns("*, auto", link, Ui.Button("Not this item's", () => _ = Then(Act.Run(Shell, "work.pr.dismiss", new { id, pr = url }))));
        }).ToList();
        parts.Add(Section("Pull requests", prs));
        parts.Add(Section("Decisions", data.List("decisions").Select(d => (UIElement)Line(d.Str("what") ?? "", d.Str("id"), d.Str("state"), d.Str("answer"))).ToList()));
        parts.Add(Section("Evidence", data.List("evidence").Select(e => (UIElement)Line(e.First("summary", "kind") ?? "", e.Str("kind"), Ui.Ago(e.Str("at")))).ToList()));
        parts.Add(Section("Comments", data.List("comments").Select(c => (UIElement)Ui.Column(2, Ui.Columns("*, auto", Ui.BodyStrong(c.First("author", "actor_id") ?? ""), Ui.Caption(Ui.Ago(c.Str("at")))),
            Ui.Prose(c.Str("body_md") ?? c.Str("body") ?? "")).Margin(8, 4, 8, 4)).ToList()));
        if (data.Field("handoff") is { } handoff) parts.Add(Section("Handoff", [Ui.Prose(handoff.Str("body_md") ?? Json.Text(handoff))]));
        if (data.Field("matrix") is { } matrix) parts.Add(Ui.Column(4, Ui.Heading("Proof matrix"), JsonView.Build(matrix)));
        return Paged(work.Str("title") ?? id, parts.ToArray());
    }

    private async Task Then(Task<JsonElement?> act)
    {
        await act;
        Reload();
    }

    private async Task Comment()
    {
        if (await Act.Ask(Shell, "Comment", "Comment (Markdown)", multiline: true) is { Length: > 0 } text)
        {
            await Then(Act.Run(Shell, "work.comment", new { id, body_md = text, mirror = false }));
        }
    }

    private async Task Handoff(string current)
    {
        if (await Act.Ask(Shell, "Handoff note", "What the next person needs (Markdown)", current, multiline: true) is { } text)
        {
            await Then(Act.Run(Shell, "work.handoff.set", new { id, body_md = text }));
        }
    }

    private async Task LinkPr()
    {
        if (await Act.Ask(Shell, "Link a pull request", "PR link") is { Length: > 0 } pr) await Then(Act.Run(Shell, "work.pr.link", new { id, pr = pr.Trim() }));
    }

    private async Task Why()
    {
        if (await Act.Run(Shell, "work.why", new { id }) is { } why) await Act.Show(Shell, $"Why {id} is where it is", JsonView.Build(why));
    }
}
