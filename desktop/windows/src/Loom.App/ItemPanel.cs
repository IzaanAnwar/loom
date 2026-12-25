using System.Text.Json;
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>The selected item beside the page, as the Mac app's ItemPanel: copy, copy for an agent, open in its own
/// page and close; the title; the stage block (track, the fact that moved it, what it waits on); what people own;
/// and Overview, Activity and Thread.</summary>
public sealed class ItemPanel
{
    private readonly MainWindow shell;
    private readonly Grid root = new() { Padding = new Thickness(16, 8, 16, 16), RowSpacing = 12 };
    private readonly Segmented tab = new("panel-tab", ["Overview", "Activity", "Thread"]);
    private readonly StackPanel head = new() { Spacing = 12 };
    private readonly ContentControl body = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly TextBox reply = new() { PlaceholderText = "Write in this item's thread", AcceptsReturn = false };
    private readonly ScrollViewer threadMessages = Ui.Scroll(new Grid());
    private readonly Grid threadView;
    private string? threadFor;
    private JsonElement? thread;
    private string? threadError;

    public ItemPanel(MainWindow shell)
    {
        this.shell = shell;
        tab.Changed += Render;
        root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        root.Children.Add(head);
        root.Background = Ui.SubtleFill;
        Grid.SetRow(body, 1);
        root.Children.Add(body);
        root.BorderBrush = Ui.Divider;
        root.BorderThickness = new Thickness(1, 0, 0, 0);
        root.Id("item-panel");
        reply.Id("thread-reply");
        var send = Ui.Button("Send", () => _ = SendAsync(), accent: true, glyph: Ui.GlyphSend).Id("thread-send");
        threadView = Ui.Rows("*, auto", threadMessages, Ui.Columns("*, auto", reply, send).Margin(0, 8, 0, 0)).Id("panel-thread");
        reply.KeyDown += (_, e) =>
        {
            if (e.Key == Windows.System.VirtualKey.Enter) { e.Handled = true; _ = SendAsync(); }
        };
    }

    public FrameworkElement Element => root;

    private AppModel Model => shell.Model;

    public void Render()
    {
        if (Model.Selected is null)
        {
            body.Content = null;
            threadFor = null;
            return;
        }
        var id = Model.Selected switch
        {
            AppModel.Selection.Shared shared => shared.Id,
            AppModel.Selection.Agent agent => agent.Id,
            _ => "",
        };
        if (tab.Value == "Thread" && threadFor != id && Model.Selected is AppModel.Selection.Agent) _ = LoadThreadAsync(id);
        if (Model.Selected is AppModel.Selection.Shared) threadFor = id;
        var item = Model.Selected switch
        {
            AppModel.Selection.Shared => Model.SharedItems.FirstOrDefault(i => i.Id == id),
            _ => Model.AgentItems.FirstOrDefault(i => i.Id == id) ?? (Model.AgentDetail is { } d ? new BoardItem
            {
                Kind = BoardItem.Kinds.Agent, Id = d.Detail.Work.Id, Title = d.Detail.Work.Title, Stage = d.Detail.Work.Stage,
                Lane = d.Detail.Work.Horizon ?? "now", SharedId = d.SharedId,
            } : null),
        };
        Head(item);
        body.Content = Model.SelectedShared is { } card ? Shared(card)
            : Model.AgentDetail is { } detail ? Agent(detail)
            : new ProgressRing { IsActive = true, Width = 24, Height = 24 }.Center();
    }

    /// <summary>The header, title, stage block and properties above the tabs.</summary>
    private void Head(BoardItem? item)
    {
        head.Children.Clear();
        if (item is null) return;
        var close = Ui.IconButton(Ui.GlyphClose, "Close (Esc)", () => shell.Model.Select(null), 12).Id("panel-close");
        head.Children.Add(Ui.Columns("auto, auto, *, auto, auto, auto",
            Ui.Mono(item.ShortId, Ui.TextTertiary),
            Ui.IconButton("\uE8C8", "Copy ID", () => BoardPage.Copy(item.Id), 12).Id("panel-copy-id"),
            new Grid(),
            Ui.IconButton("\uF0E3", "Copy for an agent: ID, title, stage, next step and links as Markdown", () => BoardPage.Copy(item.AgentBrief()), 12).Id("panel-copy-brief"),
            Ui.IconButton("\uE8A7", "Open on its own page (Ctrl+O)", () => shell.OpenWindow(item), 12).Id("panel-open-page"),
            close));
        head.Children.Add(Ui.Text(item.Title, 20, Microsoft.UI.Text.FontWeights.SemiBold, wrap: true).Id("panel-title"));
        head.Children.Add(StageBlock(item));
        head.Children.Add(tab.Element);
    }

