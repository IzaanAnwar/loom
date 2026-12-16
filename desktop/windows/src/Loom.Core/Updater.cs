using System.Diagnostics;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text.Json;

namespace Loom.Core;

/// <summary>
/// The app updates itself from GitHub releases. A release tagged <c>windows-v1.2.3</c> carries the zipped app for each
/// machine (<c>Loom-windows-x64.zip</c>, <c>-arm64</c>) and a manifest (<c>Loom-windows-release.json</c>) naming its
/// version and each zip's SHA-256, signed with loom's release key (<c>.sig</c>, ECDSA P-256 over SHA-256). The app
/// trusts only what the signed manifest says: a version that is no newer than this build, a machine it names no zip
/// for, or a zip whose digest differs changes nothing. The verified zip is installed from memory into the app's
/// folder (the running files are renamed aside, as Windows allows, and put back if anything fails); nothing is read
/// again from a folder another program could write between the check and the install. A build with no release key
/// never updates.
/// </summary>
public sealed class Updater(string? repo, Version current, string? releaseKey = null, HttpClient? http = null)
{
    public const string ManifestName = "Loom-windows-release.json";
    /// <summary>What a replaced file is renamed to until the next start removes it.</summary>
    public const string Aside = ".replaced";

    /// <summary>A release that looks newer; only its signed manifest is trusted when it is installed.</summary>
    public sealed record Offer(Version Version, string Tag, string AssetUrl, string ManifestUrl, string SignatureUrl, string Notes);

    private readonly HttpClient http = http ?? Default();

    /// <summary>The repository, release key and version this build was made with (UpdateRepo, UpdateKey and Version
    /// in the build).</summary>
    public static Updater ForThisBuild()
    {
        var assembly = typeof(Updater).Assembly;
        string? Metadata(string key) => assembly.GetCustomAttributes<AssemblyMetadataAttribute>()
            .FirstOrDefault(attribute => attribute.Key == key)?.Value;
        return new Updater(Metadata("UpdateRepo"), assembly.GetName().Version ?? new Version(0, 0, 0), Metadata("UpdateKey"));
    }

    public string? Repo => string.IsNullOrWhiteSpace(repo) ? null : repo.Trim();
    /// <summary>The release signing key's public half: base64 of its DER SubjectPublicKeyInfo (ECDSA P-256).</summary>
    public string? ReleaseKey => string.IsNullOrWhiteSpace(releaseKey) ? null : releaseKey.Trim();
    public Version Current => current;
    public bool Enabled => Repo is not null && ReleaseKey is not null;

    public static string AssetName(Architecture architecture) =>
        architecture == Architecture.Arm64 ? "Loom-windows-arm64.zip" : "Loom-windows-x64.zip";

    /// <summary>Whether <paramref name="signature"/> (DER ECDSA over SHA-256) signs <paramref name="data"/> with the
    /// release key <paramref name="releaseKey"/>. A malformed key or signature never verifies.</summary>
    public static bool Verify(byte[] data, byte[] signature, string releaseKey)
    {
        try
        {
            using var key = ECDsa.Create();
            key.ImportSubjectPublicKeyInfo(Convert.FromBase64String(releaseKey), out _);
            return key.VerifyData(data, signature, HashAlgorithmName.SHA256, DSASignatureFormat.Rfc3279DerSequence);
        }
        catch (Exception error) when (error is FormatException or CryptographicException)
        {
            return false;
        }
    }

    /// <summary>What a signed manifest allows: the version it names and the SHA-256 of this machine's zip. Refused when
    /// the signature doesn't verify, the version is no newer than <paramref name="current"/> or isn't the
    /// <paramref name="offered"/> one, or it names no zip for this machine.</summary>
    public static (Version Version, byte[] Digest) Trusted(
        byte[] manifest, byte[] signature, string releaseKey, Version current, Version offered, Architecture architecture)
    {
        if (!Verify(manifest, signature, releaseKey))
        {
            throw new LoomException("The update's manifest is not signed with loom's release key; nothing was changed.");
        }
        Version? version;
        string? digest;
        try
        {
            using var document = JsonDocument.Parse(manifest);
            var root = document.RootElement;
            version = root.Str("version") is { } text && Version.TryParse(text, out var parsed) ? Normalized(parsed) : null;
            digest = root.TryGetProperty("assets", out var assets) && assets.ValueKind == JsonValueKind.Object
                ? assets.Str(AssetName(architecture))
                : null;
        }
        catch (JsonException)
        {
            throw new LoomException("The update's manifest can't be read; nothing was changed.");
        }
        if (version is null) throw new LoomException("The update's manifest names no version; nothing was changed.");
        if (version <= Normalized(current))
        {
            throw new LoomException($"The update is version {version.ToString(3)}, no newer than this build; nothing was changed.");
        }
        if (version != Normalized(offered))
        {
            throw new LoomException($"The update's manifest is for version {version.ToString(3)}, not the {offered.ToString(3)} offered; nothing was changed.");
        }
        if (digest is null || digest.Length != 64 || !digest.All(Uri.IsHexDigit))
        {
            throw new LoomException("The update has no build for this machine; nothing was changed.");
        }
        return (version, Convert.FromHexString(digest));
    }

