using System.Text.Json;
using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>Today, as the Mac app's TodayView: what needs the owner first, complete and answerable; then what moved
/// and what is in flight.</summary>
public sealed class TodayPage(MainWindow shell) : Page(shell)
{
    private readonly ContentControl host = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly ScrollViewer scroll = Ui.Scroll(new Grid());

    public override FrameworkElement Element => host;

    public override void Render()
    {
        if (Model.Today is not { } board)
        {
            host.Content = Model.Error is { } error
                ? Ui.Unavailable(Ui.GlyphWarning, "Can’t open Loom", error).Id("today-failed")
                : new ProgressRing { IsActive = true, Width = 32, Height = 32 }.Center();
            return;
        }
        var page = Ui.Column(4, Ui.Title(Title(board)).Id("today-title"), Ui.Prose(Summary(board), Ui.TextSecondary));
        var columns = new Grid { ColumnSpacing = 28, Margin = new Thickness(0, 20, 0, 0) };
        columns.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star), MinWidth = 420 });
        columns.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(400) });
        var left = NeedsYou(board);
        var right = Side(board);
        Grid.SetColumn(right, 1);
        columns.Children.Add(left);
        columns.Children.Add(right);
        page.Children.Add(columns);
        page.Padding = new Thickness(32, 22, 32, 32);
        page.MaxWidth = 1240;
        page.HorizontalAlignment = HorizontalAlignment.Left;
        page.Id("today-page");
        var offset = scroll.VerticalOffset;
        scroll.Content = page;
        host.Content = scroll;
        scroll.ChangeView(null, offset, null, disableAnimation: true);
    }

    private static string Title(TodaySnapshot board) => !board.Owner ? "Today" : board.NeedsYouCount switch
    {
        0 => "Nothing needs you",
        1 => "1 thing needs you",
        var n => $"{n} things need you",
    };

    private static string Summary(TodaySnapshot board)
    {
        var parts = new List<string>();
        if (board.Owner)
        {
            var asks = board.Cards.Count + board.Asks.Count;
            if (asks > 0) parts.Add($"{Plural(asks, "ask")} from your sessions");
            if (board.Reviews.Count > 0) parts.Add(Plural(board.Reviews.Count, "review"));
        }
        var line = parts.Count == 0 ? "" : string.Join(" and ", parts) + ". ";
        line += board.MovedToday.Count == 0 ? "Nothing moved yet today" : $"{Plural(board.MovedToday.Count, "item")} moved today";
        line += $", and {board.InFlight.Count} {(board.InFlight.Count == 1 ? "is" : "are")} in flight";
        if (board.Flight.Warnings.Any(w => w.Kind == "over_limit")) line += $", over your limit of {board.Flight.Limit} building and in review";
        return line + ".";
    }

    internal static string Plural(int count, string noun) => $"{count} {noun}{(count == 1 ? "" : "s")}";

    /// <summary>Gates first, then the oldest asks, each in full with its answer; then questions, reviews, blocked.</summary>
    private FrameworkElement NeedsYou(TodaySnapshot board)
    {
        var column = Ui.Column(12, Ui.Heading("Needs you", board.Owner ? board.NeedsYouCount : 0)).Id("needs-you");
        if (board.Owner)
        {
            if (board.NeedsYouCount == 0 && board.Blocked.Count == 0)
            {
                column.Children.Add(Ui.Prose("Nothing waits on you. New asks from your sessions show here first.", Ui.TextSecondary).Id("nothing-needs-you"));
            }
            var cards = board.Cards.Where(c => c.Str("gate_for") is not null).Concat(board.Cards.Where(c => c.Str("gate_for") is null));
            foreach (var card in cards) column.Children.Add(AskCard.Build(Shell, card));
            foreach (var ask in board.Asks) column.Children.Add(QuestionCard.Build(Shell, ask));
            if (board.Reviews.Count > 0) column.Children.Add(Reviews(board.Reviews));
            foreach (var answer in board.NotPickedUp)
            {
                column.Children.Add(Ui.Caption($"{answer.Str("id")} {answer.Str("what")}: {answer.Str("answered_words")}"));
            }
        }
        else if (board.Hidden is { } hidden)
        {
            column.Children.Add(HiddenCard.Build(hidden));
        }
        if (board.Blocked.Count > 0)
        {
            var group = Ui.Column(0, Ui.MiniHead("Blocked", board.Blocked.Count));
            foreach (var card in board.Blocked) group.Children.Add(Rows.Agent(card, Shell));
            column.Children.Add(Ui.Group(group));
        }
        return column;
    }

    private static FrameworkElement Reviews(IReadOnlyList<ReviewLink> reviews)
    {
        var group = Ui.Column(0, Ui.MiniHead("Reviews waiting on you", reviews.Count));
        foreach (var review in reviews)
        {
            var facts = Ui.Row(8);
            if (review.Ci is { } ci && ci != "none")
            {
                facts.Children.Add(Ui.ToneChip(ci switch { "success" => "CI passed", "failure" => "CI failed", _ => $"CI {ci}" },
                    ci switch { "success" => Ui.Tone.Ok, "failure" => Ui.Tone.Bad, _ => Ui.Tone.Neutral }));
            }
            facts.Children.Add(Ui.Caption(Ui.Ago(review.OpenedAt), Ui.TextTertiary));
            var title = Ui.Row(10, review.Number is { } n ? Ui.Mono($"#{n}", Ui.TextTertiary) : null, Ui.Text(review.Title ?? review.Url));
            group.Children.Add(Ui.Subtle(Ui.Columns("*, auto", title, facts), () => Ui.Open(review.Url)).Tip(review.Url));
        }
        return Ui.Group(group);
    }

    /// <summary>The right column: the day's moves, then in-flight work grouped by what it waits on, the limit on top.</summary>
    private FrameworkElement Side(TodaySnapshot board)
    {
        var column = Ui.Column(24, Moved(board.MovedToday), InFlight(board));
        if (board.Today.Count > 0) column.Children.Add(Rows.Section("Planned today", board.Today, Shell, "planned-today"));
        return column;
    }

    private FrameworkElement Moved(IReadOnlyList<Moved> moves)
    {
        var column = Ui.Column(8, Ui.Heading("Moved today", moves.Count)).Id("moved-today");
        if (moves.Count == 0)
        {
            column.Children.Add(Ui.Prose("Nothing moved yet. Merges, QA deploys, releases and failed CI show here as they happen.", Ui.TextTertiary, 12));
        }
        foreach (var move in moves)
        {
            var time = DateTimeOffset.TryParse(move.At, out var at) ? at.ToLocalTime().ToString("HH:mm") : "";
            var detail = move.Detail is null ? move.What : $"{move.What} · {move.Detail}";
            var line = Ui.Columns("44, 18, *",
                Ui.Caption(time, Ui.TextTertiary),
                Mark(move.Tone),
                Ui.Column(1, Ui.Text(move.Title), Ui.Caption(detail, Ui.TextTertiary)));
            var work = move.Work;
            column.Children.Add(Ui.Subtle(line, () => Shell.Open(new AppModel.Selection.Agent(work))).Tip($"{move.Work} · {move.Title}"));
        }
        return column;
    }

    /// <summary>A timeline's mark: its icon and colour say what kind of fact it was.</summary>
    internal static FrameworkElement Mark(string tone)
    {
        var (glyph, fg, bg) = tone switch
        {
            "ok" => ("\uE73E", Ui.Success, Ui.SuccessSoft),
            "bad" => ("\uE711", Ui.Critical, Ui.CriticalSoft),
            "merged" => ("\uE8AB", Ui.Merged, Ui.MergedSoft),
            "ask" => ("\uE783", Ui.Caution, Ui.CautionSoft),
            "stage" => ("\uE72A", Ui.Accent, Ui.AccentSoft),
            _ => ("\uE915", Ui.TextSecondary, Ui.Fill),
        };
        return new Border { Width = 18, Height = 18, CornerRadius = new CornerRadius(9), Background = bg, Child = Ui.Icon(glyph, 9, fg).Center(), VerticalAlignment = VerticalAlignment.Top };
    }

    private FrameworkElement InFlight(TodaySnapshot board)
    {
        var flight = board.InFlight;
        var column = Ui.Column(10, Ui.Heading("In flight", flight.Count)).Id("in-flight");
        foreach (var warning in board.Flight.Warnings)
        {
            var open = warning.Kind == "over_limit" ? AskCard.Plain("Open Agents", () => Shell.Navigate(Destination.Agent)) : null;
            column.Children.Add(open is null ? Ui.Banner(warning.Title, warning.Detail) : Ui.Banner(warning.Title, warning.Detail, open));
        }
        foreach (var warning in board.Warnings) column.Children.Add(Ui.Caption(warning));
        if (flight.Count == 0)
        {
            column.Children.Add(Ui.Prose("Nothing is building or in review.", Ui.TextTertiary, 12));
            return column;
        }
        const int shown = 8;
        var group = Ui.Column(0);
        var building = flight.Building.Take(shown).ToList();
        var review = flight.InReview.Take(Math.Max(0, shown - building.Count)).ToList();
        if (flight.Building.Count > 0)
        {
            group.Children.Add(Ui.MiniHead("Building", flight.Building.Count));
            foreach (var card in building) group.Children.Add(Rows.Agent(card, Shell));
        }
        if (flight.InReview.Count > 0)
        {
            group.Children.Add(Ui.MiniHead("In review", flight.InReview.Count));
            foreach (var card in review) group.Children.Add(Rows.Agent(card, Shell));
        }
        var hidden = flight.Building.Count - building.Count + flight.InReview.Count - review.Count;
        if (hidden > 0) group.Children.Add(Ui.Subtle(Ui.Caption($"{hidden} more building or in review"), () => Shell.Navigate(Destination.Agent)));
        if (flight.Merged.Count > 0)
        {
            group.Children.Add(Ui.MiniHead("Merged, waiting to ship", flight.Merged.Count));
            var names = flight.Merged.Take(2).Select(c => c.Title).ToList();
            var rest = flight.Merged.Count - names.Count;
            var rows = Ui.Column(0);
            foreach (var card in flight.Merged.Take(12)) rows.Children.Add(Rows.Agent(card, Shell));
            group.Children.Add(new Expander
            {
                Header = Ui.Caption(rest > 0 ? $"{string.Join(", ", names)} and {rest} more" : string.Join(" and ", names)),
                Content = rows,
                HorizontalAlignment = HorizontalAlignment.Stretch,
                HorizontalContentAlignment = HorizontalAlignment.Stretch,
            }.Id("merged-waiting"));
        }
        column.Children.Add(Ui.Group(group));
        return column;
    }
}