    private FrameworkElement StageBlock(BoardItem item)
    {
        var work = Model.AgentDetail?.Detail.Work;
        var since = work?.StageSince is { } at && DateTimeOffset.TryParse(at, out var when) ? $"since {when.ToLocalTime():HH:mm}" : null;
        var cause = StageWords.Cause(work?.StageCause, item.Pr?.Number);
        var line = string.Join(", ", new[] { since, cause }.Where(part => part is not null));
        var names = new Grid();
        for (var index = 0; index < Ui.StageNames.Length; index++)
        {
            names.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            var label = Ui.Text(Ui.StageNames[index], 11, Ui.Stages[index] == item.Stage ? Microsoft.UI.Text.FontWeights.SemiBold : null,
                Ui.Stages[index] == item.Stage ? Ui.TextPrimary : Ui.TextTertiary);
            label.HorizontalAlignment = HorizontalAlignment.Center;
            Grid.SetColumn(label, index);
            names.Children.Add(label);
        }
        FrameworkElement next = item.Ask is { } ask
            ? Ui.Columns("auto, *, auto", Ui.Dot("waits"), Ui.Caption(ask == "merge_gate" ? "Waits on your merge approval" : "Waits on your answer", Ui.TextPrimary).Margin(8, 0, 0, 0),
                Ui.Button("Open ask", () => shell.Navigate(Destination.Today)).Id("panel-open-ask"))
            : item.Health is { } health ? Ui.Row(8, Ui.Dot(health.State), Ui.Caption(health.State == "quiet" ? $"{health.Session} has been quiet for {health.Minutes} min" : $"{health.Session} is working on it"))
            : Ui.Caption(StageWords.WaitsFor(item.Stage));
        return Ui.Card(Ui.Column(10,
            Ui.Row(8, Ui.BodyStrong(item.Ended?.Capitalized() ?? Ui.StageName(item.Stage)), line.Length > 0 ? Ui.Caption(line, Ui.TextTertiary) : null),
            Ui.StageTrack(item.Stage, large: true), names, new Border { Height = 1, Background = Ui.Divider }, next), 14, 12)
            .Id("panel-stage").Tip("The stage comes from PRs, CI, QA and releases; a drag never moves it");
    }

    private FrameworkElement Shared(SharedCard item)
    {
        var column = Ui.Column(12);
        if (tab.Value == "Activity")
        {
            var entries = item.History.Select(change => new TimelineEntry
            {
                At = change.At, Kind = change.Field == "stage" ? "stage" : "edit", Tone = change.Field == "stage" ? "stage" : "plain",
                Title = $"{change.Field.Words().Capitalized()}: {Json.Text(change.Old)} → {Json.Text(change.New)}", Detail = change.Actor,
            }).Concat(item.Comments.Select(comment => new TimelineEntry { At = comment.At, Kind = "message", Tone = "plain", Title = comment.Body, Detail = comment.Author }));
            return Scrolled(column, Activity(entries.OrderByDescending(e => e.At, StringComparer.Ordinal).ToList()));
        }
        if (tab.Value == "Thread")
        {
            // A shared item's thread is its comments, held on the hub with the item.
            if (threadError is { } error) column.Children.Add(Ui.Prose(error, Ui.Critical));
            if (item.Comments.Count == 0) column.Children.Add(Ui.Caption("No comments yet."));
            foreach (var comment in item.Comments) column.Children.Add(Comment(comment.Author, comment.Body, comment.At).Id($"comment-{comment.Id}"));
            threadMessages.Content = column;
            return threadView;
        }
        column.Children.Add(Ui.Columns("90, *", Ui.Caption("Assignee", Ui.TextTertiary),
            item.Assignee is { } assignee ? Ui.Row(6, Ui.Avatar(assignee), Ui.Text(assignee)) : Ui.Caption("No one", Ui.TextTertiary)));
        column.Children.Add(Ui.Columns("90, *", Ui.Caption("Plan", Ui.TextTertiary), Ui.Text(item.Horizon.Capitalized())));
        if (item.Labels.Count > 0) column.Children.Add(Ui.Columns("90, *", Ui.Caption("Labels", Ui.TextTertiary), Ui.Row(4, [.. item.Labels.Select(l => Ui.ToneChip(l))])));
        column.Children.Add(Ui.Group(Ui.Column(8, Ui.BodyStrong("Description"),
            Ui.Prose(string.IsNullOrWhiteSpace(item.Body) ? "No description yet. Add why it matters and when it’s done." : item.Body,
                string.IsNullOrWhiteSpace(item.Body) ? Ui.TextTertiary : null)), 14));
        if (item.Parent is { } parent && Model.Shared.FirstOrDefault(card => card.Id == parent) is { } up)
        {
            column.Children.Add(Ui.Button($"Parent: {up.Title}", () => shell.Open(new AppModel.Selection.Shared(up.Id))));
        }
        foreach (var child in Model.Shared.Where(card => card.Parent == item.Id))
        {
            column.Children.Add(Ui.Button($"Child: {child.Title}", () => shell.Open(new AppModel.Selection.Shared(child.Id))));
        }
        foreach (var part in item.Parts)
        {
            column.Children.Add(Ui.Row(6, Ui.Icon(Ui.GlyphAgent, 12, Ui.TextSecondary),
                Ui.Caption($"{part.Link.LocalId} · {part.Link.Laptop} · {part.Stage.Words()}")));
        }
        column.Children.Add(Ui.MiniHead("Carried out by", Model.Links.Count + item.Parts.Count));
        foreach (var linked in Model.Links)
        {
            var row = Ui.Column(2, Ui.Button($"{linked.Title} · {linked.Id}", () => shell.Open(new AppModel.Selection.Agent(linked.Id))),
                Ui.Caption($"{linked.Stage.Words()} · {linked.Prs.Count} PRs · {linked.Evidence.Count} evidence"));
            foreach (var pr in linked.Prs)
            {
                if (pr.Str("url") is not { } url) continue;
                var link = new HyperlinkButton { Content = $"#{pr.Num("number")} {pr.Str("title")} ({pr.Str("ci")})" };
                link.Click += (_, _) => Ui.Open(url);
                row.Children.Add(link);
            }
            if (linked.Handoff is { } handoff && handoff.First("body_md", "text") is { } note) row.Children.Add(Ui.Prose(note, Ui.TextSecondary, 12));
            column.Children.Add(row.Id($"linked-{linked.Id}"));
        }
        var board = BoardItem.From(item);
        column.Children.Add(Ui.Row(8,
            Ui.Button("Edit…", () => _ = EditDialog.ShowAsync(shell, item)).Id("panel-edit"),
            Ui.Button(board.IsArchived ? "Restore" : "Archive", () => _ = Model.ArchiveAsync(item.Id, !board.IsArchived)).Id("panel-archive"),
            Ui.Button("Copy link", () => BoardPage.Copy(item.Link), glyph: Ui.GlyphLink).Id("panel-copy-link")));
        return Scrolled(column);
    }

