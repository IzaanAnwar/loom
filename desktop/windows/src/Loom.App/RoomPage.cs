using System.Text.Json;
using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>
/// The room as team chat: channels (everyone, the owner's desk, repos, items), a channel's posts with their threads
/// folded, one message with its replies and its delivered and read receipts, and a composer that reaches everyone,
/// a person or any listed session (the owner's own or a teammate's). Credentials go sealed to one teammate.
/// </summary>
public sealed class RoomPage : Page
{
    private readonly Grid root = new();
    private readonly ListView channels = new() { SelectionMode = ListViewSelectionMode.Single, Width = 230 };
    private readonly ContentControl stream = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly ContentControl thread = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly ColumnDefinition threadColumn = new() { Width = new GridLength(0) };
    private readonly AutoSuggestBox to = new() { PlaceholderText = "To: everyone", Width = 200 };
    private readonly TextBox compose = new() { PlaceholderText = "Message", AcceptsReturn = false };
    private readonly TextBox threadReply = new() { PlaceholderText = "Reply in thread" };
    private readonly TextBlock status = Ui.Caption("");
    private readonly TextBlock hint = Ui.Caption("Everyone in the room gets it.", Ui.TextTertiary);
    private readonly ContentControl catchUpCard = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };
    private List<JsonElement> channelList = [];
    private List<string> members = [];
    /// <summary>The people and sessions the hub lists: teammates on other laptops, never this laptop's sessions.</summary>
    private HashSet<string> teammates = new(StringComparer.OrdinalIgnoreCase);
    private string channel = "all";
    private string? openMessage;
    private long loadedAt = long.MinValue;

    public RoomPage(MainWindow shell) : base(shell)
    {
        to.Id("room-to");
        compose.Id("room-compose");
        threadReply.Id("thread-reply-room");
        channels.Id("room-channels");
        channels.SelectionChanged += (_, _) =>
        {
            if (channels.SelectedItem is FrameworkElement { Tag: string id } && id != channel)
            {
                channel = id;
                openMessage = null;
                _ = LoadStreamAsync();
            }
        };
        to.TextChanged += (box, e) =>
        {
            if (e.Reason == AutoSuggestionBoxTextChangeReason.UserInput)
            {
                box.ItemsSource = members.Where(m => m.Contains(box.Text, StringComparison.CurrentCultureIgnoreCase)).Take(12).ToList();
            }
        };
        compose.KeyDown += (_, e) =>
        {
            if (e.Key == Windows.System.VirtualKey.Enter) { e.Handled = true; _ = PostAsync(); }
        };
        threadReply.KeyDown += (_, e) =>
        {
            if (e.Key == Windows.System.VirtualKey.Enter) { e.Handled = true; _ = ReplyAsync(); }
        };
        var send = Ui.Button("Send", () => _ = PostAsync(), accent: true, glyph: Ui.GlyphSend).Id("room-send");
        var secret = Ui.Button("Send a secret", () => _ = SecretDialog.ShowAsync(Shell, members), glyph: Ui.GlyphLock).Id("room-secret");
        var inbox = Ui.Button("Sent to you", () => _ = SecretDialog.InboxAsync(Shell), glyph: Ui.GlyphLock).Id("room-sent-to-you");
        var composer = Ui.Column(4, Ui.Columns("auto, *, auto, auto, auto", to, compose, send, secret, inbox), hint).Margin(16, 8, 16, 12);
        var center = Ui.Rows("auto, *, auto", status.Margin(16, 8, 16, 0), stream, composer);

        root.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        root.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        root.ColumnDefinitions.Add(threadColumn);
        channels.Width = 300;
        var side = Ui.Rows("auto, *", catchUpCard.Margin(10, 12, 10, 4), channels);
        side.Background = Ui.SubtleFill;
        side.BorderBrush = Ui.Divider;
        side.BorderThickness = new Thickness(0, 0, 1, 0);
        root.Children.Add(side);
        Grid.SetColumn(center, 1);
        root.Children.Add(center);
        Grid.SetColumn(thread, 2);
        root.Children.Add(thread);
        root.Id("room-page");
    }

    public override FrameworkElement Element => root;

    public override void Shown()
    {
        loadedAt = long.MinValue;
        Render();
    }

    public override void Render()
    {
        if (loadedAt == Model.Cursor) return;
        loadedAt = Model.Cursor;
        _ = LoadAllAsync();
    }

    private async Task LoadAllAsync()
    {
        try
        {
            channelList = (await Model.CallAsync("room.channels")).List().ToList();
            var who = await Model.CallAsync("room.who");
            members = who.List("members").Select(m => m.Str("handle") ?? "").Where(h => h.Length > 0).Distinct().ToList();
            teammates = new(who.List("teammates").Select(t => t.Str("address") ?? "").Where(a => a.Length > 0), StringComparer.OrdinalIgnoreCase);
            try
            {
                var people = (await Model.CallAsync<List<Teammate>>("team.list")).Select(t => t.Id).ToList();
                teammates.UnionWith(people);
                members.AddRange(people);
            }
            catch (LoomException)
            {
                // No hub linked: the room reaches this laptop's own sessions only.
            }
            var digest = await Model.CallAsync("room.digest", new { hours = 24 });
            var parts = new List<string> { TodayPage.Plural((int)(digest.Num("messages") ?? 0), "message") };
            var unanswered = digest.List("unanswered").Count;
            if (unanswered > 0) parts.Add($"{TodayPage.Plural(unanswered, "ask")} without an answer");
            if (digest.List("threads").Count > 0) parts.Add($"{TodayPage.Plural(digest.List("threads").Count, "item thread")} moved");
            var card = Ui.Card(Ui.Column(4, Ui.BodyStrong("Since yesterday"), Ui.Prose(string.Join(". ", parts) + ".", Ui.TextSecondary, 12)), 12);
            card.Tapped += (_, _) => _ = CatchUpAsync();
            catchUpCard.Content = card.Id("room-catch-up", "Catch up").Tip("Open the catch-up");
            DrawChannels();
            await LoadStreamAsync();
            if (openMessage is { } id) await OpenAsync(id);
        }
        catch (LoomException error)
        {
            status.Text = error.Message;
        }
    }

    private void DrawChannels()
    {
        channels.Items.Clear();
        if (Model.Today?.Asks is { Count: > 0 } asks)
        {
            channels.Items.Add(new ListViewHeaderItem { Content = $"Needs a reply · {asks.Count}" });
            foreach (var ask in asks)
            {
                var row = Ui.Columns("auto, *", Ui.Dot("waits"), Ui.Column(1, Ui.Text(ask.FromName ?? "A session"), Ui.Caption(ask.Text, Ui.TextTertiary)).Margin(8, 0, 0, 0));
                row.Tag = "owner";
                channels.Items.Add(row.Id($"needs-reply-{ask.Id}"));
            }
        }
        var rooms = channelList.Where(c => c.Str("kind") is "all" or "repo" or "owner").ToList();
        var threads = channelList.Except(rooms).ToList();
        if (rooms.Count > 0) channels.Items.Add(new ListViewHeaderItem { Content = "Channels" });
        Add(rooms);
        if (threads.Count > 0) channels.Items.Add(new ListViewHeaderItem { Content = $"Item threads · {threads.Count}" });
        Add(threads);
    }

    private void Add(IEnumerable<JsonElement> list)
    {
        foreach (var item in list)
        {
            var id = item.Str("id") ?? "all";
            var unread = item.Num("unread") ?? 0;
            var label = Ui.Columns("*, auto", Ui.Text(item.Str("label") ?? id),
                unread > 0 ? Ui.Chip(unread.ToString(System.Globalization.CultureInfo.InvariantCulture), Ui.AccentSoft) : null);
            label.Tag = id;
            channels.Items.Add(label.Id($"channel-{id}", item.Str("label") ?? id));
            if (id == channel) channels.SelectedItem = label;
        }
        hint.Text = channel == "all" ? "Everyone in the room gets it." : channel.StartsWith("repo:", StringComparison.Ordinal)
            ? "Everyone working on this repo gets it." : "Everyone on the thread gets it, its sessions included.";
    }

    private JsonElement? Current => channelList.FirstOrDefault(c => c.Str("id") == channel) is { ValueKind: JsonValueKind.Object } found ? found : null;

    private async Task LoadStreamAsync()
    {
        try
        {
            var page = await Model.CallAsync("room.stream", new { channel, notices = false });
            var column = Ui.Column(10);
            var title = Current?.Str("label") ?? "Everyone";
            column.Children.Add(Ui.Subtitle(title));
            var posts = page.List("posts");
            if (posts.Count == 0) column.Children.Add(Ui.Caption("No messages yet.").Id("room-empty"));
            foreach (var post in posts.OrderBy(p => p.Str("at"), StringComparer.Ordinal)) column.Children.Add(Post(post));
            column.Padding = new Thickness(16, 8, 16, 8);
            var scroll = Ui.Scroll(column).Id("room-stream");
            stream.Content = scroll;
            scroll.Loaded += (_, _) => scroll.ChangeView(null, scroll.ScrollableHeight, null, disableAnimation: true);
            status.Text = page.Num("notices_hidden") is > 0 and var hidden ? $"{hidden} status notes from sessions and loom are folded away" : "";
            if (page.Num("read_upto") is { } upto && posts.Count > 0)
            {
                var newest = posts.Max(p => p.Num("seq") ?? 0);
                if (newest > upto) await Model.CallAsync("room.read", new { channel, upto = newest });
            }
        }
        catch (LoomException error)
        {
            stream.Content = Ui.Unavailable(Ui.GlyphWarning, "The room could not load", error.Message);
        }
    }

    private FrameworkElement Post(JsonElement post)
    {
        var id = post.Str("id") ?? "";
        var who = post.First("who", "from_name", "from_actor") ?? "";
        var header = Ui.Row(8, Ui.Text(who, 13, FontWeights.SemiBold), Ui.Caption(Ui.Ago(post.Str("at"))));
        if (post.Str("kind") is "request") header.Children.Add(Ui.Chip("asks", Ui.CautionSoft));
        if (post.Str("to") is { } target && target != "all") header.Children.Add(Ui.Caption($"to {target}"));
        if (post.Str("work") is { } work) header.Children.Add(Ui.Mono(work));
        var column = Ui.Column(2, header, Ui.Prose(post.Str("text") ?? "").Id($"post-text-{id}"));
        var mine = post.Str("via") == "board" || (post.Str("direction") == "out" && post.Str("from_session") is null);
        if (mine)
        {
            var recipients = post.List("recipients").Select(r => r.GetString() ?? "").Where(r => r.Length > 0).ToList();
            column.Children.Add(Ui.Caption(post.Str("acked_at") is { } read ? $"Read {Ui.Ago(read)}" : recipients.Count > 0 ? $"Delivered to {string.Join(", ", recipients)}" : "Sent", Ui.TextTertiary));
        }
        var replies = post.Num("replies") ?? 0;
        var open = Ui.Subtle(Ui.Caption(replies > 0 ? $"{replies} replies · open thread" : "Reply or see receipts"), () => _ = OpenAsync(id))
            .Id($"open-thread-{id}");
        open.HorizontalAlignment = HorizontalAlignment.Left;
        column.Children.Add(open);
        return column.Id($"post-{id}");
    }

    /// <summary>One message with its replies and who it reached (delivered, read).</summary>
    private async Task OpenAsync(string id)
    {
        openMessage = id;
        try
        {
            var view = await Model.CallAsync("room.message", new { id });
            var column = Ui.Column(10, Ui.Columns("*, auto", Ui.Subtitle("Thread"),
                Ui.IconButton(Ui.GlyphClose, "Close thread", CloseThread).Id("thread-close")));
            if (view.Field("message") is { } message)
            {
                column.Children.Add(Ui.BodyStrong(message.First("from_name", "from_actor") ?? ""));
                column.Children.Add(Ui.Prose(message.Str("text") ?? ""));
            }
            foreach (var receipt in view.List("receipts"))
            {
                var seen = receipt.Str("seen_at") is { } at ? $"read {Ui.Ago(at)}" : $"delivered {Ui.Ago(receipt.Str("delivered_at"))}";
                column.Children.Add(Ui.Caption($"{receipt.Str("to")}: {seen}").Id($"receipt-{receipt.Str("to")}"));
            }
            foreach (var reply in view.List("replies"))
            {
                column.Children.Add(Ui.Column(2, Ui.Row(8, Ui.Text(reply.First("from_name", "from_actor") ?? "", 13, FontWeights.SemiBold),
                    Ui.Caption(Ui.Ago(reply.Str("at")))), Ui.Prose(reply.Str("text") ?? "")).Id($"reply-{reply.Str("id")}"));
            }
            column.Padding = new Thickness(16);
            if (threadReply.Parent is Panel parent) parent.Children.Remove(threadReply);
            var send = Ui.Button("Reply", () => _ = ReplyAsync(), accent: true).Id("thread-reply-send");
            var pane = Ui.Rows("*, auto", Ui.Scroll(column), Ui.Columns("*, auto", threadReply, send).Margin(12));
            pane.BorderBrush = Ui.Divider;
            pane.BorderThickness = new Thickness(1, 0, 0, 0);
            thread.Content = pane.Id("room-thread");
            threadColumn.Width = new GridLength(340);
        }
        catch (LoomException error)
        {
            status.Text = error.Message;
        }
    }

    /// <summary>A summary of the last day instead of a wall of unread messages (room.digest).</summary>
    private async Task CatchUpAsync()
    {
        if (await Act.Run(Shell, "room.digest", new { hours = 24 }) is { } digest) await Act.Show(Shell, "The last 24 hours", JsonView.Build(digest));
    }

    private void CloseThread()
    {
        openMessage = null;
        thread.Content = null;
        threadColumn.Width = new GridLength(0);
    }

    private async Task PostAsync()
    {
        var text = compose.Text.Trim();
        if (text.Length == 0) return;
        var target = to.Text.Trim();
        var kind = Current?.Str("kind");
        var teammate = teammates.Contains(target) || teammates.Contains(target.Split('/')[0]);
        object args = target.Length > 0
            ? teammate ? new { to = target, teammate = true, text } : new { to = target, text }
            : kind == "item" ? new { to = channel.StartsWith("shared:", StringComparison.Ordinal) ? "all" : $"work:{channel}", text, work = channel }
            : kind == "repo" ? new { to = channel.StartsWith("repo:", StringComparison.Ordinal) ? channel : $"repo:{channel}", text }
            : new { to = "all", text };
        try
        {
            await Model.CallAsync("room.post", args);
            compose.Text = "";
            status.Text = "";
            await LoadStreamAsync();
        }
        catch (LoomException error)
        {
            status.Text = error.Message;
        }
    }

    private async Task ReplyAsync()
    {
        var text = threadReply.Text.Trim();
        if (text.Length == 0 || openMessage is not { } id) return;
        try
        {
            await Model.CallAsync("room.post", new { text, reply_to = id });
            threadReply.Text = "";
            await OpenAsync(id);
            await LoadStreamAsync();
        }
        catch (LoomException error)
        {
            status.Text = error.Message;
        }
    }
}

