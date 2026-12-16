using System.Diagnostics;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;

namespace Loom.Core;

/// <summary>
/// The installed app, one folder per version under the install root, as Squirrel, Chrome and VS Code lay theirs out:
/// <code>
/// Loom.exe            the launcher, which never updates itself
/// current             which version runs (format below)
/// app-1.2.0\Loom.exe  a version of the app
/// app-1.3.0\Loom.exe
/// </code>
/// An update unpacks into a new folder while the running version stays untouched, then switches <c>current</c> in one
/// rename. The new version is on trial: it reports when it has started, then when its window is up (a good start); one
/// that fails to start, exits first or never reports is switched back to the one before it. Folders other than the
/// current and previous ones go only after a good start. One app runs per install and one update at a time (lock files
/// the system releases when a process ends, kept under the user's local app data, so a read-only install still runs).
/// <para>
/// <c>current</c> is a contract every shipped launcher reads, so its format is versioned. Format 1, UTF-8 lines:
/// <c>loom-current 1</c>, the active version folder, the previous one (empty for none), and <c>trial</c> or empty.
/// A reader that meets another format version treats the install as having none it can run.
/// </para>
/// </summary>
public sealed class Installation
{
    public const string Pointer = "current";
    public const string Exe = "Loom.exe";
    public const string FolderPrefix = "app-";
    private const string Format = "loom-current 1";
    private const string Partial = ".partial-";
    private static readonly TimeSpan Retry = TimeSpan.FromSeconds(5);

    /// <summary>What <c>current</c> says: the version folder that runs, the one before it, and whether the running
    /// one has yet to report a good start.</summary>
    public sealed record State(string Active, string? Previous, bool Trial);

    private readonly string locks;