    private FrameworkElement Agent(AgentDetail item)
    {
        var column = Ui.Column(12);
        if (tab.Value == "Activity") return Scrolled(column, Activity(item.Timeline));
        if (tab.Value == "Thread") return Thread(column);
        var card = Model.Agents.FirstOrDefault(a => a.Id == item.Detail.Work.Id);
        column.Children.Add(Ui.Columns("90, *", Ui.Caption("Session", Ui.TextTertiary),
            card?.Health is { } health ? Ui.Row(6, Ui.Dot(health.State), Ui.Text(health.Words)) : Ui.Caption("None live", Ui.TextTertiary)));
        column.Children.Add(Ui.Columns("90, *", Ui.Caption("Repo", Ui.TextTertiary), Ui.Text(item.Detail.Work.Repo ?? "None")));
        column.Children.Add(Ui.Group(Ui.Column(8, Ui.BodyStrong("Description"),
            Ui.Prose(string.IsNullOrWhiteSpace(item.Detail.Work.BodyMd) ? "No description." : item.Detail.Work.BodyMd!, string.IsNullOrWhiteSpace(item.Detail.Work.BodyMd) ? Ui.TextTertiary : null)), 14));
        if (item.SharedId is { } sharedId && Model.Shared.FirstOrDefault(card => card.Id == sharedId) is { } shared)
        {
            column.Children.Add(Ui.Button($"Carries out: {shared.Title}", () => shell.Open(new AppModel.Selection.Shared(sharedId))));
        }
        else if (item.SharedId is null)
        {
            column.Children.Add(Ui.Caption("Not linked to a shared item. Link it from Agents.", Ui.TextTertiary));
        }
        foreach (var pr in item.Detail.Prs)
        {
            var link = new HyperlinkButton { Content = pr.Title ?? pr.Url };
            link.Click += (_, _) => Ui.Open(pr.Url);
            column.Children.Add(link);
        }
        if (card is not null)
        {
            column.Children.Add(Ui.Button("Rename…", () => _ = ItemMenu.Rename(shell, BoardItem.From(card))).Id("panel-rename"));
        }
        return Scrolled(column);
    }

