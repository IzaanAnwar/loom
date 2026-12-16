// Board lanes, cards, filters and drop targets, adapted from OpenBoard's BoardView.cs and ProjectView.cs (MIT). See
// THIRD_PARTY_NOTICES.md.
using System.Globalization;
using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.ApplicationModel.DataTransfer;

namespace Loom.App;

/// <summary>
/// A board of plan lanes (now, next, later) or a list: the shared human board (held on the hub) or the local agent
/// board. Dragging a card changes its order or plan only; its stage comes from facts and shows on the card. Filters
/// (space, stage, assignee, label, module) are shared by both boards, as on the Mac.
/// </summary>
public sealed class BoardPage : Page
{
    private const string DragFormat = "loom-board-item";
    private readonly BoardItem.Kinds kind;
    private readonly Grid root = new();
    private readonly ContentControl body = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly ComboBox space = new() { MinWidth = 160 };
    private readonly Segmented layout = new("layout", ["Board", "List"]);
    private readonly Segmented done = new("agents", ["Active", "Done"]);
    private readonly DropDownButton filters = new() { Content = "Filter" };
    private readonly TextBlock status = Ui.Caption("");
    private bool fillingSpaces;

    public BoardPage(MainWindow shell, BoardItem.Kinds kind) : base(shell)
    {
        this.kind = kind;
        layout.Changed += Render;
        done.Changed += () => Model.ShowAgents(done.Value == "Done" ? AppModel.AgentFilter.Done : AppModel.AgentFilter.Active);
        space.Id("space-picker", "Space");
        space.SelectionChanged += (_, _) =>
        {
            if (fillingSpaces) return;
            Model.ShowSpace((space.SelectedItem as ComboBoxItem)?.Tag as string);
        };
        filters.Id("filter-menu");
        var left = Ui.Row(10, space, layout.Element, filters, kind == BoardItem.Kinds.Agent ? done.Element : null);
        root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        root.Children.Add(Ui.Columns("auto, *", left, status.Align(HorizontalAlignment.Right, VerticalAlignment.Center)).Margin(16, 10, 16, 10));
        Grid.SetRow(body, 1);
        root.Children.Add(body);
        root.Id(kind == BoardItem.Kinds.Shared ? "shared-board" : "agent-board");
    }

    public override FrameworkElement Element => root;

    public void SwitchLayout() => layout.Pick(layout.Value == "Board" ? "List" : "Board");

    private IEnumerable<BoardItem> Source => kind == BoardItem.Kinds.Shared ? Model.SharedItems : Model.AgentItems;

    public override void Shown()
    {
        Render();
        if (kind == BoardItem.Kinds.Shared) _ = Model.ReloadSharedAsync();
    }

    public override void Render()
    {
        FillSpaces();
        FillFilters();
        var all = Source.Where(i => !i.IsArchived).ToList();
        var visible = all.Where(i => Model.Filter.Matches(i, Model.Spaces)).OrderBy(i => i.Rank).ThenBy(i => i.Id, StringComparer.Ordinal).ToList();
        status.Text = kind == BoardItem.Kinds.Shared && Model.SharedError is { } error
            ? error
            : $"{visible.Count} of {all.Count} items";
        filters.Content = Model.Filter.HasFilters ? "Filter (on)" : "Filter";
        if (visible.Count == 0)
        {
            body.Content = kind == BoardItem.Kinds.Shared
                ? Ui.Unavailable(Ui.GlyphBoard, "No shared items", Model.Filter.HasFilters ? "No item matches the filters." : "Nothing is planned here yet.",
                    Ui.Button("New shared item", () => _ = NewItemDialog.ShowAsync(Shell), accent: true)).Id("shared-empty")
                : Ui.Unavailable(Ui.GlyphAgent, Model.AgentsShown == AppModel.AgentFilter.Active ? "No agent work in progress" : "Nothing finished yet", "").Id("agent-empty");
            return;
        }
        if (layout.Value == "List")
        {
            var list = Ui.Column(14);
            foreach (var lane in BoardItem.Lanes)
            {
                var rows = visible.Where(i => i.Lane == lane).ToList();
                var section = Ui.Column(2, Ui.Heading(lane.Capitalized(), rows.Count));
                foreach (var item in rows) section.Children.Add(Row(item));
                list.Children.Add(section.Id($"list-{lane}"));
            }
            list.Padding = new Thickness(16);
            body.Content = Ui.Scroll(list).Id("board-list");
            return;
        }
        var lanes = Ui.Row(12);
        foreach (var lane in BoardItem.Lanes) lanes.Children.Add(Lane(lane, visible.Where(i => i.Lane == lane).ToList()));
        lanes.Padding = new Thickness(16);
        body.Content = Ui.Scroll(lanes, horizontal: true).Id("board");
    }

