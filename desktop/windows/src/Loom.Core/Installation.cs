using System.Diagnostics;
using System.IO.Compression;

namespace Loom.Core;

/// <summary>
/// The installed app, one folder per version under the install root, as Squirrel, Chrome and VS Code lay theirs out:
/// <code>
/// Loom.exe            the launcher, which never updates itself
/// current             which version runs: its folder, the one before it, and whether it is still on trial
/// app-1.2.0\Loom.exe  a version of the app
/// app-1.3.0\Loom.exe
/// </code>
/// An update unpacks into a new folder while the running version stays untouched, then switches <c>current</c> in one
/// rename. The new version is on trial until it reports a good start; a version that doesn't, within the launcher's
/// wait, is switched back to the one before it. Folders other than the current and previous ones go only after a good
/// start. One app runs per install, and one update at a time (lock files the system releases when a process ends).
/// </summary>
public sealed class Installation
{
    public const string Pointer = "current";
    public const string Exe = "Loom.exe";
    public const string FolderPrefix = "app-";
    private const string Partial = ".partial-";
    private const string InstanceLock = ".instance.lock";
    private const string UpdateLock = ".update.lock";

    /// <summary>What <c>current</c> says: the version folder that runs, the one before it, and whether the running
    /// one has yet to report a good start.</summary>
    public sealed record State(string Active, string? Previous, bool Trial);

    public Installation(string root) => Root = Path.GetFullPath(root);

    public string Root { get; }