/// <summary>Why this window shows no decisions, in the Needs-you slot: the session that opened it and why the rule
/// exists, or the config that hides them.</summary>
public static class HiddenCard
{
    public const string Command = "loom config set self.id <your id>";

    public static FrameworkElement Build(HiddenReason hidden)
    {
        if (hidden.Reason == "agent_session")
        {
            var session = hidden.Session ?? "An agent session";
            var quit = Ui.Button("Quit this window", () => Application.Current.Exit()).Id("hidden-quit");
            var why = AskCard.Plain("Why this rule", () => { }).Id("hidden-why");
            why.Flyout = new Flyout
            {
                Content = Ui.Prose("An agent that could see your decisions could also answer them, and approve its own merge. Loom tells the windows apart by who started them: a window an agent session started reads the board, the room and insights, but never your asks.").Width(300),
            };
            var lockMark = new Border
            {
                Width = 36,
                Height = 36,
                CornerRadius = new CornerRadius(18),
                Background = Ui.CautionSoft,
                Child = Ui.Icon(Ui.GlyphLock, 15, Ui.Caution).Center(),
                HorizontalAlignment = HorizontalAlignment.Left,
            };
            return Ui.Card(Ui.Column(12,
                lockMark,
                Ui.Subtitle("Your decisions are hidden in this window"),
                Ui.Prose($"{session}, one of your agent sessions, opened this copy of Loom. Loom never shows or answers your decisions in a window an agent opened, so no agent can approve its own work.", Ui.TextSecondary),
                Ui.Prose("To see them, close this window and open Loom from Start."),
                Ui.Row(8, quit, why),
                new Border { Height = 1, Background = Ui.Divider },
                Ui.Caption("Boards, the room and insights work here as usual.", Ui.TextTertiary)), 20, 12).Id("hidden-card");
        }
        var text = hidden.Reason == "not_owner"
            ? $"Loom here belongs to {hidden.Me}. Open Loom as {hidden.Me} to answer their decisions."
            : $"Loom on this PC has no owner set, so it can’t tell your decisions apart. In a terminal, run {Command}, then reopen Loom.";
        var copy = hidden.Reason == "not_owner" ? null : Ui.IconButton("\uE8C8", "Copy the command", () => BoardPage.Copy(Command), 12);
        return Ui.Card(Ui.Columns("auto, *, auto",
            Ui.Icon(Ui.GlyphPerson, 15, Ui.Caution),
            Ui.Column(4, Ui.BodyStrong("Decisions show only to this PC’s owner"), Ui.Prose(text, Ui.TextSecondary, 12)),
            copy), 16, 12).Id("hidden-config");
    }
}

