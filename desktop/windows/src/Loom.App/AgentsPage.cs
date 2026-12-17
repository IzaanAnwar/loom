using System.Globalization;
using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace Loom.App;

/// <summary>Agents, as the Mac app's AgentsView: this PC's agent work in columns that follow facts (Waiting on you,
/// Building, In review, Merged waiting to ship), read-only, under a strip of live sessions; Sessions holds the runs,
/// coordination and capacity.</summary>
public sealed class AgentsPage : Page
{
    private readonly Grid root = new();
    private readonly ContentControl body = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly Segmented tab = new("agents-view", ["Work", "Sessions"]);
    private readonly ToggleButton done = new() { Content = "Done today" };
    private readonly TextBlock slots = Ui.Caption("", Ui.TextTertiary);
    private readonly RunsPage sessions;
    private bool showsAllMerged;

    public AgentsPage(MainWindow shell) : base(shell)
    {
        sessions = new RunsPage(shell);
        tab.Changed += Render;
        done.Id("agents-done", "Done today");
        done.Click += (_, _) => Model.ShowAgents(done.IsChecked == true ? AppModel.AgentFilter.Done : AppModel.AgentFilter.Active);
        root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        var bar = Ui.Columns("auto, auto, auto, *, auto, auto", Ui.Text("Agents", 18, FontWeights.SemiBold), Ui.Caption("This PC", Ui.TextTertiary),
            tab.Element, new Grid(), slots, done);
        bar.ColumnSpacing = 12;
        root.Children.Add(bar.Margin(20, 12, 20, 12));
        Grid.SetRow(body, 1);
        root.Children.Add(body);
        root.Id("agents-page");
    }

    public override FrameworkElement Element => root;

    public override void Shown()
    {
        if (tab.Value == "Sessions") sessions.Shown();
        Render();
    }

    public override void Render()
    {
        slots.Text = Model.Builders is { Limit: { } limit } builders ? $"{builders.Load} of {limit} builder slots in use" : "";
        slots.Foreground = Model.Builders?.Full == true ? Ui.Caution : Ui.TextTertiary;
        done.Visibility = tab.Value == "Work" ? Visibility.Visible : Visibility.Collapsed;
        if (tab.Value == "Sessions")
        {
            body.Content = sessions.Element;
            sessions.Render();
            return;
        }
        var items = Model.Agents.Where(card => Model.Filter.Matches(BoardItem.From(card), Model.Spaces)).ToList();
        var column = Ui.Column(14);
        if (Model.LiveSessions.Count > 0) column.Children.Add(Strip());
        if (Model.AgentsShown == AppModel.AgentFilter.Done)
        {
            column.Children.Add(Rows.Section("Finished", items, Shell, "agents-finished"));
        }
        else if (items.Count == 0)
        {
            column.Children.Add(Ui.Unavailable(Ui.GlyphAgent, "No agent work in flight", "Items your sessions work on show here, in columns that follow their facts."));
        }
        else
        {
            column.Children.Add(Ui.Caption("Columns follow facts: runs, PRs, CI and merges. Nothing here moves by drag.", Ui.TextTertiary));
            column.Children.Add(Columns(items));
        }
        column.Padding = new Thickness(20, 4, 20, 20);
        body.Content = Ui.Scroll(column);
    }