    private void FillSpaces()
    {
        fillingSpaces = true;
        space.Items.Clear();
        space.Items.Add(new ComboBoxItem { Content = "Every space", Tag = null });
        foreach (var each in Model.Spaces) space.Items.Add(new ComboBoxItem { Content = each.Name, Tag = each.Key });
        space.SelectedIndex = Math.Max(0, Model.Spaces.FindIndex(s => s.Key == Model.Filter.SpaceKey) + 1);
        fillingSpaces = false;
    }

    private void FillFilters()
    {
        var items = Source.Where(i => !i.IsArchived).ToList();
        var menu = new MenuFlyout();
        void Group(string title, IEnumerable<string> values, HashSet<string> chosen, Func<string, string> label, string id)
        {
            var list = values.Distinct().ToList();
            if (list.Count == 0) return;
            menu.Items.Add(new MenuFlyoutItem { Text = title, IsEnabled = false });
            foreach (var value in list)
            {
                var toggle = new ToggleMenuFlyoutItem { Text = label(value), IsChecked = chosen.Contains(value) }.Id($"filter-{id}-{value}");
                toggle.Click += (_, _) =>
                {
                    if (!chosen.Remove(value)) chosen.Add(value);
                    Shell.Model.FiltersChanged();
                };
                menu.Items.Add(toggle);
            }
            menu.Items.Add(new MenuFlyoutSeparator());
        }
        Group("Stage", Stages.Present(items.Select(i => i.Stage)), Model.Filter.Stages, s => s.Words(), "stage");
        Group("Assignee", items.Select(i => i.Assignee).OfType<string>().Order(StringComparer.CurrentCulture), Model.Filter.Assignees, s => s, "assignee");
        Group("Label", items.SelectMany(i => i.Labels).Order(StringComparer.CurrentCulture), Model.Filter.Labels, s => s, "label");
        if (Model.Filter.Module is { } module)
        {
            var name = Model.Shared.FirstOrDefault(c => c.Id == module)?.Title ?? module;
            menu.Items.Add(new MenuFlyoutItem { Text = $"Module: {name}", IsEnabled = false });
        }
        menu.Items.Add(Ui.Item("Clear filters", Model.ClearFilters, null, "filter-clear"));
        filters.Flyout = menu;
    }

