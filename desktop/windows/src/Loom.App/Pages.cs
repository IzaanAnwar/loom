using System.Globalization;
using System.Text.Json;
using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

// loom's other pages, one operation each (loom/fixtures/contract/page-args.json). Answers are the domain JSON the web
// board's API returned, read tolerantly, so a field loom adds later never breaks a page.

public sealed class OverviewPage(MainWindow shell) : RemotePage(shell, "overview-page")
{
    protected override (string, object?) Source => ("overview.get", null);

    protected override FrameworkElement Build(JsonElement data)
    {
        var counts = Ui.Row(24);
        if (data.Field("counts") is { ValueKind: JsonValueKind.Object } numbers)
        {
            foreach (var count in numbers.EnumerateObject().Where(p => p.Value.ValueKind == JsonValueKind.Number))
            {
                counts.Children.Add(Ui.Column(0, Ui.Text(count.Value.GetRawText(), 22, FontWeights.SemiBold), Ui.Caption(count.Name.Words())));
            }
        }
        var ships = data.Field("ships");
        var ready = ships?.List("ready_to_merge").Select(s => (UIElement)Line(
            s.Field("pr")?.Str("title") ?? s.Field("pr")?.Str("url") ?? "", s.Field("work")?.Str("id"))).ToList() ?? [];
        var unreleased = ships?.List("done_unreleased").Select(w => (UIElement)Line(w.Str("title") ?? "", w.Str("id"))).ToList() ?? [];
        var epics = data.List("epics").Select(Epics.Row).ToList();
        var moved = data.List("moved").Take(30).Select(e => (UIElement)Line(e.First("kind", "type") ?? "", e.Str("work_id"), Ui.Ago(e.Str("ts")))).ToList();
        return Paged("Overview", Section("This week", [counts]), Section("Ready to merge", ready),
            Section("Done, not released", unreleased), Section("Epics", epics), Section("Moved this week", moved));
    }
}

public sealed class DecisionsPage : RemotePage
{
    private readonly Segmented state = new("decisions", ["Open", "Answered", "Done", "Dropped"]);

    public DecisionsPage(MainWindow shell) : base(shell, "decisions-page") => state.Changed += Reload;

    protected override (string, object?) Source => ("decision.list", new { state = state.Value.ToLowerInvariant() });

    protected override FrameworkElement Build(JsonElement data)
    {
        var rows = data.List().Select(Row).ToList();
        return Paged("Decisions", state.Element, Section($"{state.Value} decisions", rows));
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
                break;
            case "answered":
                actions.Children.Add(Ui.Button("Done", () => _ = Act("decision.done", id)).Id($"done-{id}"));
                actions.Children.Add(Ui.Button("Drop", () => _ = Act("decision.drop", id)).Id($"drop-{id}"));
                break;
        }
        if (actions.Children.Count > 0) column.Children.Add(actions);
        return Ui.Card(column).Id($"decision-row-{id}");
    }

    private async Task Answer(string id, string answer)
    {
        await Model.AnswerAsync(id, answer);
        Reload();
    }

    private async Task Act(string operation, string id)
    {
        try
        {
            await Model.CallAsync(operation, new { id });
        }
        catch (LoomException error)
        {
            Shell.ShowError(error.Message);
        }
        Reload();
    }
}

public sealed class RunsPage(MainWindow shell) : RemotePage(shell, "runs-page")
{
    protected override (string, object?) Source => ("agents.list", null);

    protected override FrameworkElement Build(JsonElement data)
    {
        var rows = (data.ValueKind == JsonValueKind.Array ? data.List() : data.List("agents")).Select(Row).ToList();
        return Paged("Agents and runs", Section("Live and recent", rows, "No agent is running."));
    }

