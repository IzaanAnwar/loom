// The window shell (Mica, tall title bar, sidebar, page card, item panel), adapted from OpenBoard's MainWindow.cs
// (MIT). See THIRD_PARTY_NOTICES.md.
using Loom.Core;
using Microsoft.UI;
using Microsoft.UI.Input;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.System;

namespace Loom.App;

public sealed class MainWindow : Window
{
    public AppModel Model { get; }
    public AppSettings Settings { get; } = new(AppSettings.DefaultPath(Program.Launch));
    private readonly SpaceBackdrop backdrop = new();
    private string? themedSpace = "\0";
    private bool spaceRestored;

    private readonly Grid root = new();
    private readonly Grid titleBar = new() { Height = 48 };
    private readonly NavigationView navigation = new();
    private readonly MenuBar menuBar = new();
    private int menuSpaces = -1;
    private readonly Grid pageGrid = new();
    private readonly ContentControl pageHost = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private readonly ColumnDefinition panelColumn = new() { Width = new GridLength(0) };
    private readonly Border openedBy = new() { Visibility = Visibility.Collapsed, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 8, 0) };
    private readonly InfoBar errorBar = new() { Severity = InfoBarSeverity.Error, IsClosable = true };
    private readonly Dictionary<Destination, Page> pages = [];
    private readonly Dictionary<Destination, NavigationViewItem> items = [];
    private readonly ItemPanel panel;
    private readonly SearchPalette palette;
    private readonly CancellationTokenSource stop = new();
    private bool renderQueued;

    public Destination Showing { get; private set; } = Destination.Today;

    public MainWindow(AppModel model)
    {
        Model = model;
        Title = "Loom";
        ExtendsContentIntoTitleBar = true;
        AppWindow.TitleBar.PreferredHeightOption = TitleBarHeightOption.Tall;
        SystemBackdrop = new MicaBackdrop { Kind = Microsoft.UI.Composition.SystemBackdrops.MicaKind.Base };
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1280, 820));
        AppWindow.SetIcon(System.IO.Path.Combine(AppContext.BaseDirectory, "loom.ico"));

        model.FlightLimit = Settings.Current.FlightLimit;
        model.ShipDays = Settings.Current.ShipDays;
        panel = new ItemPanel(this);
        palette = new SearchPalette(this);
        foreach (var info in Destinations.All) pages[info.Page] = Create(info.Page);

        root.RequestedTheme = Program.Theme;
        BuildLayout();
        Content = root;

        // Windows Hello's dialog for a gate or an owner setting opens in front of this window.
        DesktopCore.SetOwnerWindow((nint)Win32Interop.GetWindowFromWindowId(AppWindow.Id));

        model.Changed += Invalidate;
        root.ActualThemeChanged += (_, _) => { Ui.IsDark = root.ActualTheme == ElementTheme.Dark; RenderNow(); };
        root.Loaded += (_, _) =>
        {
            Ui.IsDark = root.ActualTheme == ElementTheme.Dark;
            Navigate(Destination.Today);
            _ = model.WatchAsync(stop.Token);
        };
        Closed += (_, _) =>
        {
            stop.Cancel();
            DesktopCore.SetOwnerWindow(0);
        };
    }

    private Page Create(Destination page) => page switch
    {
        Destination.Today => new TodayPage(this),
        Destination.Shared => new BoardPage(this, BoardItem.Kinds.Shared),
        Destination.Agent => new BoardPage(this, BoardItem.Kinds.Agent),
        Destination.Overview => new OverviewPage(this),
        Destination.Modules => new GroupPage(this, modules: true),
        Destination.Labels => new GroupPage(this, modules: false),
        Destination.Archive => new ArchivePage(this),
        Destination.Room => new RoomPage(this),
        Destination.Runs => new RunsPage(this),
        Destination.Roadmap => new RoadmapPage(this),
        Destination.Insights => new InsightsPage(this),
        Destination.Releases => new ReleasesPage(this),
        Destination.Reviews => new ReviewsPage(this),
        Destination.Learning => new LearningPage(this),
        Destination.Docs => new DocsPage(this),
        Destination.Feed => new FeedPage(this),
        Destination.Search => new SearchPage(this),
        _ => new SettingsPage(this),
    };

    public T PageOf<T>(Destination page) where T : Page => (T)pages[page];

    private WorkPage? workPage;
    private bool showingWork;

    /// <summary>An item's own page (work.get), over the current page until another page is opened.</summary>
    public void ShowItemPage(string id)
    {
        workPage ??= new WorkPage(this);
        showingWork = true;
        pageHost.Content = workPage.Element;
        workPage.Show(id);
    }

    private void BuildLayout()
    {
        root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(48) });
        root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });

        var search = new Button
        {
            Content = Ui.Row(8, Ui.Icon(Ui.GlyphSearch, 13, Ui.TextSecondary), Ui.Caption("Search or run a command"),
                Ui.Caption("Ctrl+K", Ui.TextTertiary)),
            MinWidth = 320,
            HorizontalContentAlignment = HorizontalAlignment.Left,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
        }.Id("titlebar-search", "Search");
        search.Click += (_, _) => palette.Show();
        var newItem = Ui.IconButton(Ui.GlyphAdd, "New shared item (Ctrl+N)", () => _ = NewItemDialog.ShowAsync(this)).Id("titlebar-new");
        titleBar.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        titleBar.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        titleBar.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        titleBar.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(140) });

        var mark = new Image
        {
            Source = new Microsoft.UI.Xaml.Media.Imaging.BitmapImage(new Uri(System.IO.Path.Combine(AppContext.BaseDirectory, "loom-mark.png"))),
            Width = 16,
            Height = 16,
        };
        titleBar.Children.Add(Ui.Row(10, mark, Ui.Caption("Loom")).Margin(16, 0, 0, 0));
        Grid.SetColumn(search, 1);
        titleBar.Children.Add(search);
        var trailing = Ui.Row(0, openedBy, newItem);
        Grid.SetColumn(trailing, 2);
        titleBar.Children.Add(trailing);
        root.Children.Add(titleBar);
        SetTitleBar(titleBar);
        titleBar.SizeChanged += (_, _) => UpdateTitleBarRegions(search, newItem);

        navigation.PaneDisplayMode = NavigationViewPaneDisplayMode.Left;
        navigation.IsBackButtonVisible = NavigationViewBackButtonVisible.Collapsed;
        navigation.IsPaneToggleButtonVisible = true;
        navigation.OpenPaneLength = 232;
        navigation.Id("sidebar");
        navigation.IsSettingsVisible = true;
        foreach (var info in Destinations.Places)
        {
            var item = new NavigationViewItem
            {
                Content = info.Title,
                Icon = new FontIcon { Glyph = info.Glyph, FontFamily = Ui.Icons },
                Tag = info.Page,
            }.Id($"nav-{info.Slug}", info.Title).Tip($"{info.Title} (Ctrl+{Destinations.Places.ToList().IndexOf(info) + 1})");
            items[info.Page] = item;
            navigation.MenuItems.Add(item);
        }
        navigation.SelectionChanged += (_, e) =>
        {
            if (e.IsSettingsSelected)
            {
                if (Showing != Destination.Settings) Navigate(Destination.Settings);
                return;
            }
            if (e.SelectedItem is NavigationViewItem { Tag: Destination page } && page != Showing) Navigate(page);
        };

        pageGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        pageGrid.ColumnDefinitions.Add(panelColumn);
        pageGrid.Children.Add(pageHost);
        Grid.SetColumn(panel.Element, 1);
        pageGrid.Children.Add(panel.Element);
        errorBar.VerticalAlignment = VerticalAlignment.Bottom;
        errorBar.Margin = new Thickness(12);
        errorBar.Id("error-bar");
        errorBar.Closed += (_, _) => { Model.Error = null; };
        Grid.SetColumnSpan(errorBar, 2);
        pageGrid.Children.Add(errorBar);
        var card = new Border
        {
            Child = pageGrid,
            Background = Ui.Layer,
            BorderBrush = Ui.CardStroke,
            BorderThickness = new Thickness(1, 1, 0, 0),
            CornerRadius = new CornerRadius(8, 0, 0, 0),
        };
        navigation.Content = card;
        Grid.SetRowSpan(backdrop.Element, 2);
        root.Children.Insert(0, backdrop.Element);
        Grid.SetRow(navigation, 1);
        root.Children.Add(navigation);
        Commands.Register(root, this);
        var refresh = new KeyboardAccelerator { Key = VirtualKey.F5 };
        refresh.Invoked += (sender, e) => { e.Handled = true; _ = Model.RefreshAsync(); };
        root.KeyboardAccelerators.Add(refresh);
        root.KeyboardAcceleratorPlacementMode = KeyboardAcceleratorPlacementMode.Hidden;
    }

    private void UpdateTitleBarRegions(FrameworkElement search, FrameworkElement newItem)
    {
        if (root.XamlRoot is null) return;
        var scale = root.XamlRoot.RasterizationScale;
        var source = InputNonClientPointerSource.GetForWindowId(AppWindow.Id);
        Windows.Graphics.RectInt32 Rect(FrameworkElement element)
        {
            var at = element.TransformToVisual(root).TransformPoint(new Windows.Foundation.Point(0, 0));
            return new Windows.Graphics.RectInt32((int)(at.X * scale), (int)(at.Y * scale),
                (int)(element.ActualWidth * scale), (int)(element.ActualHeight * scale));
        }
        source.SetRegionRects(NonClientRegionKind.Passthrough, [Rect(menuBar), Rect(search), Rect(newItem)]);
    }

    public void ShowPalette() => palette.Show();

    /// <summary>Flips card density or the solid/glass card look; both boards redraw.</summary>
    public void ToggleView(bool compact)
    {
        Settings.Save(v => compact ? v with { Compact = !v.Compact } : v with { SolidCards = !v.SolidCards });
        RenderNow();
    }

    public void ToggleSidebar() => navigation.IsPaneOpen = !navigation.IsPaneOpen;

    /// <summary>Switches the board showing between lanes and a list.</summary>
    public void SwitchLayout()
    {
        if (pages[Showing] is BoardPage board) board.SwitchLayout();
    }

    /// <summary>A text box has the keyboard: plain keys such as Escape stay with it.</summary>
    public bool TextHasFocus => root.XamlRoot is { } xamlRoot &&
        FocusManager.GetFocusedElement(xamlRoot) is TextBox or PasswordBox or AutoSuggestBox or RichEditBox;

    public void Navigate(Destination page)
    {
        // An item has no context on another page: moving on closes the panel.
        if (page != Showing) Model.Select(null);
        showingWork = false;
        Showing = page;
        if (items.TryGetValue(page, out var item) && !ReferenceEquals(navigation.SelectedItem, item)) navigation.SelectedItem = item;
        pageHost.Content = pages[page].Element;
        pages[page].Shown();
    }

    /// <summary>Opens an item on its own page (Ctrl+O, a double-click, Open in window).</summary>
    public void OpenWindow(BoardItem item)
    {
        Model.Select(item.Selection);
        ShowItemPage(item.Id);
    }

    /// <summary>Opens an item in the panel, from any page.</summary>
    public void Open(AppModel.Selection selection) => Model.Select(selection);

    /// <summary>The Today item's badge (the needs-you count, or a lock in a window an agent opened) and the title bar's
    /// "Opened by" pill.</summary>
    private void RenderNeedsYou()
    {
        var today = Model.Today;
        if (items.TryGetValue(Destination.Today, out var item))
        {
            item.InfoBadge = today switch
            {
                { Hidden: not null } => new InfoBadge { IconSource = new FontIconSource { Glyph = Ui.GlyphLock, FontFamily = Ui.Icons }, Background = Ui.TextTertiary },
                { NeedsYouCount: > 0 } => new InfoBadge { Value = today.NeedsYouCount, Background = Ui.Badge, Foreground = Ui.OnBadge },
                _ => null,
            };
        }
        if (today?.Hidden is { Reason: "agent_session" } hidden)
        {
            var name = hidden.Session ?? "an agent";
            openedBy.Child = Ui.ToneChip($"Opened by {name}", Ui.Tone.Ask).Tip($"{name} started this copy of Loom from a terminal. Your decisions are hidden here.");
            openedBy.Visibility = Visibility.Visible;
        }
        else
        {
            openedBy.Visibility = Visibility.Collapsed;
        }
    }

    public void ShowError(string message)
    {
        Model.Error = message;
        RenderNow();
    }

    /// <summary>Redraws once per frame however many changes arrive.</summary>
    private void Invalidate()
    {
        if (renderQueued) return;
        renderQueued = true;
        DispatcherQueue.TryEnqueue(() =>
        {
            renderQueued = false;
            RenderNow();
        });
    }

    /// <summary>The space showing sets the window's tint and look; it is remembered for the next start.</summary>
    public void ApplySpaceTheme()
    {
        var key = Model.Filter.SpaceKey;
        var style = key is null || !Settings.Current.SpaceThemes ? null : Settings.Style(key);
        backdrop.Render(style);
        root.RequestedTheme = SpaceBackdrop.Theme(style);
        themedSpace = key;
    }

    public void EditSpaceTheme()
    {
        if (Model.CurrentSpace is { } space) _ = ThemeEditor.ShowAsync(this, space.Key, space.Name);
        else ShowError("Pick a space first: every space shows plain Mica.");
    }

    private void RenderNow()
    {
        if (!spaceRestored && Model.Spaces.Count > 0)
        {
            spaceRestored = true;
            if (Settings.Current.LastSpace is { } last && Model.Spaces.Any(s => s.Key == last)) Model.Filter.SpaceKey = last;
        }
        if (themedSpace != Model.Filter.SpaceKey)
        {
            if (spaceRestored && Settings.Current.LastSpace != Model.Filter.SpaceKey) Settings.Save(v => v with { LastSpace = Model.Filter.SpaceKey });
            ApplySpaceTheme();
        }
        if (menuSpaces != Model.Spaces.Count)
        {
            menuSpaces = Model.Spaces.Count;
            Commands.Fill(menuBar, this);
        }
        if (showingWork) workPage?.Render();
        else pages[Showing].Render();
        panel.Render();
        RenderNeedsYou();
        panelColumn.Width = new GridLength(Model.Selected is null ? 0 : 340);
        errorBar.Message = Model.Error ?? "";
        errorBar.IsOpen = Model.Error is not null && Model.Today is not null;
    }
}
