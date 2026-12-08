// Board lanes and drop targets, adapted from OpenBoard's BoardView.cs (MIT). See THIRD_PARTY_NOTICES.md.
using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.ApplicationModel.DataTransfer;

namespace Loom.App;

/// <summary>The shared human board, held on the hub: kanban by stage (from facts) or a list, per plan (now, next,
/// later). Dragging a card changes its order or plan only, never its stage.</summary>
public sealed class SharedBoardPage : Page
{
    private const string DragFormat = "loom-shared-id";
    private readonly Grid root = new();
    private readonly ContentControl body = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly Segmented horizon = new("plan", ["Now", "Next", "Later"]);
    private readonly Segmented layout = new("layout", ["Board", "List"]);
    private readonly TextBlock error = Ui.Caption("");

    public SharedBoardPage(MainWindow shell) : base(shell)
    {
        horizon.Changed += Render;
        layout.Changed += Render;
        var bar = Ui.Columns("auto, *, auto", horizon.Element, error.Margin(12, 0, 0, 0), layout.Element).Margin(16, 10, 16, 10);
        root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        root.Children.Add(bar);
        Grid.SetRow(body, 1);
        root.Children.Add(body);
        root.Id("shared-board");
    }

    public override FrameworkElement Element => root;

    private string Horizon => horizon.Value.ToLowerInvariant();

    public override void Shown()
    {
        Render();
        _ = Model.ReloadSharedAsync();
    }

    public override void Render()
    {
        error.Text = Model.SharedError ?? "";
        var visible = Model.Shared.Where(card => card.Horizon == Horizon && card.ArchivedAt is null)
            .OrderBy(card => card.Rank).ThenBy(card => card.Id, StringComparer.Ordinal).ToList();
        if (visible.Count == 0)
        {
            body.Content = Ui.Unavailable(Ui.GlyphBoard, "No shared items", $"Nothing is planned for {Horizon} yet.",
                Ui.Button("New shared item", () => _ = NewItemDialog.ShowAsync(Shell), accent: true)).Id("shared-empty");
            return;
        }
        if (layout.Value == "List")
        {
            var list = Ui.Column(4);
            foreach (var card in visible) list.Children.Add(Card(card, showStage: true));
            list.Padding = new Thickness(16);
            body.Content = Ui.Scroll(list).Id("shared-list");
            return;
        }
        var lanes = Ui.Row(12);
        foreach (var stage in Stages.Order)
        {
            lanes.Children.Add(Lane(stage.Words().Capitalized(), visible.Where(c => c.IsOpen && c.Stage == stage).ToList(), stage));
        }
        var closed = visible.Where(c => !c.IsOpen).ToList();
        if (closed.Count > 0) lanes.Children.Add(Lane("Closed", closed, "closed"));
        lanes.Padding = new Thickness(16);
        body.Content = Ui.Scroll(lanes, horizontal: true).Id("board");
    }

    private FrameworkElement Lane(string title, List<SharedCard> cards, string id)
    {
        var column = Ui.Column(6, Ui.Row(6, Ui.Text(title, 13, FontWeights.SemiBold), Ui.Caption(cards.Count.ToString(System.Globalization.CultureInfo.InvariantCulture))));
        foreach (var card in cards) column.Children.Add(Card(card, showStage: false));
        var lane = new Border
        {
            Child = Ui.Scroll(column),
            Padding = new Thickness(10),
            Width = 220,
            CornerRadius = new CornerRadius(10),
            Background = Ui.SubtleFill,
            AllowDrop = true,
        }.Id($"lane-{id}");
        // A drop on a lane's empty space moves the card to the end of this plan; the stage stays as facts say.
        lane.DragOver += (_, e) => { if (e.DataView.Contains(DragFormat)) e.AcceptedOperation = DataPackageOperation.Move; };
        lane.Drop += async (_, e) =>
        {
            if (await Dragged(e.DataView) is { } dragged) await Model.OrderAsync(dragged, null, Horizon);
        };
        return lane;
    }