/// <summary>Sends text such as a password sealed to one teammate's linked laptops; the value never reaches a log,
/// an error or the room, and this app keeps no copy.</summary>
public static class SecretDialog
{
    public static async Task ShowAsync(MainWindow shell, IReadOnlyList<string> people)
    {
        if (shell.Content.XamlRoot is null) return;
        var to = new AutoSuggestBox { Header = "To (a teammate)", ItemsSource = people }.Id("secret-to");
        var label = new TextBox { Header = "What it is", PlaceholderText = "staging database password" }.Id("secret-label");
        var value = new PasswordBox { Header = "Secret" }.Id("secret-value");
        var error = Ui.Prose("", Ui.Critical);
        var dialog = new ContentDialog
        {
            XamlRoot = shell.Content.XamlRoot,
            Title = "Send a secret",
            Content = Ui.Column(12, to, label, value, error).Width(400),
            PrimaryButtonText = "Send sealed",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
        }.Id("secret-sheet");
        dialog.PrimaryButtonClick += async (_, e) =>
        {
            var deferral = e.GetDeferral();
            try
            {
                await shell.Model.CallAsync("secret.send", new { to = to.Text.Trim(), label = label.Text.Trim(), value = value.Password });
            }
            catch (LoomException failure)
            {
                error.Text = failure.Message;
                e.Cancel = true;
            }
            finally
            {
                deferral.Complete();
            }
        };
        await dialog.ShowAsync();
        value.Password = "";
    }

