using System.Diagnostics;
using Loom.Core;

namespace Loom.Launcher;

/// <summary>Starts the version <c>current</c> names, with this launch's arguments, and watches a version on trial.</summary>
public static class Program
{
    /// <summary>How long a new version has to report a good start before the launcher switches back.</summary>
    private static readonly TimeSpan Health = TimeSpan.FromMinutes(2);

    public static int Main(string[] args)
    {
        var installation = new Installation(AppContext.BaseDirectory);
        try
        {
            installation.Launch(exe => new Started(Start(exe, args)), Health, TimeSpan.FromMilliseconds(500));
            return 0;
        }
        catch (Exception error) when (error is LoomException or System.ComponentModel.Win32Exception or IOException)
        {
            return 1;
        }
    }

    private static Process Start(string exe, string[] args)
    {
        var start = new ProcessStartInfo(exe) { UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(exe)! };
        foreach (var argument in args) start.ArgumentList.Add(argument);
        return Process.Start(start) ?? throw new LoomException($"{exe} did not start.");
    }

    private sealed class Started(Process process) : Installation.IRunning
    {
        public bool HasExited => process.HasExited;

        public void Kill() => process.Kill(entireProcessTree: true);
    }
}
