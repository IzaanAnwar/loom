using System.Diagnostics;
using Loom.Core;

namespace Loom.Launcher;

/// <summary>Starts the version <c>current</c> names, with this launch's arguments and working directory, and watches a
/// version on trial.</summary>
public static class Program
{
    /// <summary>How long a new version has to report that it started, a cold first start included; after that it is
    /// watched for as long as it runs.</summary>
    private static readonly TimeSpan StartDeadline = TimeSpan.FromMinutes(3);

    public static int Main(string[] args)
    {
        var installation = new Installation(AppContext.BaseDirectory);
        try
        {
            if (Pinned(args))
            {
                // A run on its own database beside the open app: the current version, unwatched.
                var state = installation.Read() ?? throw new LoomException("This install has no current version: reinstall Loom.");
                Start(Path.Combine(installation.Folder(state.Active), Installation.Exe), args);
                return 0;
            }
            // A second start, or a link clicked while Loom runs, goes to the app already open. One that holds the
            // install without answering is starting or closing: this start leaves it alone.
            if (InstanceChannel.ForwardIfRunning(installation, args, TimeSpan.FromMinutes(1)) != InstanceChannel.Handoff.NoneRunning)
            {
                return 0;
            }
            installation.Launch(exe => new Started(Start(exe, args)), StartDeadline, TimeSpan.FromMilliseconds(500));
            return 0;
        }
        catch (Exception error) when (error is LoomException or System.ComponentModel.Win32Exception or IOException or UnauthorizedAccessException)
        {
            return 1;
        }
    }

    private static bool Pinned(string[] args)
    {
        try
        {
            return LaunchArgs.Parse(args).Pinned;
        }
        catch (LoomException)
        {
            return false;
        }
    }

    private static Process Start(string exe, string[] args) =>
        Process.Start(Installation.StartInfo(exe, args)) ?? throw new LoomException($"{exe} did not start.");

    private sealed class Started(Process process) : Installation.IRunning
    {
        public bool HasExited => process.HasExited;

        public void Kill() => process.Kill(entireProcessTree: true);

        public bool WaitForExit(TimeSpan wait) => process.WaitForExit(wait);
    }
}