    /// <summary>What teammates sealed to this person: each opens once (the hub deletes it as it hands it over); a
    /// secret is shown once to copy, a file is saved to Downloads.</summary>
    public static async Task InboxAsync(MainWindow shell)
    {
        if (await Act.Run(shell, "secret.waiting", null) is not { } waiting) return;
        var column = Ui.Column(8, Ui.Caption("Each opens once: the hub deletes it as it hands it to this laptop."));
        var list = waiting.ValueKind == System.Text.Json.JsonValueKind.Array ? waiting.List() : waiting.List("waiting");
        if (list.Count == 0) column.Children.Add(Ui.Caption("Nothing waits to be opened.").Id("secrets-empty"));
        foreach (var send in list)
        {
            var id = send.Str("id") ?? "";
            column.Children.Add(Ui.Columns("*, auto", Ui.Column(2, Ui.BodyStrong(send.Str("label") ?? ""),
                Ui.Caption($"{send.Str("kind")} from {send.Str("from")} · expires {send.Str("expires_at")}")),
                Ui.Button("Open", () => _ = OpenAsync(shell, id)).Id($"secret-open-{id}")));
        }
        await Act.Show(shell, "Sent to you", column);
    }

    private static async Task OpenAsync(MainWindow shell, string id)
    {
        if (await Act.Run(shell, "secret.open", new { id }) is not { } opened) return;
        var column = Ui.Column(10, Ui.Caption($"From {opened.Str("from")}. Shown once: copy it now."));
        if (opened.Str("saved") is { } saved)
        {
            column.Children.Add(Ui.Prose($"Saved to {saved}"));
        }
        else
        {
            var value = opened.Str("value") ?? "";
            var shown = Ui.Prose(value);
            shown.FontFamily = Ui.MonoFont;
            column.Children.Add(shown);
            column.Children.Add(Ui.Button("Copy", () => BoardPage.Copy(value)));
        }
        await Act.Show(shell, opened.Str("label") ?? "Secret", column, "Done");
    }
}