    /// <summary>The version a release tag names: <c>windows-v1.2.3</c>, <c>v1.2.3</c> or <c>1.2.3</c>; null otherwise.</summary>
    public static Version? TagVersion(string tag)
    {
        var text = tag.Trim();
        if (text.StartsWith("windows-", StringComparison.OrdinalIgnoreCase)) text = text["windows-".Length..];
        if (text.StartsWith('v') || text.StartsWith('V')) text = text[1..];
        var core = text.Split('-', '+')[0];
        if (core.Count(c => c == '.') is < 1 or > 3) return null;
        return Version.TryParse(core, out var version) ? Normalized(version) : null;
    }

    /// <summary>The newest published, non-prerelease release whose tag is newer than <paramref name="current"/> and that
    /// carries this machine's zip, the manifest and its signature; null when there is none. The tag only picks what to
    /// look at: installing trusts the signed manifest alone.</summary>
    public static Offer? Pick(JsonElement releases, Version current, Architecture architecture)
    {
        var asset = AssetName(architecture);
        Offer? best = null;
        foreach (var release in releases.List())
        {
            if (release.Bool("draft") || release.Bool("prerelease")) continue;
            var tag = release.Str("tag_name");
            if (tag is null || TagVersion(tag) is not { } version) continue;
            if (version <= Normalized(current) || (best is not null && version <= best.Version)) continue;
            string? Url(string name) => release.List("assets").Where(a => a.Str("name") == name)
                .Select(a => a.Str("browser_download_url")).FirstOrDefault();
            if (Url(asset) is not { } url || Url(ManifestName) is not { } manifest || Url(ManifestName + ".sig") is not { } signature)
            {
                continue;
            }
            best = new Offer(version, tag, url, manifest, signature, release.Str("body") ?? "");
        }
        return best;
    }

    public async Task<Offer?> CheckAsync(CancellationToken cancel = default)
    {
        if (!Enabled) return null;
        var answer = await http.GetStringAsync($"https://api.github.com/repos/{Repo}/releases?per_page=30", cancel);
        using var document = JsonDocument.Parse(answer);
        return Pick(document.RootElement, current, RuntimeInformation.ProcessArchitecture);
    }

    /// <summary>Downloads the offer, checks it against its signed manifest, installs it into
    /// <paramref name="appFolder"/> off the UI thread and starts <paramref name="exe"/> again, which waits for this
    /// process to end (<c>--after-pid</c>) before it opens anything. The caller quits the app next. Anything that
    /// doesn't check out changes nothing.</summary>
    public async Task InstallAsync(Offer offer, string appFolder, string exe, IEnumerable<string> arguments, CancellationToken cancel = default)
    {
        if (ReleaseKey is not { } releaseKey) throw new LoomException("This build carries no release key, so it never updates itself.");
        var manifest = await http.GetByteArrayAsync(offer.ManifestUrl, cancel);
        var signature = await http.GetByteArrayAsync(offer.SignatureUrl, cancel);
        var (_, digest) = Trusted(manifest, signature, releaseKey, current, offer.Version, RuntimeInformation.ProcessArchitecture);
        var zip = await http.GetByteArrayAsync(offer.AssetUrl, cancel);
        await Task.Run(() => Install(zip, digest, appFolder, Path.GetFileName(exe)), cancel);
        var start = new ProcessStartInfo(exe) { UseShellExecute = false };
        start.ArgumentList.Add(AfterPidFlag);
        start.ArgumentList.Add(Environment.ProcessId.ToString(System.Globalization.CultureInfo.InvariantCulture));
        foreach (var argument in arguments) start.ArgumentList.Add(argument);
        Process.Start(start);
    }

    public const string AfterPidFlag = "--after-pid";

    /// <summary>The process a restarted app waits for (<c>--after-pid N</c>), and the arguments without it.</summary>
    public static (int? Pid, string[] Remaining) AfterPid(IReadOnlyList<string> arguments)
    {
        int? pid = null;
        var rest = new List<string>();
        for (var index = 0; index < arguments.Count; index++)
        {
            if (arguments[index] == AfterPidFlag && index + 1 < arguments.Count)
            {
                if (int.TryParse(arguments[index + 1], System.Globalization.NumberStyles.None, System.Globalization.CultureInfo.InvariantCulture, out var parsed))
                {
                    pid = parsed;
                }
                index++;
                continue;
            }
            rest.Add(arguments[index]);
        }
        return (pid, rest.ToArray());
    }

    /// <summary>Waits up to a minute for the process that started this one to end.</summary>
    public static void WaitFor(int pid)
    {
        try
        {
            using var previous = Process.GetProcessById(pid);
            previous.WaitForExit(TimeSpan.FromMinutes(1));
        }
        catch (Exception error) when (error is ArgumentException or InvalidOperationException)
        {
        }
    }

    /// <summary>The journal an install keeps in the app's folder while it runs: what it replaces and what it adds. If it
    /// is there at start, the install didn't finish.</summary>
    public const string Journal = ".update-pending";

