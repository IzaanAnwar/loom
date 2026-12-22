// The item panel, adapted from OpenBoard's TaskPanel.cs (MIT). See THIRD_PARTY_NOTICES.md.
using System.Text.Json;
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>The selected item beside the page: details, history (field: old to new, with the time), links between a
/// shared item and its agent items, PRs, and the item's room thread.</summary>
public sealed class ItemPanel
{
    private readonly MainWindow shell;
    private readonly Grid root = new() { Padding = new Thickness(16), RowSpacing = 12 };
    private readonly Segmented tab = new("panel-tab", ["Details", "History", "Thread"]);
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
        var close = Ui.IconButton(Ui.GlyphClose, "Close item (Esc)", () => shell.Model.Select(null)).Id("panel-close");
        root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        root.Children.Add(Ui.Columns("*, auto", tab.Element, close));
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
        body.Content = Model.SelectedShared is { } item ? Shared(item)
            : Model.AgentDetail is { } detail ? Agent(detail)
            : new ProgressRing { IsActive = true, Width = 24, Height = 24 }.Center();
    }

    private FrameworkElement Shared(SharedCard item)
    {
        var column = Ui.Column(12, Ui.Subtitle(item.Title).Id("panel-title"));
        if (tab.Value == "History") return Scrolled(column, History(item.History));
        if (tab.Value == "Thread")
        {
            // A shared item's thread is its comments, held on the hub with the item.
            if (threadError is { } error) column.Children.Add(Ui.Prose(error, Ui.Critical));
            if (item.Comments.Count == 0) column.Children.Add(Ui.Caption("No comments yet."));
            foreach (var comment in item.Comments) column.Children.Add(Comment(comment.Author, comment.Body, comment.At).Id($"comment-{comment.Id}"));
            threadMessages.Content = column;
            return threadView;
        }
        column.Children.Add(Ui.Prose(item.Body));
        if (item.Assignee is { } assignee) column.Children.Add(Ui.Columns("90, *", Ui.Caption("Assignee"), Ui.Text(assignee)));
        column.Children.Add(Ui.Caption(item.Ended is { } ended ? $"{ended.Capitalized()} · was {item.Stage.Words()}" : item.Stage.Words()).Id("panel-stage"));
        foreach (var label in item.Labels) column.Children.Add(Ui.Chip(label));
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
        if (Model.Links.Count > 0) column.Children.Add(Ui.Heading("On this laptop", Model.Links.Count));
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
        foreach (var comment in item.Comments) column.Children.Add(Comment(comment.Author, comment.Body, comment.At));
        var board = BoardItem.From(item);
        column.Children.Add(Ui.Row(8,
            Ui.Button("Edit…", () => _ = EditDialog.ShowAsync(shell, item)).Id("panel-edit"),
            Ui.Button(board.IsArchived ? "Restore" : "Archive", () => _ = Model.ArchiveAsync(item.Id, !board.IsArchived)).Id("panel-archive"),
            Ui.Button("Copy link", () => BoardPage.Copy(item.Link), glyph: Ui.GlyphLink).Id("panel-copy-link")));
        return Scrolled(column);
    }

    private FrameworkElement Agent(AgentDetail item)
    {
        var column = Ui.Column(12, Ui.Subtitle(item.Detail.Work.Title).Id("panel-title"));
        if (tab.Value == "History") return Scrolled(column, History(item.History));
        if (tab.Value == "Thread") return Thread(column);
        if (item.Detail.Work.BodyMd is { } text) column.Children.Add(Ui.Prose(text));
        column.Children.Add(Ui.Caption(item.Detail.Work.Stage.Words()).Id("panel-stage"));
        if (item.SharedId is { } sharedId && Model.Shared.FirstOrDefault(card => card.Id == sharedId) is { } shared)
        {
            column.Children.Add(Ui.Button($"Shared item: {shared.Title}", () => shell.Open(new AppModel.Selection.Shared(sharedId))));
        }
        foreach (var pr in item.Detail.Prs)
        {
            var link = new HyperlinkButton { Content = pr.Title ?? pr.Url };
            link.Click += (_, _) => Ui.Open(pr.Url);
            column.Children.Add(link);
        }
        if (Model.Agents.FirstOrDefault(a => a.Id == item.Detail.Work.Id) is { } card)
        {
            column.Children.Add(Ui.Button("Rename…", () => _ = ItemMenu.Rename(shell, BoardItem.From(card))).Id("panel-rename"));
        }
        column.Children.Add(Ui.Button("Open the item page", () => shell.ShowItemPage(item.Detail.Work.Id), accent: true).Id("panel-open-page"));
        return Scrolled(column);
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

    private static List<UIElement> History(IReadOnlyList<FieldChange> history)
    {
        var rows = new List<UIElement>();
        if (history.Count == 0) rows.Add(Ui.Caption("No changes recorded."));
        foreach (var change in history)
        {
            rows.Add(Ui.Column(4, Ui.BodyStrong(change.Field.Words().Capitalized()),
                Ui.Prose($"{Json.Text(change.Old)} → {Json.Text(change.New)}"),
                Ui.Caption($"{change.At} · {change.Actor}")));
        }
        return rows;
    }

    private static FrameworkElement Scrolled(StackPanel column, IEnumerable<UIElement>? more = null)
    {
        foreach (var part in more ?? []) column.Children.Add(part);
        return Ui.Scroll(column).Id("panel-body");
    }
}