    private UIElement Row(JsonElement run)
    {
        var name = run.First("name", "session_name", "kind") ?? "agent";
        var work = run.Field("work");
        var facts = Ui.Row(12, Ui.Caption(run.Str("exec_state")?.Words() ?? ""), Ui.Caption(run.Str("model") ?? ""),
            Ui.Caption(Ui.Ago(run.Str("last_seen_at"))));
        var column = Ui.Column(4, Ui.Columns("*, auto", Ui.BodyStrong(name), facts));
        if (work is { } item) column.Children.Add(Ui.Caption($"{item.Str("title")} · {item.Str("id")}"));
        if (run.Field("last") is { } last) column.Children.Add(Ui.Caption(last.First("kind", "type") ?? "", Ui.TextTertiary));
        if (run.Field("stop") is { } stop) column.Children.Add(Ui.Prose($"Stopped: {stop.Str("why")?.Words()} {stop.Str("message")}", Ui.Caution));
        if (run.Str("summary") is { } summary) column.Children.Add(Ui.Prose(summary, Ui.TextSecondary));
        if (run.Str("session_id") is { } session && run.Str("ended_at") is null)
        {
            column.Children.Add(Ui.Button("Message this session", () => _ = Message(session, name)).Id($"message-{session}"));
        }
        return Ui.Card(column).Id($"run-{run.Str("id")}");
    }

    private async Task Message(string session, string name)
    {
        if (Shell.Content.XamlRoot is null) return;
        var text = new TextBox { Header = $"To {name}", AcceptsReturn = true, MinHeight = 80, TextWrapping = TextWrapping.Wrap };
        var dialog = new ContentDialog
        {
            XamlRoot = Shell.Content.XamlRoot,
            Title = "Message a session",
            Content = text,
            PrimaryButtonText = "Send",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
        };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary || text.Text.Trim().Length == 0) return;
        try
        {
            await Model.CallAsync("session.message", new { id = session, text = text.Text.Trim() });
        }
        catch (LoomException error)
        {
            Shell.ShowError(error.Message);
        }
    }
}

/// <summary>Epic rows the overview and roadmap share: title, stage, progress.</summary>
internal static class Epics
{
    public static UIElement Row(JsonElement epic)
    {
        var card = epic.Field("card") ?? epic;
        var progress = epic.Field("progress");
        var done = progress?.Num("done") ?? 0;
        var total = progress?.Num("total") ?? 0;
        var bar = new ProgressBar { Maximum = Math.Max(1, total), Value = done, Width = 120 };
        return Ui.Columns("*, auto, auto", Ui.Text(card.Str("title") ?? ""), Ui.Caption($"{card.Str("stage")?.Words()} · {done}/{total}"), bar)
            .Margin(8, 4, 8, 4).Id($"epic-{card.Str("id")}");
    }
}

public sealed class RoadmapPage(MainWindow shell) : RemotePage(shell, "roadmap-page")
{
    protected override (string, object?) Source => ("roadmap.get", new { });

    protected override FrameworkElement Build(JsonElement data)
    {
        var groups = data.List("epics").GroupBy(e => (e.Field("card") ?? e).Str("horizon") ?? "now");
        var parts = new List<UIElement>();
        foreach (var horizon in new[] { "now", "next", "later" })
        {
            var rows = groups.FirstOrDefault(g => g.Key == horizon)?.Select(epic => Row(epic, horizon)).ToList() ?? [];
            parts.Add(Section(horizon.Capitalized(), rows));
        }
        var changes = data.List("changes").Take(20).Select(e => (UIElement)Line(e.First("kind", "type") ?? "", e.Str("work_id"), Ui.Ago(e.Str("ts")))).ToList();
        if (changes.Count > 0 && data.Num("seq") is { } seq)
        {
            parts.Add(Section("Plan changes since you last looked", changes));
            parts.Add(Ui.Button("Mark as seen", () => _ = Seen(seq)).Id("roadmap-seen"));
        }
        return Paged("Roadmap", parts.ToArray());
    }

    private UIElement Row(JsonElement epic, string horizon)
    {
        var id = (epic.Field("card") ?? epic).Str("id") ?? "";
        var row = Epics.Row(epic);
        if (horizon == "now") return row;
        return Ui.Columns("*, auto", row, Ui.Button("Promote to now", () => _ = Promote(id)).Id($"promote-{id}"));
    }

    private async Task Promote(string id)
    {
        try { await Model.CallAsync("roadmap.promote", new { id }); }
        catch (LoomException error) { Shell.ShowError(error.Message); }
        Reload();
    }

