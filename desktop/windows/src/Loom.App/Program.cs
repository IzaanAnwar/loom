// Start-up, adapted from OpenBoard's Program.cs (MIT). See THIRD_PARTY_NOTICES.md.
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
    private static FileStream? instance;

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
            // One app per install. A version on trial waits for the one it replaces to end; any other second start
            // leaves the running one alone.
            var wait = installed.Read() is { Trial: true } ? TimeSpan.FromMinutes(1) : TimeSpan.Zero;
            instance = installed.TryHoldInstance(wait);
            if (instance is null)
            {
                Log("another Loom of this install is running");
                return 0;
            }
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