    private FrameworkElement Lane(string lane, List<BoardItem> items)
    {
        var open = items.Where(i => !i.IsDone).ToList();
        var shipped = items.Where(i => i.IsDone).ToList();
        var column = Ui.Column(8, Ui.Row(8, Ui.Text(lane.Capitalized(), 14, FontWeights.SemiBold), Ui.Caption(open.Count.ToString(CultureInfo.InvariantCulture), Ui.TextTertiary)));
        foreach (var item in open) column.Children.Add(Card(item));
        if (shipped.Count > 0)
        {
            var rows = Ui.Column(8);
            foreach (var item in shipped) rows.Children.Add(Card(item));
            column.Children.Add(new Expander
            {
                Header = Ui.Caption($"{(lane == "now" ? "Shipped this week" : "Shipped")} · {shipped.Count}"),
                Content = rows,
                HorizontalAlignment = HorizontalAlignment.Stretch,
                HorizontalContentAlignment = HorizontalAlignment.Stretch,
            }.Id($"shipped-{lane}"));
        }
        if (lane == "later" && open.Count > 0) column.Children.Add(Ui.Caption("Later items show no stage until work starts.", Ui.TextTertiary));
        var border = new Border
        {
            Child = Ui.Scroll(column),
            Padding = new Thickness(6),
            Width = 320,
            CornerRadius = new CornerRadius(12),
            Background = Ui.Transparent,
            AllowDrop = true,
        }.Id($"lane-{lane}");
        // A drop on a lane's empty space moves the card to the end of that plan; the stage stays as facts say.
        border.DragOver += (_, e) => { if (e.DataView.Contains(DragFormat)) e.AcceptedOperation = DataPackageOperation.Move; };
        border.Drop += async (_, e) =>
        {
            if (await Dragged(e.DataView) is { } dragged) await Order(dragged, null, lane);
        };
        return border;
    }

    /// <summary>A card's last line: the stage track and word, the PR's fact, then what waits on it or who is on it.</summary>
    private static FrameworkElement Foot(BoardItem item)
    {
        var foot = Ui.Row(6);
        if (item.Ended is { } ended) foot.Children.Add(Ui.Caption(ended.Capitalized(), Ui.TextTertiary));
        else foot.Children.Add(Ui.Row(6, Ui.StageTrack(item.Stage), Ui.Caption(Ui.StageName(item.Stage))));
        if (item.Pr is { } pr)
        {
            foot.Children.Add(Ui.ToneChip(Rows.PrWords(pr), pr.State == "merged" ? Ui.Tone.Merged : pr.Ci switch
            {
                "success" => Ui.Tone.Ok,
                "failure" => Ui.Tone.Bad,
                _ => Ui.Tone.Neutral,
            }));
        }
        if (item.Ask is { } ask) foot.Children.Add(Ui.ToneChip(BoardItem.AskWords(ask), Ui.Tone.Ask));
        else if (item.Health is { } health) foot.Children.Add(Ui.Row(5, Ui.Dot(health.State), Ui.Caption(health.Words, health.State == "working" ? Ui.TextSecondary : Ui.Caution)));
        return foot;
    }

    private bool IsSelected(BoardItem item) => Model.Selected is { } selected && selected == item.Selection;

    /// <summary>A card: id, module and assignee; the title; the stage track, the PR, and what waits on it.</summary>
    private FrameworkElement Card(BoardItem item)
    {
        var module = item.Module is { } parent ? Model.Shared.FirstOrDefault(c => c.Id == parent)?.Title : item.Labels.FirstOrDefault();
        var meta = Ui.Columns("auto, auto, *, auto",
            Ui.Mono(item.ShortId, Ui.TextTertiary),
            module is null ? null : Ui.Caption(module, Ui.TextTertiary),
            new Grid(),
            item.Kind == BoardItem.Kinds.Shared ? (item.Assignee is { } who ? Ui.Avatar(who) : Ui.Caption("–", Ui.TextTertiary).Tip("No one yet")) : null);
        var column = Ui.Column(Shell.Settings.Current.Compact ? 4 : 7, meta, Ui.Text(item.Title, 14, FontWeights.SemiBold, item.IsDone ? Ui.TextSecondary : Ui.TextPrimary, wrap: true));
        if (item.Lane != "later" || item.Stage != "planned" || item.Ask is not null) column.Children.Add(Foot(item));
        var button = Ui.Subtle(column, () => Shell.Open(item.Selection), IsSelected(item));
        var view = Shell.Settings.Current;
        button.Background = view.SolidCards ? Ui.CardBackground : Ui.Transparent;
        button.BorderBrush = IsSelected(item) ? Ui.Accent : Ui.CardStroke;
        button.BorderThickness = new Thickness(IsSelected(item) ? 2 : 1);
        button.CornerRadius = new CornerRadius(10);
        button.Padding = view.Compact ? new Thickness(12, 6, 12, 6) : new Thickness(12, 10, 12, 10);
        button.DoubleTapped += (_, _) => Shell.OpenWindow(item);
        Draggable(button, item);
        return button.Id($"card-{item.Id}", item.Title);
    }