    private async Task Seen(long seq)
    {
        try { await Model.CallAsync("roadmap.seen", new { seq }); }
        catch (LoomException error) { Shell.ShowError(error.Message); }
        Reload();
    }
}

public sealed class InsightsPage : RemotePage
{
    private readonly Segmented scope = new("insights", ["This laptop", "Team"]);

    public InsightsPage(MainWindow shell) : base(shell, "insights-page") => scope.Changed += Reload;

    protected override (string, object?) Source => scope.Value == "Team" ? ("insights.team", new { }) : ("insights.get", new { });

    protected override FrameworkElement Build(JsonElement data)
    {
        if (scope.Value == "Team") return Paged("Insights", scope.Element, JsonView.Build(data));
        var weeks = data.List("weeks").Select(w => (UIElement)Line(w.Str("start") ?? "",
            $"{w.Num("done")} done", $"{w.Num("released")} released", $"{w.Num("merged_prs")} PRs merged",
            $"{w.Num("runs")} runs", $"{Tokens(w)} tokens")).ToList();
        var lead = new List<UIElement>();
        if (data.Field("lead") is { ValueKind: JsonValueKind.Object } leads)
        {
            foreach (var stat in leads.EnumerateObject())
            {
                lead.Add(Line(stat.Name.Words().Capitalized(), $"median {Hours(stat.Value.Real("median_s"))}",
                    $"p90 {Hours(stat.Value.Real("p90_s"))}", $"{stat.Value.Num("n")} items"));
            }
        }
        var models = data.List("models").Select(m => (UIElement)Line(m.Str("model") ?? "", $"{m.Num("runs")} runs", $"{Tokens(m)} tokens")).ToList();
        var items = data.List("items").Take(15).Select(i => (UIElement)Line(i.Str("title") ?? "", i.Str("work_id"), $"{i.Num("runs")} runs", $"{Tokens(i)} tokens")).ToList();
        return Paged("Insights", scope.Element, Section("Weeks", weeks), Section("Lead times", lead), Section("Models", models), Section("Most costly items", items));
    }

    private static string Tokens(JsonElement row) =>
        ((row.Num("tokens_in") ?? 0) + (row.Num("tokens_out") ?? 0)).ToString("N0", CultureInfo.CurrentCulture);

    private static string Hours(double? seconds) => seconds is { } s ? (s >= 172800 ? $"{s / 86400:0}d" : $"{s / 3600:0.#}h") : "—";
}

public sealed class ReleasesPage(MainWindow shell) : RemotePage(shell, "releases-page")
{
    protected override (string, object?) Source => ("releases.get", null);

    protected override FrameworkElement Build(JsonElement data)
    {
        var services = data.List("services").Select(s =>
        {
            var merged = s.Field("merged_since") is { ValueKind: JsonValueKind.Object } since
                ? since.EnumerateObject().Sum(p => p.Value.GetArrayLength())
                : 0;
            return (UIElement)Line(s.Str("key") ?? "", s.Str("tag") ?? "never released", $"{merged} PRs since", Ui.Ago(s.Str("recorded_at")));
        }).ToList();
        var releases = data.List("releases").Take(30).Select(r =>
        {
            var tags = r.Field("tags") is { } t ? Json.Text(t) : "";
            var check = r.Bool("checked") ? "checked" : r.Bool("checks_missing") ? "checks missing" : "not checked yet";
            return (UIElement)Line(tags, $"{r.List("work").Count} items", check, Ui.Ago(r.Str("recorded_at")));
        }).ToList();
        return Paged("Releases", Section("Services", services), Section("Releases", releases));
    }
}

public sealed class ReviewsPage(MainWindow shell) : RemotePage(shell, "reviews-page")
{
    protected override (string, object?) Source => ("review.list", null);

    protected override FrameworkElement Build(JsonElement data)
    {
        var profiles = (data.ValueKind == JsonValueKind.Array ? data.List() : data.List("profiles")).Select(Profile).ToList();
        return Paged("Reviews", Ui.Caption("What reviewers hold each repository's changes to."), Section("Review profiles", profiles));
    }