/// <summary>The one ask card, as the Mac app's AskCard: kind, item, who asked and when, the full ask, why it matters,
/// the facts, the options with what each does, and the answer. Where loom's card says an act needs the owner's proof
/// (`needs_proof`), Windows Hello shows loom's own words before loom records it.</summary>
public static class AskCard
{
    /// <summary>Dropping a gate lets what it holds through unapproved, so its menu item says that, never "drop".</summary>
    private static string DropTitle(string? gate, string id, bool needsProof)
    {
        var title = gate switch
        {
            null => $"Drop this ask (loom decide drop {id})",
            "merge" => "Let the merge through without approval",
            "release" => "Let the release through without approval",
            "prod" => "Let the prod deploy through without approval",
            _ => "Let it through without approval",
        };
        return needsProof ? $"{title} (asks for Windows Hello)" : title;
    }

    public static FrameworkElement Build(MainWindow shell, JsonElement card)
    {
        var model = shell.Model;
        var id = card.Str("id") ?? "";
        var gate = card.Str("gate_for");
        var headline = card.Str("headline") ?? card.Str("what") ?? "";
        var ask = card.Str("ask_plain") ?? card.Str("ask") ?? "";
        var options = card.List("options").Select(o => o.GetString() ?? "").Where(o => o.Length > 0).ToList();
        var descriptions = card.List("descriptions").Select(o => o.GetString() ?? "").ToList();
        var asker = card.Str("session_name") ?? card.Str("asker");
        var proof = card.Field("needs_proof");
        var approveNeedsProof = proof?.Bool("approve") ?? false;
        var dropNeedsProof = proof?.Bool("drop") ?? false;

        var kind = gate is not null ? $"{gate.Capitalized()} gate" : card.Str("kind") switch
        {
            "approval" => "Approval",
            "review" => "Review",
            "command" => "Command to run",
            _ => "Decision",
        };
        var header = Ui.Columns("auto, auto, *, auto",
            Ui.Text(kind, 12, FontWeights.SemiBold, Ui.Caution),
            card.Field("work")?.Str("id") is { } work ? Ui.Mono(work, Ui.TextTertiary) : null,
            new Grid(),
            Ui.Caption($"{(asker is null ? "Asked" : $"{asker} asked")} {Ui.Ago(card.Str("opened_at"))}", Ui.TextTertiary));
        var column = Ui.Column(10, header, Ui.Text(headline, 18, FontWeights.SemiBold, wrap: true));
        if (card.Str("situation") is { Length: > 0 } situation) column.Children.Add(Ui.Prose(situation, Ui.TextSecondary));
        var plan = card.Field("plan") is { ValueKind: JsonValueKind.Object } found ? found : (JsonElement?)null;
        if (plan is { } proposed) column.Children.Add(Plan(proposed));
        else if (ask != headline) column.Children.Add(Ui.Prose(ask));
        if (plan is null && card.Bool("why_given") && card.Str("why") is { Length: > 0 } why) column.Children.Add(Ui.Prose($"Why it matters: {why}", Ui.TextSecondary, 12));
        if (Facts(card) is { } facts) column.Children.Add(facts);

        var picked = 0;
        var actions = Ui.Row(8);
        if (plan is { } create)
        {
            var parent = create.Str("parent") ?? "";
            var count = create.List("items").Count();
            var items = count == 1 ? "1 item" : $"{count} items";
            actions.Children.Add(Ui.Button($"Approve and create {items}",
                () => _ = model.ActAsync("plan.approve", new { id = parent, decision = id }, $"{items} created under {parent}"), accent: true)
                .Id($"approve-{id}").Tip(approveNeedsProof ? $"Asks for Windows Hello, then creates the items under {parent}" : $"Creates the items under {parent}"));
        }
        else if (gate is null && options.Count > 1)
        {
            var radios = new RadioButtons().Id($"options-{id}");
            for (var index = 0; index < options.Count; index++)
            {
                var label = Ui.Column(2, Ui.Row(6, Ui.Text(options[index], 14, FontWeights.SemiBold), index == 0 ? Ui.ToneChip("Recommended", Ui.Tone.Accent) : null));
                if (descriptions.Count > index && descriptions[index].Length > 0) label.Children.Add(Ui.Prose(descriptions[index], Ui.TextSecondary, 12));
                radios.Items.Add(label);
            }
            radios.SelectedIndex = 0;
            radios.SelectionChanged += (_, _) => picked = Math.Max(0, radios.SelectedIndex);
            column.Children.Add(radios);
            actions.Children.Add(Ui.Button("Answer", () => _ = model.AnswerAsync(id, options[picked]), accent: true)
                .Id($"answer-{id}").Tip($"Same as: loom decide answer {id} \"{options[0]}\""));
        }
        else
        {
            var approve = gate switch
            {
                "merge" => "Approve merge",
                "release" => "Approve release",
                "prod" => "Approve prod deploy",
                _ => options.FirstOrDefault() ?? "Approve",
            };
            var answer = gate is null ? approve : "Approve";
            actions.Children.Add(Ui.Button(approve, () => _ = model.AnswerAsync(id, answer), accent: true).Id($"approve-{id}")
                .Tip(approveNeedsProof ? $"Asks for Windows Hello. Same as: loom decide answer {id} {answer}" : $"Same as: loom decide answer {id} {answer}"));
            actions.Children.Add(Ui.Button("Reject…", () => _ = Reject(shell, id)).Id($"reject-{id}").Tip($"Same as: loom decide answer {id} Reject"));
        }
        foreach (var button in actions.Children.OfType<Button>()) button.IsEnabled = !model.IsActingOn(id);

        var quiet = Ui.Row(4);
        if (card.Field("explain_asked") is null or { ValueKind: JsonValueKind.Null })
        {
            quiet.Children.Add(Plain("Explain more", () => _ = model.ActAsync("decision.explain", new { id }, "Asked for a plainer explanation"))
                .Id($"explain-{id}").Tip("Ask the session to explain this in plainer words"));
        }
        quiet.Children.Add(plan is { } changing
            ? Plain("Ask for changes", () => _ = Change(shell, id, changing.Str("relayed_by") is not null)).Id($"reply-{id}")
                .Tip("Say what should change; nothing is created")
            : Plain("Reply", () => _ = Reply(shell, id)).Id($"reply-{id}").Tip("Answer in your own words"));
        if (card.Field("gate")?.Str("pr_url") is { } url) quiet.Children.Add(Plain("Open PR", () => Ui.Open(url)).Tip(url));
        var more = new DropDownButton { Content = Ui.Icon("", 14), Background = Ui.Transparent, BorderBrush = Ui.Transparent }
            .Id($"more-{id}", $"More actions for {id}");
        // A gate is answered or let through, never marked done: done would let it through without saying so.
        more.Flyout = Ui.Menu(
            gate is null ? Ui.Item($"Done, nothing to answer (loom decide done {id})", () => _ = model.ActAsync("decision.done", new { id }, $"{id} done"), null, $"done-{id}") : null,
            Ui.Item(DropTitle(gate, id, dropNeedsProof), () => _ = model.ActAsync("decision.drop", new { id }, gate is null ? $"{id} dropped" : $"{id} let through without approval"), null, $"drop-{id}"),
            Ui.Item("Copy ID", () => BoardPage.Copy(id), ""));
        quiet.Children.Add(more);
        column.Children.Add(Ui.Columns("auto, *, auto", actions, new Grid(), quiet));
        return Ui.Card(column, 16, 12).Id($"ask-{id}", $"{kind}: {headline}");
    }