    /// <summary>Writes the zip's files into <paramref name="appFolder"/> from memory, once its SHA-256 is
    /// <paramref name="digest"/>. A file already there is renamed aside first (a running exe or a loaded library can
    /// be renamed, not overwritten). The journal names every file before the first change, so a failure, or a crash
    /// the next start finds (<see cref="Recover"/>), puts every file back as it was.</summary>
    public static void Install(byte[] zip, byte[] digest, string appFolder, string exeName)
    {
        if (!CryptographicOperations.FixedTimeEquals(SHA256.HashData(zip), digest))
        {
            throw new LoomException("The downloaded update doesn't match its signed manifest; nothing was changed.");
        }
        var root = Path.GetFullPath(appFolder);
        var prefix = root.EndsWith(Path.DirectorySeparatorChar) ? root : root + Path.DirectorySeparatorChar;
        using var archive = new ZipArchive(new MemoryStream(zip, writable: false), ZipArchiveMode.Read);
        var files = archive.Entries.Where(entry => entry.Name.Length > 0).ToList();
        var targets = new List<(ZipArchiveEntry Entry, string Target, bool Existed)>();
        foreach (var entry in files)
        {
            var target = Path.GetFullPath(Path.Combine(root, entry.FullName));
            if (!target.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
            {
                throw new LoomException($"The update names a file outside the app ({entry.FullName}); nothing was changed.");
            }
            targets.Add((entry, target, File.Exists(target)));
        }
        if (!files.Any(entry => string.Equals(entry.FullName, exeName, StringComparison.OrdinalIgnoreCase)))
        {
            throw new LoomException($"The update has no {exeName}; nothing was changed.");
        }
        // An aside left by an earlier update would read as this one's original: none may remain before the journal.
        foreach (var (_, target, existed) in targets)
        {
            if (existed && File.Exists(target + Aside)) File.Delete(target + Aside);
        }
        var journal = Path.Combine(root, Journal);
        File.WriteAllLines(journal, targets.Select(t => (t.Existed ? "replace\t" : "add\t") + t.Target));
        try
        {
            foreach (var (entry, target, existed) in targets)
            {
                Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                if (existed)
                {
                    var aside = target + Aside;
                    if (File.Exists(aside)) File.Delete(aside);
                    File.Move(target, aside);
                }
                using var input = entry.Open();
                using var output = new FileStream(target, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                input.CopyTo(output);
            }
        }
        catch
        {
            Recover(root);
            throw;
        }
        File.Delete(journal);
    }

    /// <summary>Puts back an install the journal says didn't finish: each replaced file returns from aside and each
    /// added file goes. It carries on past a file it can't put back and keeps the journal until all are, so the next
    /// start tries again. True when it put an unfinished install back whole (the app should start again on the old
    /// files).</summary>
    public static bool Recover(string appFolder)
    {
        var journal = Path.Combine(appFolder, Journal);
        string[] lines;
        try
        {
            lines = File.ReadAllLines(journal);
        }
        catch (Exception error) when (error is FileNotFoundException or DirectoryNotFoundException)
        {
            return false;
        }
        var whole = true;
        foreach (var line in lines)
        {
            var parts = line.Split('\t', 2);
            if (parts.Length != 2) continue;
            var (kind, target) = (parts[0], parts[1]);
            try
            {
                var aside = target + Aside;
                if (kind == "replace" && !File.Exists(aside)) continue;
                if (File.Exists(target))
                {
                    // A file in use (the new exe that is running now) can be renamed away, not deleted.
                    var discard = target + Discarded;
                    if (File.Exists(discard)) File.Delete(discard);
                    File.Move(target, discard);
                }
                if (kind == "replace") File.Move(aside, target);
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                whole = false;
            }
        }
        if (!whole) return false;
        File.Delete(journal);
        return true;
    }

    /// <summary>What an unfinished install's file is renamed to as it is put back, until the next start removes it.</summary>
    public const string Discarded = ".discarded";

    /// <summary>Removes what the last update renamed aside; run at start, once those files are no longer in use, and
    /// never while an install's journal is there (<see cref="Recover"/> needs them).</summary>
    public static void RemoveReplaced(string appFolder)
    {
        if (File.Exists(Path.Combine(appFolder, Journal))) return;
        try
        {
            foreach (var pattern in new[] { "*" + Aside, "*" + Discarded })
            {
                foreach (var file in Directory.EnumerateFiles(appFolder, pattern, SearchOption.AllDirectories)) TryDelete(file);
            }
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
        }
    }

    private static void TryDelete(string file)
    {
        try
        {
            File.Delete(file);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
        }
    }

    private static Version Normalized(Version version) =>
        new(version.Major, version.Minor, Math.Max(version.Build, 0), Math.Max(version.Revision, 0));

    private static HttpClient Default()
    {
        var client = new HttpClient { Timeout = TimeSpan.FromSeconds(60) };
        client.DefaultRequestHeaders.UserAgent.ParseAdd("loom-desktop-windows");
        client.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
        return client;
    }
}