    private UIElement Profile(JsonElement profile)
    {
        var repo = profile.Str("repo") ?? "";
        var column = Ui.Column(6, Ui.Columns("*, auto", Ui.BodyStrong(profile.First("name", "repo") ?? ""),
            profile.Bool("editable") ? Ui.Button("Edit", () => _ = Edit(repo)).Id($"review-edit-{repo}") : null));
        foreach (var section in profile.List("sections"))
        {
            column.Children.Add(Ui.Text(section.Str("heading") ?? "", 13, FontWeights.SemiBold));
            foreach (var line in section.List("lines")) column.Children.Add(Ui.Prose($"• {line.Str("text")}", Ui.TextSecondary, 13));
        }
        return Ui.Card(column).Id($"review-{repo}");
    }

    private async Task Edit(string repo)
    {
        if (Shell.Content.XamlRoot is null) return;
        var body = new TextBox { Header = "Extra review lines (Markdown)", AcceptsReturn = true, MinHeight = 160, TextWrapping = TextWrapping.Wrap };
        var why = new TextBox { Header = "Why" };
        var dialog = new ContentDialog
        {
            XamlRoot = Shell.Content.XamlRoot,
            Title = $"Review profile for {repo}",
            Content = Ui.Column(10, body, why).Width(460),
            PrimaryButtonText = "Save",
            CloseButtonText = "Cancel",
        };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary) return;
        try
        {
            await Model.CallAsync("review.set", new { repo, body_md = body.Text, why = why.Text.Trim().Length > 0 ? why.Text.Trim() : null });
        }
        catch (LoomException error)
        {
            Shell.ShowError(error.Message);
        }
        Reload();
    }
}

public sealed class LearningPage : RemotePage
{
    private readonly Segmented tab = new("learning", ["Rules", "Mistakes", "Learning"]);

    public LearningPage(MainWindow shell) : base(shell, "learning-page") => tab.Changed += Reload;

    protected override (string, object?) Source => tab.Value switch
    {
        "Rules" => ("rules.list", null),
        "Mistakes" => ("mistakes.list", new { limit = 100 }),
        _ => ("learning.get", null),
    };

    protected override FrameworkElement Build(JsonElement data) => tab.Value switch
    {
        "Rules" => Paged("Rules and learning", tab.Element, Rules(data)),
        "Mistakes" => Paged("Rules and learning", tab.Element, Mistakes(data)),
        _ => Paged("Rules and learning", tab.Element, Learned(data)),
    };

    private FrameworkElement Rules(JsonElement data)
    {
        var rules = (data.ValueKind == JsonValueKind.Array ? data.List() : data.List("rules")).Select(rule =>
        {
            var id = rule.Str("id") ?? "";
            var status = rule.Str("status") ?? "";
            var column = Ui.Column(4, Ui.Row(8, Ui.Mono(id), Ui.Chip(status), Ui.Caption(rule.Str("scope") ?? "")), Ui.Prose(rule.Str("text") ?? ""));
            var actions = Ui.Row(8);
            if (status == "proposed") actions.Children.Add(Ui.Button("Accept", () => _ = Act("rule.confirm", new { id }), accent: true).Id($"rule-confirm-{id}"));
            if (status != "retired") actions.Children.Add(Ui.Button("Retire", () => _ = Retire(id)).Id($"rule-retire-{id}"));
            if (actions.Children.Count > 0) column.Children.Add(actions);
            return (UIElement)Ui.Card(column).Id($"rule-{id}");
        }).ToList();
        return Section("Rules", rules);
    }

    private static FrameworkElement Mistakes(JsonElement data)
    {
        var rows = data.List("mistakes").Select(m => (UIElement)Ui.Column(2,
            Ui.Columns("*, auto", Ui.Text(m.First("signal", "error_text", "kind") ?? "", 14, null, null), Ui.Caption(Ui.Ago(m.Str("at")))),
            Ui.Caption($"{m.Str("kind")?.Words()} · {m.Str("repo")} · {m.Str("work_id")} · {m.Str("outcome")?.Words()}")).Margin(8, 4, 8, 4)).ToList();
        return Ui.Column(18, JsonView.Build(data.Field("stats") ?? default), Section("Recent mistakes", rows));
    }