    /// <summary>A proposed plan: each item with what it comes after, the forecast, and what to know before saying yes.</summary>
    private static FrameworkElement Plan(JsonElement plan)
    {
        var column = Ui.Column(10);
        if (plan.Str("relayed_by") is { } by)
        {
            column.Children.Add(Ui.Prose($"{by} told loom you said yes. The items are created once you approve here.", Ui.Caution));
        }
        var items = Ui.Column(10);
        foreach (var item in plan.List("items"))
        {
            var after = string.Join(", ", item.List("after").Select(a => a.GetString()));
            var facts = new[] { item.Str("type"), item.Str("repo"), item.Str("owner"), after.Length > 0 ? $"after {after}" : null };
            items.Children.Add(Ui.Columns("*, auto",
                Ui.Column(2, Ui.Prose(item.Str("title") ?? ""), Ui.Prose(string.Join(" · ", facts.Where(f => f is not null)), Ui.TextTertiary, 12)),
                Ui.Mono(item.Str("key") ?? "", Ui.TextTertiary)));
        }
        column.Children.Add(new Border { Child = items, Padding = new Thickness(12, 10, 12, 10), CornerRadius = new CornerRadius(8), Background = Ui.SubtleFill });
        column.Children.Add(Ui.Prose(plan.Str("forecast") ?? "", Ui.TextSecondary, 12));
        foreach (var note in plan.List("notes")) column.Children.Add(Ui.Prose(note.GetString() ?? "", Ui.TextSecondary, 12));
        return column;
    }