    /// <summary>One timeline, newest first: each stage change names the fact that moved it; edits are marked.</summary>
    private static List<UIElement> Activity(IReadOnlyList<TimelineEntry> entries)
    {
        var rows = new List<UIElement>();
        if (entries.Count == 0) rows.Add(Ui.Caption("Nothing has happened to it yet.", Ui.TextTertiary));
        foreach (var entry in entries)
        {
            var time = DateTimeOffset.TryParse(entry.At, out var at) ? at.ToLocalTime().ToString("d MMM HH:mm") : "";
            var text = Ui.Column(3, Ui.Text(entry.Title, 14, entry.Kind == "stage" ? Microsoft.UI.Text.FontWeights.SemiBold : null, wrap: true));
            if (entry.Detail is { } detail) text.Children.Add(Ui.Prose(detail, Ui.TextSecondary, 12));
            if (entry.Kind == "stage") text.Children.Add(Ui.ToneChip("From a fact", Ui.Tone.Accent));
            if (entry.Kind == "edit") text.Children.Add(Ui.Caption("A person’s edit", Ui.TextTertiary));
            rows.Add(Ui.Columns("74, 18, *", Ui.Caption(time, Ui.TextTertiary), TodayPage.Mark(entry.Tone), text));
        }
        return rows;
    }

    private FrameworkElement Thread(StackPanel column)
    {
        if (threadError is { } error) column.Children.Add(Ui.Prose(error, Ui.Critical));
        if (thread is { } data)
        {
            var messages = data.List("messages");
            if (messages.Count == 0) column.Children.Add(Ui.Caption("No messages about this item yet."));
            foreach (var message in messages)
            {
                column.Children.Add(Comment(message.First("from_name", "who", "from_actor") ?? "", message.Str("text") ?? "", message.Str("at"))
                    .Id($"thread-message-{message.Str("id")}"));
            }
            column.Children.Add(Ui.Caption(ReachCaption(data)).Id("thread-reach"));
        }
        threadMessages.Content = column;
        return threadView;
    }

    private async Task LoadThreadAsync(string id)
    {
        threadFor = id;
        try
        {
            thread = await Model.CallAsync("room.thread", new { id });
            threadError = null;
        }
        catch (LoomException error)
        {
            thread = null;
            threadError = error.Message;
        }
        Render();
    }

    private async Task SendAsync()
    {
        var text = reply.Text.Trim();
        if (text.Length == 0 || threadFor is not { } work) return;
        try
        {
            if (Model.Selected is AppModel.Selection.Shared)
            {
                await Model.CallAsync("shared.comment", new { id = work, text });
                await Model.ReloadSharedAsync();
            }
            else
            {
                // The item's address reaches the sessions working on it, never the whole room.
                await Model.CallAsync("room.post", new { to = $"work:{work}", text, work });
            }
            reply.Text = "";
            threadError = null;
            threadFor = null;
            Render();
        }
        catch (LoomException error)
        {
            threadError = error.Message;
            Render();
        }
    }

    /// <summary>Who a message here reaches now, from loom's own facts (<c>room.thread</c>'s <c>reaches</c>).</summary>
    private static string ReachCaption(JsonElement data)
    {
        if (data.Field("reaches") is not { } reaches) return "A message here goes to the sessions working on this item.";
        var names = reaches.List("members").Select(MemberLabel).OfType<string>().ToList();
        return names.Count == 0
            ? "Nobody is on this item now: a message here waits and reaches the next session that takes it."
            : $"A message here goes to {string.Join(", ", names)}. Nobody else gets it.";
    }

    /// <summary>A member's handle and its first reason, as "Kai (runs on it)".</summary>
    private static string? MemberLabel(JsonElement member)
    {
        if (member.Str("handle") is not { } handle) return null;
        var first = member.List("why").FirstOrDefault();
        var words = first.ValueKind == JsonValueKind.String ? Reason(first.GetString()) : null;
        return words is null ? handle : $"{handle} ({words})";
    }

    /// <summary>The words core gives each reason (<c>item_reach::Why::words</c>).</summary>
    private static string? Reason(string? why) => why switch
    {
        "runs" => "runs on it",
        "holds" => "holds it",
        "pr" => "holds its PR",
        "branch" => "is on its branch",
        "files" => "holds files for it",
        "handoff" => "wrote its handoff",
        "thread" => "wrote in its thread",
        _ => null,
    };

    private static FrameworkElement Comment(string author, string text, string? at) =>
        Ui.Column(2, Ui.Columns("*, auto", Ui.BodyStrong(author), Ui.Caption(Ui.Ago(at))), Ui.Prose(text));

    private static FrameworkElement Scrolled(StackPanel column, IEnumerable<UIElement>? more = null)
    {
        foreach (var part in more ?? []) column.Children.Add(part);
        return Ui.Scroll(column).Id("panel-body");
    }
}