    private FrameworkElement Row(BoardItem item)
    {
        FrameworkElement who = item.Assignee is { } assignee ? Ui.Row(6, Ui.Avatar(assignee), Ui.Caption(assignee))
            : item.Health is { } health ? Ui.Row(6, Ui.Dot(health.State), Ui.Caption(health.Session)) : (FrameworkElement)Ui.Caption("No one", Ui.TextTertiary);
        var title = Ui.Row(8, Ui.Mono(item.ShortId, Ui.TextTertiary), Ui.Text(item.Title), item.Ask is { } ask ? Ui.ToneChip(BoardItem.AskWords(ask), Ui.Tone.Ask) : null);
        var pr = item.Pr is { } p ? (FrameworkElement)Ui.ToneChip(Rows.PrWords(p), p.State == "merged" ? Ui.Tone.Merged : Ui.Tone.Neutral) : Ui.Caption("None yet", Ui.TextTertiary);
        var stage = Ui.Row(6, Ui.StageTrack(item.Stage, 56), Ui.Caption(item.Ended?.Capitalized() ?? Ui.StageName(item.Stage)));
        var button = Ui.Subtle(Ui.Columns("*, 150, 120, 130, 60", title, stage, who, pr, Ui.Caption(item.Lane.Capitalized())),
            () => Shell.Open(item.Selection), IsSelected(item));
        Draggable(button, item);
        return button.Id($"card-{item.Id}", item.Title);
    }

    private void Draggable(Button button, BoardItem item)
    {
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
            if (await Dragged(e.DataView) is { } dragged && dragged != item.Id) await Order(dragged, item.Id, item.Lane);
        };
        button.ContextFlyout = ItemMenu.For(Shell, item);
    }

    private Task Order(string id, string? before, string lane) =>
        kind == BoardItem.Kinds.Shared ? Model.OrderAsync(id, before, lane) : Model.OrderAgentAsync(id, before, lane);

    private static async Task<string?> Dragged(DataPackageView data) =>
        data.Contains(DragFormat) ? await data.GetDataAsync(DragFormat) as string : null;

    public static void Copy(string text)
    {
        var package = new DataPackage();
        package.SetText(text);
        Clipboard.SetContent(package);
    }
}

/// <summary>The Item menu, on a card's right click and in the menu bar: plan, rename, copy, archive.</summary>
public static class ItemMenu
{
    public static MenuFlyout For(MainWindow shell, BoardItem item)
    {
        var menu = new MenuFlyout();
        foreach (var lane in BoardItem.Lanes)
        {
            menu.Items.Add(Ui.Item($"Plan for {lane.Capitalized()}", () => _ = shell.Model.PlanAsync(item, lane), null, $"plan-{lane}-{item.Id}"));
        }
        menu.Items.Add(new MenuFlyoutSeparator());
        menu.Items.Add(Ui.Item("Rename…", () => _ = Rename(shell, item), "", $"rename-{item.Id}"));
        var shared = item.Kind == BoardItem.Kinds.Shared;
        var link = shell.Model.Shared.FirstOrDefault(c => c.Id == item.Id)?.Link;
        menu.Items.Add(Ui.Item(shared ? "Copy link" : "Copy ID", () => BoardPage.Copy(shared && link is not null ? link : item.Id), Ui.GlyphLink, $"copy-{item.Id}"));
        if (shared)
        {
            menu.Items.Add(Ui.Item(item.IsArchived ? "Restore" : "Archive", () => _ = shell.Model.ArchiveAsync(item.Id, !item.IsArchived), "", $"archive-{item.Id}"));
        }
        return menu;
    }