    private static FrameworkElement Learned(JsonElement data)
    {
        var classes = data.List("classes").Select(c => (UIElement)Line(c.First("title", "key", "id") ?? "", $"{c.Num("count") ?? c.Num("n")} times", c.Str("lever"))).ToList();
        var guards = data.List("guards").Select(g => (UIElement)Line(g.Str("signal") ?? "", $"{g.Num("hits")} hits",
            g.Bool("missing_lever") ? "no supported path yet" : g.Str("lever"))).ToList();
        var weeks = data.List("weeks").Select(w => (UIElement)Line(w.Str("start") ?? "", $"{w.Num("caught")} caught", $"{w.Num("escaped")} escaped")).ToList();
        return Ui.Column(18, Section("Mistake classes", classes), Section("Guards", guards), Section("Caught and escaped by week", weeks));
    }

    private async Task Retire(string id)
    {
        if (Shell.Content.XamlRoot is null) return;
        var why = new TextBox { Header = "Why retire it" };
        var dialog = new ContentDialog
        {
            XamlRoot = Shell.Content.XamlRoot,
            Title = $"Retire {id}",
            Content = why,
            PrimaryButtonText = "Retire",
            CloseButtonText = "Cancel",
        };
        if (await dialog.ShowAsync() == ContentDialogResult.Primary) await Act("rule.retire", new { id, why = why.Text.Trim() });
    }

    private async Task Act(string operation, object args)
    {
        try { await Model.CallAsync(operation, args); }
        catch (LoomException error) { Shell.ShowError(error.Message); }
        Reload();
    }
}

public sealed class DocsPage : RemotePage
{
    private string? path;
    private JsonElement? view;
    private string? viewError;

    public DocsPage(MainWindow shell) : base(shell, "docs-page") { }

    protected override (string, object?) Source => ("docs.recent", null);

    protected override FrameworkElement Build(JsonElement data)
    {
        var docs = data.List("docs").Select(doc =>
        {
            var file = doc.First("path", "target") ?? "";
            var row = Ui.Subtle(Ui.Columns("*, auto", Ui.Text(doc.First("name", "title") ?? Path.GetFileName(file)), Ui.Caption(Ui.Ago(doc.First("at", "opened_at")))),
                () => _ = Open(file), file == path);
            return (UIElement)row.Id($"doc-{Path.GetFileName(file)}");
        }).ToList();
        var list = Ui.Scroll(Ui.Column(2, Ui.Heading("Recent documents", docs.Count)).Also(c =>
        {
            foreach (var doc in docs) c.Children.Add(doc);
            c.Padding = new Thickness(16);
        }));
        FrameworkElement reader;
        if (viewError is { } error) reader = Ui.Unavailable(Ui.GlyphWarning, "Loom could not open this document", error);
        else if (view is { } doc) reader = Reader(doc);
        else reader = Ui.Unavailable(Ui.GlyphDocs, "Pick a document", "Documents agents opened for you are listed here.");
        var grid = Ui.Columns("280, *", list, reader);
        return grid;
    }

    private static FrameworkElement Reader(JsonElement doc)
    {
        var column = Ui.Column(10, Ui.Subtitle(doc.Str("name") ?? ""), Ui.Caption(doc.Str("path") ?? ""));
        if (doc.List("rows") is { Count: > 0 } rows)
        {
            foreach (var row in rows.Take(500)) column.Children.Add(Ui.Mono(string.Join("  |  ", row.List().Select(Json.Text)), Ui.TextPrimary));
        }
        else
        {
            var text = Ui.Prose(doc.First("text", "raw") ?? "");
            if (doc.Str("kind") is "code" or "text") text.FontFamily = Ui.MonoFont;
            column.Children.Add(text);
        }
        if (doc.Bool("truncated")) column.Children.Add(Ui.Caption("Shown in part: the document is long."));
        column.Padding = new Thickness(20);
        return Ui.Scroll(column).Id("doc-reader");
    }

