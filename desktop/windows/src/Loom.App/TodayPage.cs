using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>Today opens on what needs the owner, in full, with its answers; then today's items, in progress and done
/// today, and loom's load warnings.</summary>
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
        var column = Ui.Column(22, Ui.Title("Today").Id("today-title"));
        column.Children.Add(NeedsYou(board));
        column.Children.Add(Rows.Section("Today’s items", board.Today, Shell, "today-items"));
        column.Children.Add(Rows.Section("In progress", board.InProgress, Shell, "in-progress"));
        column.Children.Add(Rows.Section("Done today", board.DoneToday, Shell, "done-today"));
        foreach (var warning in board.Warnings)
        {
            column.Children.Add(Ui.Row(8, Ui.Icon(Ui.GlyphWarning, 14, Ui.Caution), Ui.Prose(warning, Ui.Caution)));
        }
        foreach (var answer in board.Answers)
        {
            column.Children.Add(Ui.Prose(answer.Text, Ui.TextSecondary, 13));
        }
        column.Padding = new Thickness(24, 20, 24, 24);
        column.Id("today-page");
        var offset = scroll.VerticalOffset;
        scroll.Content = column;
        host.Content = scroll;
        scroll.ChangeView(null, offset, null, disableAnimation: true);
    }

    /// <summary>Decisions (gates first), asks, reviews and blocked items: what waits on the owner.</summary>
    private FrameworkElement NeedsYou(TodaySnapshot board)
    {
        var column = Ui.Column(10, Ui.Heading("Needs you", board.NeedsYouCount)).Id("needs-you");
        if (!board.Owner)
        {
            column.Children.Add(Ui.Row(8, Ui.Icon(Ui.GlyphLock, 14, Ui.TextSecondary),
                Ui.Caption("Your decisions are hidden: Loom was opened from an agent session.")));
        }
        else if (board.NeedsYouCount == 0)
        {
            column.Children.Add(Ui.Caption("Nothing needs you.").Id("nothing-needs-you"));
        }
        foreach (var decision in board.Decisions.OrderBy(d => d.GateFor is null))
        {
            column.Children.Add(DecisionCard.Build(decision, Model.IsActing, answer => _ = Model.AnswerAsync(decision.Id, answer)));
        }
        foreach (var ask in board.Asks)
        {
            column.Children.Add(Ui.Card(Ui.Column(4,
                Ui.Columns("*, auto", Ui.BodyStrong(ask.FromName ?? ask.Id), Ui.Caption(Ui.Ago(ask.At))),
                Ui.Prose(ask.Text))).Id($"ask-{ask.Id}"));
        }
        foreach (var review in board.Reviews)
        {
            var link = new HyperlinkButton { Content = review.Title ?? review.Url };
            link.Click += (_, _) => Ui.Open(review.Url);
            column.Children.Add(Ui.Card(link));
        }
        foreach (var item in board.Blocked) column.Children.Add(Rows.Agent(item, Shell));
        return column;
    }
}

/// <summary>One decision in full: what it is, the ask, why it matters, its item and session, every field, and one
/// button per answer. A gate's Approve shows Windows Hello with loom's own words before loom records it.</summary>
public static class DecisionCard
{
    public static FrameworkElement Build(OwnerAsk decision, bool disabled, Action<string> answer)
    {
        var header = Ui.Row(8);
        if (decision.GateFor is { } gate) header.Children.Add(Ui.Chip($"{gate.Capitalized()} gate", Ui.CautionSoft));
        header.Children.Add(Ui.Text(decision.What, 15, FontWeights.SemiBold, wrap: true));
        var column = Ui.Column(8, Ui.Columns("*, auto", header, Ui.Caption(Ui.Ago(decision.OpenedAt))), Ui.Prose(decision.Ask));
        if (decision.Context.Situation is { } situation) column.Children.Add(Ui.Prose(situation, Ui.TextSecondary));
        column.Children.Add(Ui.Prose(decision.Unblocks, Ui.TextSecondary));
        if (decision.Work is { } work) column.Children.Add(Ui.Row(6, Ui.Icon(Ui.GlyphAgent, 12, Ui.TextSecondary), Ui.Caption($"{work.Title} · {work.Id}")));
        if (decision.SessionName is { } session) column.Children.Add(Ui.Row(6, Ui.Icon(Ui.GlyphPerson, 12, Ui.TextSecondary), Ui.Caption($"Asked by {session}")));
        foreach (var field in decision.Context.Fields ?? [])
        {
            column.Children.Add(Ui.Columns("140, *", Ui.Caption(field.Name), Ui.Prose(field.Value)));
        }
        if (decision.Context.Diff is { } diff)
        {
            column.Children.Add(Ui.Columns("140, *", Ui.Caption("Before"), Ui.Prose(diff.Before)));
            column.Children.Add(Ui.Columns("140, *", Ui.Caption("After"), Ui.Prose(diff.After)));
        }
        if (decision.Context.Verify is { } verify) column.Children.Add(Ui.Prose(verify, Ui.TextSecondary));
        var answers = decision.Answers;
        for (var index = 0; index < answers.Count; index++)
        {
            var label = answers[index];
            var button = Ui.Button(label, () => answer(label), accent: index == 0).Id($"answer-{decision.Id}-{index}", label);
            button.IsEnabled = !disabled;
            var description = decision.Options.Count > 0 && decision.Context.Descriptions.Count > index
                ? Ui.Prose(decision.Context.Descriptions[index], Ui.TextSecondary)
                : null;
            column.Children.Add(Ui.Row(10, button, description));
        }
        return Ui.Card(column).Id($"decision-{decision.Id}");
    }
}

/// <summary>Rows the boards and Today share, as the Mac app's AgentRow.</summary>
public static class Rows
{
    public static FrameworkElement Section(string title, IReadOnlyCollection<AgentCard> cards, MainWindow shell, string id)
    {
        var column = Ui.Column(2, Ui.Heading(title, cards.Count)).Id(id);
        if (cards.Count == 0) column.Children.Add(Ui.Caption("No items").Margin(8, 0, 0, 0));
        foreach (var card in cards) column.Children.Add(Agent(card, shell));
        return column;
    }

    /// <summary>One item, compactly: title, stage (from facts), PR with its CI, who is on it, and its id.</summary>
    public static FrameworkElement Agent(AgentCard card, MainWindow shell)
    {
        var facts = Ui.Row(12, Ui.Caption(card.Stage.Words()));
        if (card.Pr is { } pr)
        {
            facts.Children.Add(Ui.Text($"#{pr.Number}", 12, null, Ui.CiBrush(pr.State, pr.Ci)).Tip($"PR #{pr.Number}: {pr.State}, CI {pr.Ci}"));
        }
        if (card.On is { } on) facts.Children.Add(Ui.Row(4, Ui.Icon(Ui.GlyphPerson, 11, Ui.TextSecondary), Ui.Caption(on)));
        facts.Children.Add(Ui.Mono(card.Id));
        var selected = shell.Model.Selected is AppModel.Selection.Agent agent && agent.Id == card.Id;
        return Ui.Subtle(Ui.Columns("*, auto", Ui.Text(card.Title), facts),
            () => shell.Open(new AppModel.Selection.Agent(card.Id)), selected).Id($"row-{card.Id}", card.Title);
    }
}