    public static async Task Rename(MainWindow shell, BoardItem item)
    {
        if (shell.Content.XamlRoot is null) return;
        var title = new TextBox { Text = item.Title, Header = "Title" }.Id("rename-title");
        var dialog = new ContentDialog
        {
            XamlRoot = shell.Content.XamlRoot,
            Title = "Rename",
            Content = title,
            PrimaryButtonText = "Rename",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
        }.Id("rename-sheet");
        if (await dialog.ShowAsync() != ContentDialogResult.Primary || title.Text.Trim().Length == 0) return;
        if (item.Kind == BoardItem.Kinds.Shared) await shell.Model.EditSharedAsync(item.Id, new Dictionary<string, object?> { ["title"] = title.Text.Trim() });
        else await shell.Model.RenameAgentAsync(item.Id, title.Text);
    }
}

/// <summary>Modules (items grouped under their parent) or labels, each with how far it has come; a click filters the
/// shared board to it.</summary>
public sealed class GroupPage(MainWindow shell, bool modules) : Page(shell)
{
    private readonly ContentControl host = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };

    public override FrameworkElement Element => host;

    public override void Render()
    {
        var items = Model.SharedItems.Concat(Model.AgentItems).Where(i => Model.Filter.InSpace(i, Model.Spaces)).ToList();
        var groups = modules
            ? GroupProgress.Modules(items, id => Model.Shared.FirstOrDefault(c => c.Id == id)?.Title ?? Model.Agents.FirstOrDefault(a => a.Id == id)?.Title)
            : GroupProgress.Labels(items);
        var column = Ui.Column(8, Ui.Title(modules ? "Modules" : "Labels"));
        if (groups.Count == 0) column.Children.Add(Ui.Caption(modules ? "No item has parts yet." : "No item has labels yet."));
        foreach (var group in groups)
        {
            var bar = new ProgressBar { Maximum = Math.Max(1, group.Total), Value = group.Done, Width = 160 };
            var row = Ui.Subtle(Ui.Columns("*, auto, auto", Ui.Text(group.Title), Ui.Caption($"{group.Done} of {group.Total} done"), bar), () =>
            {
                Model.Filter.Clear();
                if (modules) Model.Filter.Module = group.Key;
                else Model.Filter.Labels.Add(group.Key);
                Shell.Navigate(Destination.Shared);
            });
            column.Children.Add(row.Id($"group-{group.Key}", group.Title));
        }
        column.Padding = new Thickness(24, 20, 24, 24);
        host.Content = Ui.Scroll(column).Id(modules ? "modules-page" : "labels-page");
    }
}

/// <summary>Archived shared items, each with Restore. Archiving keeps the item's stage and plan.</summary>
public sealed class ArchivePage(MainWindow shell) : Page(shell)
{
    private readonly ContentControl host = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };

    public override FrameworkElement Element => host;

    public override void Shown()
    {
        Render();
        _ = Model.ReloadSharedAsync();
    }

    public override void Render()
    {
        var archived = Model.SharedItems.Where(i => i.IsArchived).ToList();
        var column = Ui.Column(6, Ui.Title("Archive"), Ui.Heading("Archived shared items", archived.Count));
        if (archived.Count == 0) column.Children.Add(Ui.Caption("Nothing is archived."));
        foreach (var item in archived)
        {
            column.Children.Add(Ui.Columns("*, auto, auto", Ui.Text(item.Title), Ui.Caption(item.Stage.Words()),
                Ui.Button("Restore", () => _ = Model.ArchiveAsync(item.Id, false)).Id($"restore-{item.Id}")).Margin(8, 4, 8, 4));
        }
        column.Padding = new Thickness(24, 20, 24, 24);
        host.Content = Ui.Scroll(column).Id("archive-page");
    }
}