    private FrameworkElement Card(SharedCard item, bool showStage)
    {
        var facts = Ui.Row(6);
        if (item.Ended is { } ended) facts.Children.Add(Ui.Text(ended.Capitalized(), 11, FontWeights.SemiBold, Ui.TextSecondary));
        else if (showStage) facts.Children.Add(Ui.Caption(item.Stage.Words()));
        if (item.Assignee is { } assignee) facts.Children.Add(Ui.Caption(assignee));
        if (item.Parts.Count > 0) facts.Children.Add(Ui.Caption($"{item.Parts.Count} agent parts"));
        var selected = Model.Selected is AppModel.Selection.Shared shared && shared.Id == item.Id;
        var button = Ui.Subtle(Ui.Column(4, Ui.Text(item.Title, 14, FontWeights.Medium, wrap: true), facts),
            () => Shell.Open(new AppModel.Selection.Shared(item.Id)), selected);
        button.Background = selected ? Ui.AccentSoft : Ui.CardBackground;
        button.CanDrag = true;
        button.AllowDrop = true;
        button.DragStarting += (_, e) =>
        {
            e.Data.SetData(DragFormat, item.Id);
            e.Data.RequestedOperation = DataPackageOperation.Move;
        };
        button.DragOver += (_, e) => { if (e.DataView.Contains(DragFormat)) e.AcceptedOperation = DataPackageOperation.Move; };
        button.Drop += async (_, e) =>
        {
            e.Handled = true;
            if (await Dragged(e.DataView) is { } dragged && dragged != item.Id) await Model.OrderAsync(dragged, item.Id, item.Horizon);
        };
        button.ContextFlyout = Ui.Menu(
            Ui.Item("Copy link", () => Copy(item.Link), Ui.GlyphLink, $"copy-link-{item.Id}"),
            Ui.Item("Plan for now", () => _ = Model.OrderAsync(item.Id, null, "now")),
            Ui.Item("Plan for next", () => _ = Model.OrderAsync(item.Id, null, "next")),
            Ui.Item("Plan for later", () => _ = Model.OrderAsync(item.Id, null, "later")));
        return button.Id($"card-{item.Id}", item.Title);
    }

    private static async Task<string?> Dragged(DataPackageView data) =>
        data.Contains(DragFormat) ? await data.GetDataAsync(DragFormat) as string : null;

    public static void Copy(string text)
    {
        var package = new DataPackage();
        package.SetText(text);
        Clipboard.SetContent(package);
    }
}

/// <summary>The local agent board: agents' own items, grouped by stage (from facts); Done shows the finished ones.</summary>
public sealed class AgentBoardPage : Page
{
    private readonly Grid root = new();
    private readonly ContentControl body = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly Segmented filter = new("agents", ["Active", "Done"]);
    private readonly TextBlock count = Ui.Caption("");

    public AgentBoardPage(MainWindow shell) : base(shell)
    {
        filter.Changed += () => Model.ShowAgents(filter.Value == "Done" ? AppModel.AgentFilter.Done : AppModel.AgentFilter.Active);
        root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        root.Children.Add(Ui.Columns("auto, *, auto", filter.Element, new Grid(), count).Margin(16, 10, 16, 10));
        Grid.SetRow(body, 1);
        root.Children.Add(body);
        root.Id("agent-board");
    }

    public override FrameworkElement Element => root;

    public override void Render()
    {
        var cards = Model.Agents;
        count.Text = $"{cards.Count} items";
        if (cards.Count == 0)
        {
            body.Content = Ui.Unavailable(Ui.GlyphAgent,
                Model.AgentsShown == AppModel.AgentFilter.Active ? "No agent work in progress" : "Nothing finished yet", "");
            return;
        }
        var column = Ui.Column(18);
        foreach (var stage in Stages.Present(cards.Select(c => c.Stage)))
        {
            column.Children.Add(Rows.Section(stage.Words().Capitalized(), cards.Where(c => c.Stage == stage).ToList(), Shell, $"stage-{stage}"));
        }
        column.Padding = new Thickness(16);
        body.Content = Ui.Scroll(column);
    }
}

/// <summary>A segmented choice (Windows has none built in): toggle buttons where exactly one is on.</summary>
public sealed class Segmented
{
    private readonly List<Microsoft.UI.Xaml.Controls.Primitives.ToggleButton> buttons = [];

    public Segmented(string id, IReadOnlyList<string> labels)
    {
        var row = Ui.Row(0);
        foreach (var label in labels)
        {
            var button = new Microsoft.UI.Xaml.Controls.Primitives.ToggleButton
            {
                Content = label,
                MinWidth = 64,
                IsChecked = buttons.Count == 0,
            }.Id($"{id}-{label.ToLowerInvariant()}", label);
            button.Click += (_, _) => Pick(label);
            buttons.Add(button);
            row.Children.Add(button);
        }
        Value = labels[0];
        this.row = row;
    }

    private readonly StackPanel row;

    /// <summary>The buttons, taken out of wherever a page drew them last, so a redrawn page can place them again.</summary>
    public FrameworkElement Element
    {
        get
        {
            if (row.Parent is Panel panel) panel.Children.Remove(row);
            return row;
        }
    }
    public string Value { get; private set; }
    public event Action? Changed;

    public void Pick(string label)
    {
        foreach (var button in buttons) button.IsChecked = (string)button.Content == label;
        if (Value == label) return;
        Value = label;
        Changed?.Invoke();
    }
}