    /// <summary>The gate's CI, review and reason, the asker's fields with copy buttons, a before and after, the check.</summary>
    private static FrameworkElement? Facts(JsonElement card)
    {
        var lines = Ui.Column(6);
        if (card.Field("gate") is { ValueKind: JsonValueKind.Object } gate)
        {
            var ci = gate.Str("ci") ?? "unknown";
            var ok = ci is "green" or "success" or "passed";
            var bad = ci is "red" or "failure" or "failed";
            lines.Children.Add(Line(ok ? "" : bad ? "" : "", ok ? Ui.Success : bad ? Ui.Critical : Ui.TextTertiary,
                $"{(ok ? "CI passed" : bad ? "CI failed" : $"CI {ci}")} · {gate.Str("pr_label")} {gate.Str("pr_title")}"));
            lines.Children.Add(Line(gate.Bool("review_ok") ? "" : "", gate.Bool("review_ok") ? Ui.Success : Ui.TextTertiary,
                $"Review: {gate.Str("review")}"));
            if (gate.Str("reason") is { Length: > 0 } reason) lines.Children.Add(Line("", Ui.TextTertiary, reason));
            foreach (var summary in gate.List("summary")) lines.Children.Add(Line("", Ui.TextTertiary, summary.GetString() ?? ""));
        }
        foreach (var field in card.List("fields"))
        {
            var value = field.Str("value") ?? "";
            lines.Children.Add(Ui.Columns("120, *, auto", Ui.Caption(field.Str("name") ?? "", Ui.TextTertiary), Ui.Prose(value, null, 12),
                Ui.IconButton("", $"Copy {field.Str("name")}", () => BoardPage.Copy(value), 12)));
        }
        if (card.Field("diff") is { ValueKind: JsonValueKind.Object } diff)
        {
            lines.Children.Add(Line("", Ui.TextTertiary, $"Before: {diff.Str("before")}"));
            lines.Children.Add(Line("", Ui.TextTertiary, $"After: {diff.Str("after")}"));
        }
        if (card.Str("verify") is { } verify) lines.Children.Add(Line("", Ui.TextTertiary, $"Checked by: {verify}"));
        return lines.Children.Count == 0 ? null : new Border
        {
            Child = lines,
            Padding = new Thickness(12, 10, 12, 10),
            CornerRadius = new CornerRadius(8),
            Background = Ui.SubtleFill,
        };
    }