    /// <summary>The live sessions with their health and what each is on; waiting and quiet ones first.</summary>
    private FrameworkElement Strip()
    {
        var row = Ui.Row(10);
        foreach (var session in Model.LiveSessions)
        {
            var words = session.State switch
            {
                "waits" => "waits on you",
                "quiet" => $"quiet {session.Minutes} min",
                _ => session.Minutes < 1 ? "working · now" : $"working · {session.Minutes} min",
            };
            var content = Ui.Column(4,
                Ui.Columns("auto, *, auto", Ui.Dot(session.State), Ui.Text(session.Name, 14, FontWeights.SemiBold).Margin(6, 0, 0, 0),
                    Ui.Caption(words, session.State == "working" ? Ui.TextTertiary : Ui.Caution)),
                Ui.Caption(session.Work?.Title ?? "Between items"));
            var card = Ui.Subtle(content, () =>
            {
                if (session.Work is { } work) Shell.Open(new AppModel.Selection.Agent(work.Id));
                else _ = Message(session);
            });
            card.Background = Ui.CardBackground;
            card.BorderBrush = Ui.CardStroke;
            card.BorderThickness = new Thickness(1);
            card.CornerRadius = new CornerRadius(10);
            card.Padding = new Thickness(10);
            row.Children.Add(card.Width(230).Id($"session-{session.Id}", $"{session.Name}, {words}")
                .Tip(session.Work is { } on ? $"Open {on.Id}" : $"Message {session.Name}"));
        }
        return Ui.Scroll(row, horizontal: true).Id("live-sessions");
    }