    public async Task Open(string file)
    {
        path = file;
        try
        {
            view = await Model.CallAsync("doc.view", new { path = file });
            viewError = null;
        }
        catch (LoomException error)
        {
            view = null;
            viewError = error.Message;
        }
        Draw();
    }
}

public sealed class SearchPage : Page
{
    private readonly Grid root = new();
    private readonly TextBox query = new() { PlaceholderText = "Search items, decisions, the room, docs and sessions" };
    private readonly ContentControl results = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };

    public SearchPage(MainWindow shell) : base(shell)
    {
        query.Id("search-page-field");
        query.KeyDown += (_, e) =>
        {
            if (e.Key == Windows.System.VirtualKey.Enter) { e.Handled = true; Run(query.Text); }
        };
        root.Children.Add(Ui.Rows("auto, auto, *", Ui.Title("Search").Margin(24, 20, 24, 8), query.Margin(24, 0, 24, 8), Ui.Scroll(results)));
        root.Id("search-page");
    }

    public override FrameworkElement Element => root;

    public override void Render() { }

    public void Run(string text)
    {
        query.Text = text;
        _ = RunAsync(text.Trim());
    }

    private async Task RunAsync(string text)
    {
        if (text.Length == 0) return;
        try
        {
            var found = await Model.CallAsync("search.query", new { q = text, limit = 40 });
            var column = Ui.Column(4, Ui.Caption($"{found.Num("total") ?? found.List("results").Count} results"));
            if (found.Str("suggestion") is { } suggestion) column.Children.Add(Ui.Caption($"Did you mean “{suggestion}”?"));
            foreach (var row in found.List("results")) column.Children.Add(Row(row));
            column.Padding = new Thickness(24, 0, 24, 24);
            results.Content = column.Id("search-results-page");
        }
        catch (LoomException error)
        {
            results.Content = Ui.Prose(error.Message, Ui.Critical).Margin(24);
        }
    }

    private UIElement Row(JsonElement row)
    {
        var work = row.Str("work_id");
        var content = Ui.Column(2, Ui.Columns("*, auto", Ui.Text(row.Str("title") ?? ""), Ui.Caption($"{row.Str("kind")?.Words()} · {Ui.Ago(row.Str("at"))}")),
            Ui.Prose(row.Str("snippet") ?? "", Ui.TextSecondary, 13));
        return Ui.Subtle(content, () =>
        {
            if (work is not null) Shell.Open(new AppModel.Selection.Agent(work));
            else if (row.Str("kind") == "doc" && row.Str("target") is { } target)
            {
                Shell.Navigate(Destination.Docs);
                _ = Shell.PageOf<DocsPage>(Destination.Docs).Open(target);
            }
        }).Id($"result-{row.Str("id")}");
    }
}

/// <summary>Any JSON as nested, readable sections: for answers whose shape the hub sets (team insights).</summary>
public static class JsonView
{
    public static FrameworkElement Build(JsonElement value, int depth = 0)
    {
        switch (value.ValueKind)
        {
            case JsonValueKind.Object:
                var column = Ui.Column(6);
                foreach (var property in value.EnumerateObject())
                {
                    if (property.Value.ValueKind is JsonValueKind.Object or JsonValueKind.Array && depth < 3)
                    {
                        column.Children.Add(Ui.Column(4, Ui.Text(property.Name.Words().Capitalized(), 14, FontWeights.SemiBold),
                            Build(property.Value, depth + 1).Margin(12, 0, 0, 0)));
                    }
                    else
                    {
                        column.Children.Add(Ui.Columns("200, *", Ui.Caption(property.Name.Words()), Ui.Prose(Json.Text(property.Value))));
                    }
                }
                return column;
            case JsonValueKind.Array:
                var list = Ui.Column(6);
                foreach (var item in value.EnumerateArray().Take(50)) list.Children.Add(Ui.Card(Build(item, depth + 1), 8));
                if (value.GetArrayLength() == 0) list.Children.Add(Ui.Caption("None"));
                return list;
            case JsonValueKind.Undefined:
                return Ui.Caption("");
            default:
                return Ui.Prose(Json.Text(value));
        }
    }
}