    private static FrameworkElement Line(string glyph, Microsoft.UI.Xaml.Media.Brush tone, string text) =>
        Ui.Row(8, Ui.Icon(glyph, 11, tone), Ui.Prose(text, Ui.TextSecondary, 12));

    /// <summary>A borderless accent-text button: Explain more, Reply, Open PR.</summary>
    internal static Button Plain(string text, Action click)
    {
        var button = Ui.Button(text, click);
        button.Background = Ui.Transparent;
        button.BorderBrush = Ui.Transparent;
        button.Foreground = Ui.Accent;
        return button;
    }

    private static async Task Reject(MainWindow shell, string id)
    {
        var reason = await Act.Ask(shell, $"Reject {id}", "Why (the session reads it)", multiline: true);
        if (reason is null) return;
        await shell.Model.AnswerAsync(id, string.IsNullOrWhiteSpace(reason) ? "Reject" : $"Reject: {reason.Trim()}");
    }

    /// <summary>Turns a plan down with what to change. One already answered for the owner gets that answer replaced.</summary>
    private static async Task Change(MainWindow shell, string id, bool answered)
    {
        var text = (await Act.Ask(shell, $"Ask for changes to {id}", "What should change", multiline: true))?.Trim();
        if (string.IsNullOrEmpty(text)) return;
        var answer = $"Change it: {text}";
        if (answered) await shell.Model.ActAsync("decision.supersede", new { id, answer, reason = text }, "Asked for changes");
        else await shell.Model.AnswerAsync(id, answer);
    }