    private FrameworkElement Columns(List<AgentCard> items)
    {
        string[] shipping = ["merged", "on_qa", "qa_verified"];
        var rest = items.Where(c => c.Ask is null).ToList();
        (string Title, List<AgentCard> Cards)[] columns =
        [
            ("Waiting on you", items.Where(c => c.Ask is not null).ToList()),
            ("Building", rest.Where(c => c.Stage != "in_pr" && !shipping.Contains(c.Stage) && c.Stage != "in_prod").ToList()),
            ("In review", rest.Where(c => c.Stage == "in_pr").ToList()),
            ("Merged, waiting to ship", rest.Where(c => shipping.Contains(c.Stage)).ToList()),
        ];
        var grid = new Grid { ColumnSpacing = 14 };
        for (var index = 0; index < columns.Length; index++)
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star), MinWidth = 220 });
            var (title, cards) = columns[index];
            var merged = title.StartsWith("Merged", StringComparison.Ordinal);
            var column = Ui.Column(8, Ui.Row(8, Ui.Text(title, 14, FontWeights.SemiBold), Ui.Caption(cards.Count.ToString(CultureInfo.InvariantCulture), Ui.TextTertiary)));
            foreach (var card in merged && !showsAllMerged ? cards.Take(3) : cards) column.Children.Add(Card(card, merged));
            if (cards.Count == 0) column.Children.Add(Ui.Caption(title == "Waiting on you" ? "Nothing waits on you." : "None", Ui.TextTertiary));
            if (merged && cards.Count > 3)
            {
                column.Children.Add(Ui.Subtle(Ui.Caption(showsAllMerged ? "Show less" : $"{cards.Count - 3} more"), () =>
                {
                    showsAllMerged = !showsAllMerged;
                    Render();
                }).Id("merged-more"));
            }
            if (merged && cards.Count > 0) column.Children.Add(Ui.Prose("They leave this column when a release takes them to QA or prod.", Ui.TextTertiary, 12));
            Grid.SetColumn(column, index);
            grid.Children.Add(column.Id($"column-{index}", title));
        }
        return grid;
    }

    /// <summary>One agent item: id and session, title, the shared item it carries out (or Link…), and its facts.</summary>
    private FrameworkElement Card(AgentCard card, bool merged)
    {
        FrameworkElement? who = merged && card.Pr is { } mpr ? Ui.ToneChip($"#{mpr.Number}", Ui.Tone.Merged)
            : card.Health is { } health ? Ui.Row(5, Ui.Dot(health.State), Ui.Caption(health.State == "quiet" ? $"{health.Session}, {health.Minutes} min" : health.Session,
                health.State == "working" ? Ui.TextSecondary : Ui.Caution))
            : merged ? null : Ui.Row(5, Ui.Dot(null), Ui.Caption("No session", Ui.TextTertiary));
        var column = Ui.Column(7, Ui.Columns("auto, *, auto", Ui.Mono(card.Id, Ui.TextTertiary), new Grid(), who),
            Ui.Text(card.Title, 14, FontWeights.SemiBold, wrap: true));
        if (!merged)
        {
            if (card.SharedId is { } shared)
            {
                var title = Model.Shared.FirstOrDefault(s => s.Id == shared)?.Title;
                column.Children.Add(Ui.Subtle(Ui.Caption($"{(title is null ? "A shared item" : $"“{title}”")} on the shared board", Ui.TextTertiary), () =>
                {
                    Shell.Navigate(Destination.Shared);
                    Shell.Open(new AppModel.Selection.Shared(shared));
                }));
            }
            else
            {
                var link = AskCard.Plain("Link…", () => _ = Link(card)).Id($"link-{card.Id}").Tip("Link it to the shared item it carries out");
                column.Children.Add(Ui.Row(6, Ui.Caption("Not linked to a shared item", Ui.TextTertiary), link));
            }
        }
        var chips = Ui.Row(6);
        if (!merged && card.Pr is { } pr) chips.Children.Add(Ui.ToneChip(Rows.PrWords(pr), pr.Ci == "success" ? Ui.Tone.Ok : pr.Ci == "failure" ? Ui.Tone.Bad : Ui.Tone.Neutral));
        if (card.Ask is { } ask) chips.Children.Add(Ui.ToneChip(ask switch { "merge_gate" => "Merge gate", "gate" => "Gate", "review" => "Review", _ => "Decision" }, Ui.Tone.Ask));
        if (card.Health is { State: "quiet" } quiet && Model.LiveSessions.FirstOrDefault(s => s.Name == quiet.Session) is { } session)
        {
            chips.Children.Add(Ui.Button($"Message {session.Name}", () => _ = Message(session)).Id($"message-{session.Id}"));
        }
        if (chips.Children.Count > 0) column.Children.Add(chips);
        var selected = Model.Selected is AppModel.Selection.Agent agent && agent.Id == card.Id;
        var button = Ui.Subtle(column, () => Shell.Open(new AppModel.Selection.Agent(card.Id)), selected);
        button.Background = Ui.CardBackground;
        button.BorderBrush = selected ? Ui.Accent : Ui.CardStroke;
        button.BorderThickness = new Thickness(selected ? 2 : 1);
        button.CornerRadius = new CornerRadius(10);
        button.Padding = new Thickness(12, 10, 12, 10);
        button.DoubleTapped += (_, _) => Shell.OpenWindow(BoardItem.From(card));
        return button.Id($"agent-card-{card.Id}", card.Title);
    }

    private async Task Link(AgentCard card)
    {
        if (Shell.Content.XamlRoot is null) return;
        var open = Model.Shared.Where(s => s.Ended is null && s.ArchivedAt is null).ToList();
        if (open.Count == 0)
        {
            Shell.ShowError(Model.SharedError ?? "The shared board has no open items to link to.");
            return;
        }
        var list = new ListView { SelectionMode = ListViewSelectionMode.Single, MaxHeight = 320 }.Id("link-picker");
        foreach (var item in open) list.Items.Add(new ListViewItem { Content = item.Title, Tag = item.Id });
        var dialog = new ContentDialog
        {
            XamlRoot = Shell.Content.XamlRoot,
            Title = $"Link {card.Id} to a shared item",
            Content = list.Width(420),
            PrimaryButtonText = "Link",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
        }.Id("link-sheet");
        if (await dialog.ShowAsync() != ContentDialogResult.Primary || list.SelectedItem is not ListViewItem { Tag: string shared }) return;
        await Model.ActAsync("agent.link", new { id = card.Id, shared }, $"{card.Id} now carries out the shared item");
    }

    private async Task Message(LiveSession session)
    {
        var text = await Act.Ask(Shell, $"Message {session.Name}", "It reads this after its next step", multiline: true);
        if (!string.IsNullOrWhiteSpace(text)) await Model.ActAsync("session.message", new { id = session.Id, text = text.Trim() }, $"Sent to {session.Name}");
    }
}