    /// <param name="root">The install root: the launcher, <c>current</c> and the version folders. Spelled with or
    /// without a trailing separator, it is the same install.</param>
    /// <param name="installs">Where installs keep their lock and start files, one folder per install key; by default
    /// under the user's local app data, so an install in a folder the user can't write still runs.</param>
    public Installation(string root, string? installs = null)
    {
        Root = Path.TrimEndingDirectorySeparator(Path.GetFullPath(root));
        Key = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(Root.ToLowerInvariant())))[..16];
        var under = installs ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Loom", "installs");
        locks = Path.Combine(under, Key);
    }

    public string Root { get; }

    /// <summary>A short name for this install, the same for every process that runs it.</summary>
    public string Key { get; }

    /// <summary>The installation this app runs from: its folder is a version folder under a root with a
    /// <c>current</c> pointer. Null for a build run on its own (a development or test run), which never updates.</summary>
    public static Installation? Of(string appFolder, string? installs = null)
    {
        var folder = new DirectoryInfo(Path.GetFullPath(appFolder).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar));
        if (!folder.Name.StartsWith(FolderPrefix, StringComparison.Ordinal) || folder.Parent is not { } root) return null;
        return File.Exists(Path.Combine(root.FullName, Pointer)) ? new Installation(root.FullName, installs) : null;
    }

    /// <summary>The version folder name of an app folder (<c>app-1.3.0</c>).</summary>
    public static string FolderName(string appFolder) =>
        Path.GetFileName(Path.GetFullPath(appFolder).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar));

    public string Folder(string name) => Path.Combine(Root, name);

    public string Launcher => Path.Combine(Root, Exe);

    /// <summary>Whether this install can take updates: its root is a folder the user can write.</summary>
    public bool CanUpdate()
    {
        try
        {
            using (new FileStream(Path.Combine(Root, $".write-{Guid.NewGuid():N}"), FileMode.CreateNew, FileAccess.Write, FileShare.None, 1, FileOptions.DeleteOnClose))
            {
            }
            return true;
        }
        catch (Exception error) when (error is UnauthorizedAccessException or IOException)
        {
            return false;
        }
    }

    public State? Read()
    {
        var text = "";
        try
        {
            // Readers let a writer replace the file under them, as each switch does; one caught mid-replace tries again.
            Retrying(() =>
            {
                using var file = new FileStream(Path.Combine(Root, Pointer), FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                using var reader = new StreamReader(file, Encoding.UTF8);
                text = reader.ReadToEnd();
            });
        }
        catch (Exception error) when (error is FileNotFoundException or DirectoryNotFoundException)
        {
            return null;
        }
        var lines = text.Split('\n').Select(line => line.TrimEnd('\r')).ToArray();
        if (lines.Length < 2 || lines[0] != Format || !IsVersionFolder(lines[1])) return null;
        var previous = lines.Length > 2 && IsVersionFolder(lines[2]) ? lines[2] : null;
        return new State(lines[1], previous, lines.Length > 3 && lines[3] == "trial");
    }

    /// <summary>Replaces <c>current</c> in one rename of a file of its own already flushed to disk: a reader sees the
    /// old pointer or the new one, never a part of either. A replace a reader or a scanner holds up is tried again
    /// for a few seconds.</summary>
    public void Write(State state)
    {
        var temp = Path.Combine(Root, $"{Pointer}.{Guid.NewGuid():N}.tmp");
        var text = $"{Format}\n{state.Active}\n{state.Previous ?? ""}\n{(state.Trial ? "trial" : "")}\n";
        using (var file = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None, 4096, FileOptions.WriteThrough))
        {
            file.Write(Encoding.UTF8.GetBytes(text));
            file.Flush(flushToDisk: true);
        }
        try
        {
            Retrying(() => File.Move(temp, Path.Combine(Root, Pointer), overwrite: true));
        }
        catch
        {
            TryDeleteFile(temp);
            throw;
        }
    }

    /// <summary>Holds the install's single-app lock, or null when another app of this install holds it.</summary>
    public FileStream? TryHoldInstance(TimeSpan wait) => TryHold("instance.lock", wait);

    /// <summary>Holds the install's update lock, or null when another update is running.</summary>
    public FileStream? TryHoldUpdate() => TryHold("update.lock", TimeSpan.Zero);

    private FileStream? TryHold(string name, TimeSpan wait)
    {
        Directory.CreateDirectory(locks);
        var until = Stopwatch.StartNew();
        while (true)
        {
            try
            {
                return new FileStream(Path.Combine(locks, name), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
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

    /// <summary>The version on trial reports it has started (it holds the instance lock): the launcher then waits for
    /// its window for as long as it runs, not by the start deadline.</summary>
    public void ReportStarted(string folder) => File.WriteAllText(StartedFile(folder), folder);

    public bool HasStarted(string folder) => File.Exists(StartedFile(folder));

    private string StartedFile(string folder)
    {
        Directory.CreateDirectory(locks);
        return Path.Combine(locks, $"started-{folder}");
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
            // A scanner still reading the new files can hold the rename up for a moment.
            Retrying(() => Directory.Move(staging, target));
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
        TryDeleteFile(StartedFile(folder));
        Write(new State(folder, state.Active, Trial: true));
    }

    /// <summary>The version in <paramref name="self"/> reports a good start: the trial ends, but only when that version
    /// is the one on trial; another version starting never vouches for it. True when <paramref name="self"/> is the
    /// active version (its trial, if any, now over).</summary>
    public bool Confirm(string self)
    {
        if (Read() is not { } state || state.Active != self) return false;
        if (!state.Trial) return true;
        Write(state with { Trial = false });
        TryDeleteFile(StartedFile(self));
        return true;
    }

    /// <summary>Removes folders other than the current and previous versions, and unpacking left unfinished, once no
    /// version is on trial. Skipped while an update runs, whose folders it would take for stale.</summary>
    public void CleanUp()
    {
        using var update = TryHoldUpdate();
        if (update is null || Read() is not { Trial: false } state) return;
        foreach (var dir in Directory.EnumerateDirectories(Root))
        {
            var name = Path.GetFileName(dir);
            var stale = name.Contains(Partial, StringComparison.Ordinal)
                || (IsVersionFolder(name) && name != state.Active && name != state.Previous);
            if (stale) TryDelete(dir);
        }
    }

    /// <summary>Whether the version in <paramref name="self"/> is the one this install runs; another one started
    /// directly (an old pin, an old folder) hands its start to the launcher instead.</summary>
    public bool IsActive(string self) => Read() is not { } state || state.Active == self;

    /// <summary>How the launcher starts a version: with this launch's arguments, in the caller's working directory,
    /// where relative <c>--config</c> and <c>--db</c> paths resolve.</summary>
    public static ProcessStartInfo StartInfo(string exe, IEnumerable<string> arguments)
    {
        var start = new ProcessStartInfo(exe) { UseShellExecute = false };
        foreach (var argument in arguments) start.ArgumentList.Add(argument);
        return start;
    }

    /// <summary>Switches back to the version before the one that runs.</summary>
    public State RollBack(State from)
    {
        var back = new State(from.Previous ?? throw new LoomException("No earlier version to switch back to."), null, Trial: false);
        Write(back);
        return back;
    }

    /// <summary>A started app, as the launcher watches it.</summary>
    public interface IRunning
    {
        bool HasExited { get; }
        void Kill();
        bool WaitForExit(TimeSpan wait);
    }

    /// <summary>The launcher: starts the current version. A version on trial must report that it started within
    /// <paramref name="startDeadline"/>, then is watched for as long as it runs until its window is up. One that can't
    /// start, exits before its window or never reports is stopped and the one before it becomes current and starts,
    /// once the stopped one has let go of the install; so does a version not on trial whose exe can't start. A start
    /// that exits because the version on trial already holds the install changes nothing. Returns the version folder
    /// left running.</summary>
    public string Launch(Func<string, IRunning> start, TimeSpan startDeadline, TimeSpan poll)
    {
        var state = Read() ?? throw new LoomException("This install has no current version: reinstall Loom.");
        IRunning running;
        try
        {
            running = start(Path.Combine(Folder(state.Active), Exe));
        }
        catch (Exception error) when (state.Previous is not null && error is not OutOfMemoryException)
        {
            return Fallback(state, null, start);
        }
        if (!state.Trial) return state.Active;
        var clock = Stopwatch.StartNew();
        while (true)
        {
            if (Read() is { Trial: false } confirmed && confirmed.Active == state.Active) return state.Active;
            if (running.HasExited) break;
            if (!HasStarted(state.Active) && clock.Elapsed >= startDeadline) break;
            Thread.Sleep(poll);
        }
        if (Read() is { Trial: false } late && late.Active == state.Active) return state.Active;
        if (running.HasExited && HasStarted(state.Active) && HeldByAnother())
        {
            // A second start that lost the install to the version already on trial: that one's launcher watches it.
            return state.Active;
        }
        return Fallback(state, running, start);
    }

    private bool HeldByAnother()
    {
        using var free = TryHoldInstance(TimeSpan.Zero);
        return free is null;
    }

    private string Fallback(State from, IRunning? running, Func<string, IRunning> start)
    {
        if (running is { HasExited: false })
        {
            running.Kill();
            running.WaitForExit(TimeSpan.FromSeconds(30));
        }
        var back = RollBack(from);
        // The stopped version may still hold the install for a moment: the previous one starts once it is free.
        TryHoldInstance(TimeSpan.FromMinutes(1))?.Dispose();
        start(Path.Combine(Folder(back.Active), Exe));
        return back.Active;
    }

    private static bool IsVersionFolder(string name) =>
        name.StartsWith(FolderPrefix, StringComparison.Ordinal)
        && name.Length > FolderPrefix.Length
        && !name.Contains(Partial, StringComparison.Ordinal)
        && name.IndexOfAny(['/', '\\', ':']) < 0;

    private static void Retrying(Action act)
    {
        var clock = Stopwatch.StartNew();
        while (true)
        {
            try
            {
                act();
                return;
            }
            catch (Exception error) when ((error is IOException and not (FileNotFoundException or DirectoryNotFoundException)
                                               or UnauthorizedAccessException) && clock.Elapsed < Retry)
            {
                Thread.Sleep(100);
            }
        }
    }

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

    private static void TryDeleteFile(string file)
    {
        try
        {
            File.Delete(file);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
        }
    }
}
