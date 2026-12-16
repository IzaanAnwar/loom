// Start-up, adapted from OpenBoard's Program.cs (MIT). See THIRD_PARTY_NOTICES.md.
using System.Diagnostics;
using Loom.Core;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;

namespace Loom.App;

public static class Program
{
    /// <summary>The <c>--config</c> and <c>--db</c> arguments; a failure to read them is shown in the window.</summary>
    public static LaunchArgs Launch { get; private set; } = new(null, null);
    public static string? LaunchError { get; private set; }
    public static string[] Arguments { get; private set; } = [];
    /// <summary><c>--theme light|dark</c> forces the look (screenshots in both); otherwise Windows' setting.</summary>
    public static Microsoft.UI.Xaml.ElementTheme Theme { get; private set; } = Microsoft.UI.Xaml.ElementTheme.Default;

    /// <summary>The install this app runs from (a version folder beside the launcher), or null for a build run on
    /// its own, which never updates itself.</summary>
    public static Installation? Installed { get; } = Installation.Of(AppContext.BaseDirectory);

    /// <summary>This version's folder name in the install (<c>app-1.3.0</c>).</summary>
    public static string Self { get; } = Installation.FolderName(AppContext.BaseDirectory);

    /// <summary>Whether this install takes updates: its folder is one the user can write.</summary>
    public static bool Updatable => updatable.Value;

    private static readonly Lazy<bool> updatable = new(() => Installed?.CanUpdate() ?? false);
    private static FileStream? instance;
    private static InstanceChannel? channel;
    private static readonly object secondStarts = new();
    private static Action<string[]>? onSecondStart;
    private static readonly List<string[]> waiting = [];

    [STAThread]
    public static int Main(string[] args)
    {
        Arguments = args;
        var theme = Array.IndexOf(args, "--theme");
        if (theme >= 0 && theme + 1 < args.Length)
        {
            Theme = args[theme + 1] switch
            {
                "dark" => Microsoft.UI.Xaml.ElementTheme.Dark,
                "light" => Microsoft.UI.Xaml.ElementTheme.Light,
                _ => Microsoft.UI.Xaml.ElementTheme.Default,
            };
        }
        try
        {
            Launch = LaunchArgs.Parse(args);
        }
        catch (LoomException error)
        {
            LaunchError = error.Message;
        }
        if (!Launch.Pinned && Installed is { } installed)
        {
            if (!installed.IsActive(Self) && TryStart(installed.Launcher, args))
            {
                // An older version started directly, as an old taskbar pin does: the launcher starts the current one.
                return 0;
            }
            // One app per install: a second start hands its arguments to the running one. A version on trial waits
            // for the one it replaces to close.
            var trial = installed.Read() is { Trial: true };
            instance = InstanceChannel.HoldOrForward(installed, args, trial ? TimeSpan.FromMinutes(2) : TimeSpan.FromSeconds(10));
            if (instance is null) return 0;
            if (trial) installed.ReportStarted(Self);
            channel = InstanceChannel.Listen(installed, Receive);
            TaskbarIdentity.ForProcess(installed);
        }
        AppDomain.CurrentDomain.UnhandledException += (_, e) => Log($"fatal: {e.ExceptionObject}");
        Log("starting");
        WinRT.ComWrappersSupport.InitializeComWrappers();
        Application.Start(start =>
        {
            SynchronizationContext.SetSynchronizationContext(new DispatcherQueueSynchronizationContext(DispatcherQueue.GetForCurrentThread()));
            _ = new App();
        });
        return 0;
    }

    /// <summary>Hands second starts of this install to <paramref name="handler"/>, on a pool thread, those that
    /// arrived while the window was still opening first.</summary>
    public static void OnSecondStart(Action<string[]> handler)
    {
        string[][] early;
        lock (secondStarts)
        {
            onSecondStart = handler;
            early = [.. waiting];
            waiting.Clear();
        }
        foreach (var args in early) handler(args);
    }

    private static void Receive(string[] args)
    {
        Action<string[]>? handler;
        lock (secondStarts)
        {
            handler = onSecondStart;
            if (handler is null) waiting.Add(args);
        }
        handler?.Invoke(args);
    }

    /// <summary>Restarts into the version an update switched to, through the launcher; the caller then quits. Second
    /// starts stop reaching this app first, so they go to the new version instead.</summary>
    public static void Restart(Installation installed)
    {
        channel?.Dispose();
        try
        {
            Process.Start(Installation.StartInfo(installed.Launcher, Arguments));
        }
        catch (System.ComponentModel.Win32Exception)
        {
            channel = InstanceChannel.Listen(installed, Receive);
            throw;
        }
    }

    private static bool TryStart(string exe, string[] args)
    {
        try
        {
            Process.Start(Installation.StartInfo(exe, args));
            return true;
        }
        catch (System.ComponentModel.Win32Exception)
        {
            return false;
        }
    }

    /// <summary>A log beside a pinned (test) database only; a normal run writes none, and nothing secret is logged.</summary>
    public static void Log(string line)
    {
        if (Launch.Database is not { } database) return;
        try
        {
            File.AppendAllText(Path.Combine(Path.GetDirectoryName(database)!, "app.log"),
                $"{DateTime.Now:HH:mm:ss.fff} {line}{Environment.NewLine}");
        }
        catch (IOException)
        {
        }
        catch (UnauthorizedAccessException)
        {
        }
    }
}