    /// <summary>The installation this app runs from: its folder is a version folder under a root with a
    /// <c>current</c> pointer. Null for a build run on its own (a development or test run), which never updates.</summary>
    public static Installation? Of(string appFolder)
    {
        var folder = new DirectoryInfo(Path.GetFullPath(appFolder).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar));
        if (!folder.Name.StartsWith(FolderPrefix, StringComparison.Ordinal) || folder.Parent is not { } root) return null;
        return File.Exists(Path.Combine(root.FullName, Pointer)) ? new Installation(root.FullName) : null;
    }

    public string Folder(string name) => Path.Combine(Root, name);

    public string Launcher => Path.Combine(Root, Exe);

    public State? Read()
    {
        string[] lines;
        try
        {
            lines = File.ReadAllLines(Path.Combine(Root, Pointer));
        }
        catch (Exception error) when (error is FileNotFoundException or DirectoryNotFoundException)
        {
            return null;
        }
        if (lines.Length == 0 || !IsVersionFolder(lines[0])) return null;
        var previous = lines.Length > 1 && IsVersionFolder(lines[1]) ? lines[1] : null;
        return new State(lines[0], previous, lines.Length > 2 && lines[2] == "trial");
    }

    /// <summary>Replaces <c>current</c> in one rename of a file already flushed to disk: a reader sees the old
    /// pointer or the new one, never a part of either.</summary>
    public void Write(State state)
    {
        var temp = Path.Combine(Root, Pointer + ".tmp");
        var text = $"{state.Active}\n{state.Previous ?? ""}\n{(state.Trial ? "trial" : "")}\n";
        using (var file = new FileStream(temp, FileMode.Create, FileAccess.Write, FileShare.None, 4096, FileOptions.WriteThrough))
        {
            file.Write(System.Text.Encoding.UTF8.GetBytes(text));
            file.Flush(flushToDisk: true);
        }
        File.Move(temp, Path.Combine(Root, Pointer), overwrite: true);
    }

    /// <summary>Holds the install's single-app lock, or null when another app of this install holds it.</summary>
    public FileStream? TryHoldInstance(TimeSpan wait) => TryHold(InstanceLock, wait);

    /// <summary>Holds the install's update lock, or null when another update is running.</summary>
    public FileStream? TryHoldUpdate() => TryHold(UpdateLock, TimeSpan.Zero);

    private FileStream? TryHold(string name, TimeSpan wait)
    {
        var until = Stopwatch.StartNew();
        while (true)
        {
            try
            {
                return new FileStream(Path.Combine(Root, name), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
            }
            catch (IOException) when (until.Elapsed < wait)
            {
                Thread.Sleep(200);
            }
            catch (IOException)
            {
                return null;
            }
        }
    }

    /// <summary>Unpacks the zip's <c>app-&lt;version&gt;/</c> files into a new folder of that name, beside the running
    /// version and never over it: they are written to a temporary folder, flushed, and the folder renamed into place
    /// whole. The current and previous versions are never written.</summary>
    public string Extract(byte[] zip, string folder)
    {
        if (!IsVersionFolder(folder)) throw new LoomException($"{folder} is no version folder; nothing was changed.");
        var state = Read() ?? throw new LoomException("This install has no current version; nothing was changed.");
        if (folder == state.Active || folder == state.Previous)
        {
            throw new LoomException($"{folder} is installed already; nothing was changed.");
        }
        var target = Folder(folder);
        var staging = Folder(folder + Partial + Guid.NewGuid().ToString("N"));
        var prefix = folder + "/";
        try
        {
            using var archive = new ZipArchive(new MemoryStream(zip, writable: false), ZipArchiveMode.Read);
            var files = archive.Entries.Where(e => e.FullName.Replace('\\', '/').StartsWith(prefix, StringComparison.Ordinal) && e.Name.Length > 0).ToList();
            if (!files.Any(e => string.Equals(e.FullName.Replace('\\', '/'), prefix + Exe, StringComparison.OrdinalIgnoreCase)))
            {
                throw new LoomException($"The update has no {folder}/{Exe}; nothing was changed.");
            }
            var root = Path.GetFullPath(staging) + Path.DirectorySeparatorChar;
            foreach (var entry in files)
            {
                var path = Path.GetFullPath(Path.Combine(staging, entry.FullName.Replace('\\', '/')[prefix.Length..]));
                if (!path.StartsWith(root, StringComparison.OrdinalIgnoreCase))
                {
                    throw new LoomException($"The update names a file outside its folder ({entry.FullName}); nothing was changed.");
                }
                Directory.CreateDirectory(Path.GetDirectoryName(path)!);
                using var input = entry.Open();
                using var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                input.CopyTo(output);
                output.Flush(flushToDisk: true);
            }
            if (Directory.Exists(target)) Directory.Delete(target, recursive: true);
            Directory.Move(staging, target);
            return target;
        }
        catch
        {
            TryDelete(staging);
            throw;
        }
    }

    /// <summary>Makes <paramref name="folder"/> the version that runs next, on trial, with the running one kept to
    /// switch back to.</summary>
    public void Switch(string folder)
    {
        var state = Read() ?? throw new LoomException("This install has no current version; nothing was changed.");
        if (!Directory.Exists(Folder(folder))) throw new LoomException($"{folder} is not unpacked; nothing was changed.");
        Write(new State(folder, state.Active, Trial: true));
    }

    /// <summary>The running version reports a good start: its trial ends, and folders other than it and the one
    /// before it (and any unpacking left unfinished) are removed.</summary>
    public void Confirm()
    {
        if (Read() is not { } state) return;
        if (state.Trial) Write(state with { Trial = false });
        foreach (var dir in Directory.EnumerateDirectories(Root))
        {
            var name = Path.GetFileName(dir);
            var stale = name.Contains(Partial, StringComparison.Ordinal)
                || (IsVersionFolder(name) && name != state.Active && name != state.Previous);
            if (stale) TryDelete(dir);
        }
    }

    /// <summary>Switches back to the version before the one on trial.</summary>
    public State RollBack(State trial)
    {
        var back = new State(trial.Previous ?? throw new LoomException("No earlier version to switch back to."), null, Trial: false);
        Write(back);
        return back;
    }

    /// <summary>A started app, as the launcher watches it.</summary>
    public interface IRunning
    {
        bool HasExited { get; }
        void Kill();
    }

    /// <summary>The launcher: starts the current version. A version on trial must report a good start within
    /// <paramref name="health"/>; if it exits first or doesn't report in time, it is stopped and the one before it
    /// starts instead. Returns the version folder left running.</summary>
    public string Launch(Func<string, IRunning> start, TimeSpan health, TimeSpan poll)
    {
        var state = Read() ?? throw new LoomException("This install has no current version: reinstall Loom.");
        var running = start(Path.Combine(Folder(state.Active), Exe));
        if (!state.Trial) return state.Active;
        var clock = Stopwatch.StartNew();
        while (clock.Elapsed < health)
        {
            if (Read() is { Trial: false } confirmed && confirmed.Active == state.Active) return state.Active;
            if (running.HasExited) break;
            Thread.Sleep(poll);
        }
        if (Read() is { Trial: false } late && late.Active == state.Active) return state.Active;
        if (!running.HasExited) running.Kill();
        var back = RollBack(state);
        start(Path.Combine(Folder(back.Active), Exe));
        return back.Active;
    }

    private static bool IsVersionFolder(string name) =>
        name.StartsWith(FolderPrefix, StringComparison.Ordinal)
        && name.Length > FolderPrefix.Length
        && !name.Contains(Partial, StringComparison.Ordinal)
        && name.IndexOfAny(['/', '\\', ':']) < 0
        && name != "." && name != "..";

    private static void TryDelete(string dir)
    {
        try
        {
            Directory.Delete(dir, recursive: true);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
        }
    }
}
