// Settings tabs, adapted from OpenBoard's SettingsWindow.cs (MIT). See THIRD_PARTY_NOTICES.md.
using System.Text.Json;
using Loom.Core;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>General (loom's runtime settings; an owner setting shows Windows Hello with the exact key = value first),
/// GitHub (Connect GitHub by device code, then pick repositories), Updates and About.</summary>
public sealed class SettingsPage : Page
{
    private readonly Grid root = new();
    private readonly Segmented tab = new("settings-tab", ["General", "GitHub", "Updates", "About"]);
    private readonly ContentControl body = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox key = new() { Header = "Setting", PlaceholderText = "room.window" };
    private readonly TextBox value = new() { Header = "Value", PlaceholderText = "24h" };
    private readonly TextBlock feedback = Ui.Prose("", Ui.TextSecondary);
    private readonly GitHubSettings github;
    private readonly Updates updates;
    private List<JsonElement> settings = [];

    public SettingsPage(MainWindow shell) : base(shell)
    {
        github = new GitHubSettings(shell);
        updates = new Updates(shell);
        key.Id("setting-key");
        value.Id("setting-value");
        tab.Changed += Shown;
        root.Children.Add(Ui.Rows("auto, auto, *", Ui.Title("Settings").Margin(24, 20, 24, 8), tab.Element.Margin(24, 0, 24, 12), Ui.Scroll(body)));
        root.Id("settings-page");
    }

    public override FrameworkElement Element => root;

    public override void Shown()
    {
        switch (tab.Value)
        {
            case "General":
                _ = LoadSettingsAsync();
                break;
            case "GitHub":
                body.Content = github.Element;
                _ = github.LoadAsync();
                break;
            case "Updates":
                body.Content = updates.Element;
                break;
            default:
                body.Content = About();
                break;
        }
        Render();
    }

    public override void Render()
    {
        if (tab.Value == "GitHub") github.Render();
    }

    private async Task LoadSettingsAsync()
    {
        try
        {
            settings = (await Model.CallAsync("settings.list")).List().ToList();
        }
        catch (LoomException error)
        {
            feedback.Text = error.Message;
        }
        DrawGeneral();
    }

    private void DrawGeneral()
    {
        foreach (var box in new FrameworkElement[] { key, value, feedback }) if (box.Parent is Panel panel) panel.Children.Remove(box);
        var apply = Ui.Button("Apply", () => _ = ApplyAsync(), accent: true).Id("setting-apply");
        var column = Ui.Column(12, Today(), Advanced(), Ui.Heading("Loom settings"),
            Ui.Caption("Owner settings ask Windows Hello first, showing loom's words for the exact change."),
            Ui.Columns("*, *, auto", key, value, apply.Align(HorizontalAlignment.Left, VerticalAlignment.Bottom)), feedback);
        column.Children.Add(Ui.Heading("Runtime settings", settings.Count));
        foreach (var setting in settings)
        {
            var name = setting.Str("key") ?? "";
            var row = Ui.Subtle(Ui.Column(2,
                Ui.Columns("*, auto", Ui.Text(name, 14, FontWeights.SemiBold), Ui.Mono(setting.Str("value") ?? "", Ui.TextPrimary)),
                Ui.Prose(setting.Str("about") ?? "", Ui.TextSecondary, 12),
                Ui.Caption(setting.Str("from") == "set" ? $"set by {setting.Str("set_by")} · default {setting.Str("default")}" : "default")),
                () => { key.Text = name; value.Text = setting.Str("value") ?? ""; });
            column.Children.Add(row.Id($"setting-{name}"));
        }
        column.Padding = new Thickness(24, 0, 24, 24);
        body.Content = column;
    }

    /// <summary>Today's limit: Building plus In review per person, and how long merged work may wait to ship.</summary>
    private FrameworkElement Today()
    {
        var view = Shell.Settings.Current;
        var limit = new NumberBox { Header = "Warn past this many building and in review per person", Value = view.FlightLimit, Minimum = 1, Maximum = 20, SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Inline }.Id("setting-flight-limit");
        var days = new NumberBox { Header = "Nudge when merged work waits more than this many days", Value = view.ShipDays, Minimum = 1, Maximum = 30, SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Inline }.Id("setting-ship-days");
        void Save()
        {
            var flight = (int)Math.Clamp(double.IsNaN(limit.Value) ? 4 : limit.Value, 1, 20);
            var ship = (int)Math.Clamp(double.IsNaN(days.Value) ? 2 : days.Value, 1, 30);
            Shell.Settings.Save(v => v with { FlightLimit = flight, ShipDays = ship });
            Model.FlightLimit = flight;
            Model.ShipDays = ship;
            _ = Model.RefreshAsync();
        }
        limit.ValueChanged += (_, _) => Save();
        days.ValueChanged += (_, _) => Save();
        return Ui.Column(8, Ui.Heading("Today"), limit, days, Ui.Caption("Merged work never counts against the limit; it gets its own nudge."));
    }

    /// <summary>openboard's customisation, off by default: repo themes over Mica, and the card look.</summary>
    private FrameworkElement Advanced()
    {
        var view = Shell.Settings.Current;
        var themes = new ToggleSwitch { Header = "Tint the window with the repo’s theme", IsOn = view.SpaceThemes }.Id("setting-space-themes");
        themes.Toggled += (_, _) =>
        {
            Shell.Settings.Save(v => v with { SpaceThemes = themes.IsOn });
            Shell.ApplySpaceTheme();
        };
        var edit = Ui.Button("Edit the repo’s theme…", Shell.EditSpaceTheme).Id("setting-edit-theme");
        var solid = new ToggleSwitch { Header = "Solid cards", IsOn = view.SolidCards }.Id("setting-solid-cards");
        solid.Toggled += (_, _) => Shell.ToggleView(compact: false);
        var compact = new ToggleSwitch { Header = "Compact cards", IsOn = view.Compact }.Id("setting-compact");
        compact.Toggled += (_, _) => Shell.ToggleView(compact: true);
        return Ui.Column(8, Ui.Heading("Advanced"), themes, edit, solid, compact);
    }

    private async Task ApplyAsync()
    {
        if (key.Text.Trim().Length == 0) return;
        feedback.Text = await Model.SetSettingAsync(key.Text.Trim(), value.Text.Trim());
        await LoadSettingsAsync();
    }

    private FrameworkElement About()
    {
        var paths = Model.Core.Paths;
        var column = Ui.Column(10,
            Ui.Columns("140, *", Ui.Caption("Version"), Ui.Text(updates.Current)),
            Ui.Columns("140, *", Ui.Caption("Database"), Ui.Prose(paths.Str("database") ?? "")),
            Ui.Columns("140, *", Ui.Caption("Config"), Ui.Prose(paths.Str("config") ?? "loom's built-in defaults")),
            Ui.Columns("140, *", Ui.Caption("Opened with"), Ui.Prose(paths.Bool("pinned") ? "--db (a pinned database: nothing else is read)" : "your loom setup")),
            Ui.Prose("Loom adapts parts of OpenBoard (MIT); see THIRD_PARTY_NOTICES.md beside the app.", Ui.TextSecondary, 12));
        column.Padding = new Thickness(24, 0, 24, 24);
        return column.Id("settings-about");
    }
}

/// <summary>Connect GitHub (device flow: a code to enter on GitHub, polled until signed in) and the repository
/// picker that adds repositories to loom's config, as the Mac app's GitHubSettingsView.</summary>
public sealed class GitHubSettings(MainWindow shell)
{
    private readonly StackPanel root = new() { Spacing = 12, Padding = new Thickness(24, 0, 24, 24) };
    private readonly TextBox filter = new() { PlaceholderText = "owner/name" };
    private readonly HashSet<string> picked = [];
    private GithubStatus? status;
    private GithubSignIn? signIn;
    private List<GithubRepo> repos = [];
    private string? message;
    private bool busy;
    private CancellationTokenSource? waiting;

    public FrameworkElement Element => root.Id("github-settings");

    private AppModel Model => shell.Model;

    public async Task LoadAsync()
    {
        filter.Id("github-filter");
        filter.TextChanged -= OnFilter;
        filter.TextChanged += OnFilter;
        try
        {
            status = await Model.CallAsync<GithubStatus>("github.status");
            if (status.Connected) repos = await Model.CallAsync<List<GithubRepo>>("github.repos");
        }
        catch (LoomException error)
        {
            message = error.Message;
        }
        Render();
    }

    private void OnFilter(object sender, TextChangedEventArgs e) => Render();

    public void Render()
    {
        if (filter.Parent is Panel panel) panel.Children.Remove(filter);
        root.Children.Clear();
        root.Children.Add(Ui.Heading("Account"));
        if (status is null)
        {
            root.Children.Add(new ProgressRing { IsActive = true, Width = 20, Height = 20 }.Align(HorizontalAlignment.Left));
        }
        else if (status.Via == "api")
        {
            root.Children.Add(Ui.Text($"Signed in as {status.Login} on {status.Host}").Id("github-signed-in"));
            if (status.Error is { } error) root.Children.Add(Ui.Prose(error, Ui.Critical));
            root.Children.Add(Enabled(Ui.Button("Disconnect GitHub", () => _ = DisconnectAsync()).Id("github-disconnect")));
        }
        else
        {
            root.Children.Add(Ui.Prose(status.Via == "gh"
                ? $"Using the gh CLI as {status.Login}. Connect GitHub so Loom syncs on its own, without the gh CLI."
                : $"Loom is not connected to {status.Host}.").Id("github-state"));
            if (status.Error is { } error) root.Children.Add(Ui.Prose(error, Ui.TextSecondary, 12));
            var connect = Enabled(Ui.Button("Connect GitHub…", () => _ = ConnectAsync(), accent: true).Id("github-connect"));
            connect.IsEnabled &= signIn is null && status.ClientIdSet;
            root.Children.Add(connect);
            if (!status.ClientIdSet)
            {
                root.Children.Add(Ui.Prose("Set your GitHub OAuth app's client id first: run loom config set gh.client_id <id>.", Ui.TextSecondary, 12));
            }
        }
        if (signIn is { } code)
        {
            root.Children.Add(Ui.Heading("Sign in on GitHub"));
            root.Children.Add(Ui.Text("Enter this code on the page that opened:"));
            var shown = Ui.Text(code.UserCode, 28, FontWeights.SemiBold).Id("github-code");
            shown.FontFamily = Ui.MonoFont;
            shown.IsTextSelectionEnabled = true;
            root.Children.Add(shown);
            root.Children.Add(Ui.Row(8,
                Ui.Button("Copy code", () => BoardPage.Copy(code.UserCode)),
                Ui.Button("Open GitHub", () => Ui.Open(code.VerificationUri)),
                new ProgressRing { IsActive = true, Width = 16, Height = 16 },
                Ui.Button("Cancel", CancelSignIn).Id("github-cancel")));
        }
        if (status?.Connected == true)
        {
            root.Children.Add(Ui.Heading("Repositories", repos.Count));
            root.Children.Add(filter);
            if (repos.Count == 0) root.Children.Add(Ui.Caption("No repositories yet."));
            var text = filter.Text.Trim();
            foreach (var repo in repos.Where(r => text.Length == 0 || r.FullName.Contains(text, StringComparison.CurrentCultureIgnoreCase)).Take(200))
            {
                var box = new CheckBox
                {
                    Content = Ui.Row(8, Ui.Text(repo.FullName), repo.Private ? Ui.Icon(Ui.GlyphLock, 12, Ui.TextSecondary) : null,
                        repo.Archived ? Ui.Caption("Archived") : null, repo.Key is { } key ? Ui.Mono(key) : null),
                    IsChecked = repo.Key is not null || picked.Contains(repo.FullName),
                    IsEnabled = repo.Key is null,
                }.Id($"repo-{repo.FullName}", repo.FullName);
                box.Checked += (_, _) => picked.Add(repo.FullName);
                box.Unchecked += (_, _) => picked.Remove(repo.FullName);
                root.Children.Add(box);
            }
            root.Children.Add(Enabled(Ui.Button("Add the picked repositories", () => _ = AddAsync(), accent: true).Id("github-add")));
        }
        if (message is { } note) root.Children.Add(Ui.Prose(note, Ui.TextSecondary).Id("github-message"));
    }

    private Button Enabled(Button button)
    {
        button.IsEnabled = !busy;
        return button;
    }

    private async Task ConnectAsync()
    {
        if (busy) return;
        busy = true;
        message = null;
        try
        {
            var code = await Model.CallAsync<GithubSignIn>("github.connect.start");
            signIn = code;
            Ui.Open(code.VerificationUri);
            waiting?.Cancel();
            waiting = new CancellationTokenSource();
            _ = WaitAsync(Math.Max(1, code.Interval), waiting.Token);
        }
        catch (LoomException error)
        {
            message = error.Message;
        }
        finally
        {
            busy = false;
            Render();
        }
    }

    private async Task WaitAsync(long seconds, CancellationToken cancel)
    {
        var interval = seconds;
        while (!cancel.IsCancellationRequested && signIn is not null)
        {
            try
            {
                await Task.Delay(TimeSpan.FromSeconds(interval), cancel);
                var poll = await Model.CallAsync<GithubPoll>("github.connect.poll");
                if (poll.State == "connected")
                {
                    signIn = null;
                    message = poll.Login is { } login ? $"Signed in as {login}." : null;
                    await LoadAsync();
                    return;
                }
                interval = Math.Max(1, poll.Interval);
            }
            catch (OperationCanceledException)
            {
                return;
            }
            catch (LoomException error)
            {
                signIn = null;
                message = error.Message;
                Render();
                return;
            }
        }
    }

    private void CancelSignIn()
    {
        waiting?.Cancel();
        signIn = null;
        Render();
    }

    private async Task DisconnectAsync()
    {
        busy = true;
        try
        {
            await Model.CallAsync("github.disconnect");
            repos = [];
            picked.Clear();
        }
        catch (LoomException error)
        {
            message = error.Message;
        }
        busy = false;
        await LoadAsync();
    }

    private async Task AddAsync()
    {
        if (picked.Count == 0 || busy) return;
        busy = true;
        try
        {
            var result = await Model.CallAsync<PickResult>("github.repos.pick", new RepoPick(picked.Order(StringComparer.Ordinal).ToList()));
            picked.Clear();
            message = result.Added.Count == 0
                ? "Those repositories were already added."
                : $"Added {string.Join(", ", result.Added.Select(a => a.Repo))}.";
        }
        catch (LoomException error)
        {
            message = error.Message;
        }
        busy = false;
        await LoadAsync();
    }
}

/// <summary>The app checks GitHub releases for a newer build of itself and installs it on the owner's click.</summary>
public sealed class Updates
{
    private readonly MainWindow shell;
    private readonly Updater updater = Updater.ForThisBuild();
    private readonly StackPanel root = new() { Spacing = 12, Padding = new Thickness(24, 0, 24, 24) };
    private Updater.Offer? offer;
    private bool installing;
    private string? note;

    public Updates(MainWindow shell)
    {
        this.shell = shell;
        root.Id("settings-updates");
        Draw();
        if (updater.Enabled && !Program.Launch.Pinned) _ = CheckAsync();
    }

    public FrameworkElement Element => root;

    public string Current => updater.Current.ToString(3);

    private void Draw()
    {
        root.Children.Clear();
        root.Children.Add(Ui.Columns("140, *", Ui.Caption("This build"), Ui.Text(Current).Id("update-current")));
        if (!updater.Enabled)
        {
            root.Children.Add(Ui.Prose("This build was made without a release source or release key, so it does not look for updates.", Ui.TextSecondary));
            return;
        }
        if (Program.Launch.Pinned)
        {
            root.Children.Add(Ui.Prose("Opened with --db, so updates are off for this run.", Ui.TextSecondary));
            return;
        }
        if (Program.Installed is null)
        {
            root.Children.Add(Ui.Prose("This copy of Loom runs on its own, not from its installed folder, so it does not update itself.", Ui.TextSecondary));
            return;
        }
        if (!Program.Updatable)
        {
            root.Children.Add(Ui.Prose("Loom is installed in a folder it can’t write, so it does not update itself.", Ui.TextSecondary));
            return;
        }
        if (installing)
        {
            if (note is { } progress) root.Children.Add(Ui.Prose(progress, Ui.TextSecondary).Id("update-note"));
            return;
        }
        root.Children.Add(Ui.Button("Check for updates", () => _ = CheckAsync()).Id("update-check"));
        if (offer is { } found)
        {
            root.Children.Add(Ui.BodyStrong($"Loom {found.Version.ToString(3)} is available."));
            if (found.Notes.Length > 0) root.Children.Add(Ui.Prose(found.Notes, Ui.TextSecondary, 12));
            root.Children.Add(Ui.Button("Install and restart", () => _ = InstallAsync(found), accent: true).Id("update-install"));
            root.Children.Add(Ui.Prose("This build is not code-signed yet: Windows may ask once before it runs (More info, Run anyway).", Ui.TextSecondary, 12));
        }
        if (note is { } text) root.Children.Add(Ui.Prose(text, Ui.TextSecondary).Id("update-note"));
    }

    private async Task CheckAsync()
    {
        try
        {
            offer = await updater.CheckAsync();
            note = offer is null ? "Loom is up to date." : null;
        }
        catch (Exception error) when (error is HttpRequestException or IOException or TaskCanceledException or JsonException)
        {
            note = $"Could not reach GitHub releases: {error.Message}";
        }
        Draw();
    }

    private async Task InstallAsync(Updater.Offer found)
    {
        if (installing || Program.Installed is not { } installed) return;
        installing = true;
        note = "Downloading and checking the update…";
        Draw();
        try
        {
            await updater.InstallAsync(found, installed);
            Program.Restart(installed);
            shell.Close();
        }
        catch (Exception error) when (error is HttpRequestException or IOException or LoomException or UnauthorizedAccessException
                                         or InvalidDataException or TaskCanceledException or System.ComponentModel.Win32Exception)
        {
            installing = false;
            note = error.Message;
            Draw();
        }
    }
}
