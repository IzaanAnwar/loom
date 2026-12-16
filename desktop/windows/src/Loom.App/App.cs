// Application start, adapted from OpenBoard's App.cs (MIT). See THIRD_PARTY_NOTICES.md.
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.XamlTypeInfo;

namespace Loom.App;

public sealed class App : Application, IXamlMetadataProvider
{
    private readonly XamlControlsXamlMetaDataProvider provider = new();
    private MainWindow? window;

    public App()
    {
        UnhandledException += (_, e) =>
        {
            Program.Log($"unhandled: {e.Exception}");
            if (window is not null)
            {
                e.Handled = true;
                window.ShowError(e.Exception.Message);
            }
        };
    }

    public IXamlType GetXamlType(Type type) => provider.GetXamlType(type);
    public IXamlType GetXamlType(string fullName) => provider.GetXamlType(fullName);
    public XmlnsDefinition[] GetXmlnsDefinitions() => provider.GetXmlnsDefinitions();

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        Resources.MergedDictionaries.Add(new XamlControlsResources());
        Ui.AccentColor = new Windows.UI.ViewManagement.UISettings().GetColorValue(Windows.UI.ViewManagement.UIColorType.Accent);
        DesktopCore core;
        try
        {
            if (Program.LaunchError is { } launchError) throw new LoomException(launchError);
            core = DesktopCore.Open(Program.Launch);
        }
        catch (Exception error) when (error is LoomException or DllNotFoundException or EntryPointNotFoundException)
        {
            Program.Log($"open failed: {error.Message}");
            var failed = new Window { Title = "Loom", SystemBackdrop = new Microsoft.UI.Xaml.Media.MicaBackdrop() };
            failed.Content = new Grid
            {
                Children = { Ui.Unavailable(Ui.GlyphWarning, "Can’t open Loom", error.Message).Id("open-failed") },
            };
            failed.Activate();
            if (!Program.Launch.Pinned && Program.Installed is not null) Listen(failed);
            return;
        }
        window = new MainWindow(new AppModel(core));
        window.Activate();
        Program.Log("window shown");
        if (!Program.Launch.Pinned)
        {
            if (Program.Installed is { } installed)
            {
                Confirm(installed);
                var hwnd = Microsoft.UI.Win32Interop.GetWindowFromWindowId(window.AppWindow.Id);
                TaskbarIdentity.ForWindow(hwnd, installed);
                window.Closed += (_, _) => TaskbarIdentity.Clear(hwnd);
                Listen(window);
            }
            ProtocolRegistration.Ensure(Program.Installed?.Launcher ?? Environment.ProcessPath);
        }
        OpenLink(Program.Arguments);
    }

    /// <summary>The window is up: this version started well, so its trial ends; versions it no longer needs are
    /// removed in the background. A trial that can't be ended is left to the launcher, which switches back.</summary>
    private static void Confirm(Installation installed)
    {
        try
        {
            if (installed.Confirm(Program.Self)) _ = Task.Run(installed.CleanUp);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            Program.Log($"confirm failed: {error.Message}");
        }
    }

    /// <summary>A second start brings <paramref name="shown"/> forward and opens a link it carries.</summary>
    private void Listen(Window shown)
    {
        var queue = Microsoft.UI.Dispatching.DispatcherQueue.GetForCurrentThread();
        Program.OnSecondStart(args => queue.TryEnqueue(() =>
        {
            if (shown.AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter
                {
                    State: Microsoft.UI.Windowing.OverlappedPresenterState.Minimized,
                } presenter)
            {
                presenter.Restore();
            }
            shown.Activate();
            OpenLink(args);
        }));
    }

    /// <summary>Opens a loom link: an item (shared or local), a decision (on Today), a session (the room), a place or
    /// Settings.</summary>
    private void OpenLink(IReadOnlyList<string> args)
    {
        if (window is null || ItemLink.TargetFromArguments(args) is not { } target) return;
        switch (target.Kind)
        {
            case ItemLink.Kinds.Shared:
                window.Navigate(Destination.Shared);
                window.Open(new AppModel.Selection.Shared(target.Value));
                break;
            case ItemLink.Kinds.Work:
                window.Navigate(Destination.Agent);
                window.Open(new AppModel.Selection.Agent(target.Value));
                break;
            case ItemLink.Kinds.Decision:
                window.Navigate(Destination.Today);
                break;
            case ItemLink.Kinds.Session:
                window.Navigate(Destination.Room);
                break;
            case ItemLink.Kinds.Settings:
                window.Navigate(Destination.Settings);
                break;
            default:
                window.Navigate(target.Value switch
                {
                    "board" => Destination.Shared,
                    "agents" => Destination.Agent,
                    "room" => Destination.Room,
                    "insights" => Destination.Insights,
                    _ => Destination.Today,
                });
                break;
        }
    }
}