    private static async Task Reply(MainWindow shell, string id)
    {
        var text = await Act.Ask(shell, $"Answer {id}", "Your answer, in your own words", multiline: true);
        if (!string.IsNullOrWhiteSpace(text)) await shell.Model.AnswerAsync(id, text.Trim());
    }
}

/// <summary>A question a session asked in the room, with a reply field right under it.</summary>
public static class QuestionCard
{
    public static FrameworkElement Build(MainWindow shell, RoomAsk message)
    {
        var header = Ui.Columns("auto, auto, *, auto",
            Ui.Text("Question", 12, FontWeights.SemiBold, Ui.Caution),
            message.Work is { } work ? Ui.Mono(work, Ui.TextTertiary) : null,
            new Grid(),
            Ui.Caption($"{message.FromName ?? "A session"} asked {Ui.Ago(message.At)}", Ui.TextTertiary));
        var reply = new TextBox { PlaceholderText = "Your answer", TextWrapping = TextWrapping.Wrap }
            .Id($"reply-{message.Id}", $"Reply to {message.FromName ?? "the session"}");
        async Task Send()
        {
            var text = reply.Text.Trim();
            if (text.Length == 0) return;
            if (await shell.Model.ActAsync("room.post", new { text, reply_to = message.Id }, "Reply sent")) reply.Text = "";
        }
        reply.KeyDown += (_, e) =>
        {
            if (e.Key != Windows.System.VirtualKey.Enter) return;
            e.Handled = true;
            _ = Send();
        };
        var send = Ui.IconButton(Ui.GlyphSend, $"Send reply to {message.FromName ?? "the session"} (Enter)", () => _ = Send()).Id($"send-{message.Id}");
        return Ui.Card(Ui.Column(10, header, Ui.Prose(message.Text), Ui.Columns("*, auto", reply, send)), 16, 12).Id($"question-{message.Id}");
    }
}

/// <summary>Rows the boards and Today share: health, title and one trailing fact.</summary>
public static class Rows
{
    public static FrameworkElement Section(string title, IReadOnlyCollection<AgentCard> cards, MainWindow shell, string id)
    {
        var column = Ui.Column(10, Ui.Heading(title, cards.Count)).Id(id);
        if (cards.Count == 0) return column;
        var group = Ui.Column(0);
        foreach (var card in cards.Take(8)) group.Children.Add(Agent(card, shell));
        column.Children.Add(Ui.Group(group));
        return column;
    }

    /// <summary>One item: its session's health, its title, and the one fact that matters most.</summary>
    public static FrameworkElement Agent(AgentCard card, MainWindow shell)
    {
        FrameworkElement trailing = card switch
        {
            { Ask: not null } => Ui.ToneChip("Waits on you", Ui.Tone.Ask),
            { Health: { } health } => Ui.Caption(health.Words, health.State == "working" ? Ui.TextTertiary : Ui.Caution),
            { Pr: { } pr } => Ui.Caption(PrWords(pr), Ui.TextTertiary),
            _ => Ui.Caption(Ui.StageName(card.Stage), Ui.TextTertiary),
        };
        var selected = shell.Model.Selected is AppModel.Selection.Agent agent && agent.Id == card.Id;
        return Ui.Subtle(Ui.Columns("auto, *, auto", Ui.Dot(card.Health?.State), Ui.Text(card.Title), trailing),
            () => shell.Open(new AppModel.Selection.Agent(card.Id)), selected).Id($"row-{card.Id}", card.Title).Tip($"{card.Id} · {card.Title}");
    }

    public static string PrWords(RowPr pr) => pr.State == "merged" ? $"#{pr.Number} merged" : pr.Ci switch
    {
        "success" => $"#{pr.Number} CI passed",
        "failure" => $"#{pr.Number} CI failed",
        "pending" => $"#{pr.Number} CI running",
        _ => $"#{pr.Number}",
    };
}
