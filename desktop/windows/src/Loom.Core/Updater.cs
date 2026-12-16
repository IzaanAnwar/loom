using System.Diagnostics;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text.Json;

namespace Loom.Core;

/// <summary>
/// The app updates itself from GitHub releases: a release tagged <c>windows-v1.2.3</c> (or <c>v1.2.3</c>) with an asset
/// <c>Loom-windows-x64.zip</c> (or <c>-arm64</c>) newer than this build, and that zip's signature beside it
/// (<c>.sig</c>), is downloaded, checked against the release key this build carries, unpacked beside the app, and copied
/// over it once the app has quit; then the app starts again with the same arguments. A zip whose signature doesn't
/// verify changes nothing, and a build with no release key never updates.
/// </summary>
public sealed class Updater(string? repo, Version current, string? releaseKey = null, HttpClient? http = null)
{
    public sealed record Offer(Version Version, string Tag, string AssetUrl, string SignatureUrl, string Notes);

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

    /// <summary>Whether <paramref name="signature"/> (DER ECDSA over SHA-256) signs <paramref name="zip"/> with the
    /// release key <paramref name="releaseKey"/>. A malformed key or signature never verifies.</summary>
    public static bool Verify(byte[] zip, byte[] signature, string releaseKey)
    {
        try
        {
            using var key = ECDsa.Create();
            key.ImportSubjectPublicKeyInfo(Convert.FromBase64String(releaseKey), out _);
            return key.VerifyData(zip, signature, HashAlgorithmName.SHA256, DSASignatureFormat.Rfc3279DerSequence);
        }
        catch (Exception error) when (error is FormatException or CryptographicException)
        {
            return false;
        }
    }

    public static string AssetName(Architecture architecture) =>
        architecture == Architecture.Arm64 ? "Loom-windows-arm64.zip" : "Loom-windows-x64.zip";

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

    /// <summary>The newest published, non-prerelease release newer than <paramref name="current"/> that carries this
    /// machine's zip and its signature; null when this build is current.</summary>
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
            if (Url(asset) is not { } url || Url(asset + ".sig") is not { } signature) continue;
            best = new Offer(version, tag, url, signature, release.Str("body") ?? "");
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

    /// <summary>Downloads the offer and checks its signature, unpacks it, then starts the step that copies it over
    /// <paramref name="appFolder"/> after this process exits and starts <paramref name="exe"/> again. The caller quits
    /// the app next. A zip whose signature doesn't verify is deleted and nothing changes.</summary>
    public async Task StageAsync(Offer offer, string appFolder, string exe, IEnumerable<string> arguments, CancellationToken cancel = default)
    {
        if (ReleaseKey is not { } releaseKey) throw new LoomException("This build carries no release key, so it never updates itself.");
        var stage = Path.Combine(Path.GetTempPath(), "loom-update", offer.Version.ToString());
        if (Directory.Exists(stage)) Directory.Delete(stage, recursive: true);
        Directory.CreateDirectory(stage);
        var zip = Path.Combine(stage, AssetName(RuntimeInformation.ProcessArchitecture));
        var bytes = await http.GetByteArrayAsync(offer.AssetUrl, cancel);
        var signature = await http.GetByteArrayAsync(offer.SignatureUrl, cancel);
        if (!Verify(bytes, signature, releaseKey))
        {
            Directory.Delete(stage, recursive: true);
            throw new LoomException($"The update {offer.Tag} is not signed with loom's release key; nothing was changed.");
        }
        await File.WriteAllBytesAsync(zip, bytes, cancel);
        var unpacked = Path.Combine(stage, "app");
        ZipFile.ExtractToDirectory(zip, unpacked);
        if (!File.Exists(Path.Combine(unpacked, Path.GetFileName(exe))))
        {
            throw new LoomException($"The update {offer.Tag} has no {Path.GetFileName(exe)}; nothing was changed.");
        }
        var script = Path.Combine(stage, "apply.ps1");
        File.WriteAllText(script, ApplyScript());
        var start = new ProcessStartInfo("powershell.exe") { UseShellExecute = false, CreateNoWindow = true };
        foreach (var part in new[]
                 {
                     "-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File", script,
                     "-Wait", Environment.ProcessId.ToString(System.Globalization.CultureInfo.InvariantCulture),
                     "-From", unpacked, "-To", appFolder, "-Exe", exe, "-Arguments", string.Join("\u001f", arguments),
                 })
        {
            start.ArgumentList.Add(part);
        }
        Process.Start(start);
    }

    /// <summary>Waits for the app to quit, copies the new files over it, and starts it again with its arguments.</summary>
    public static string ApplyScript() => """
        param([int] $Wait, [string] $From, [string] $To, [string] $Exe, [string] $Arguments)
        $ErrorActionPreference = 'Stop'
        try { Wait-Process -Id $Wait -Timeout 60 -ErrorAction SilentlyContinue } catch { }
        Copy-Item -Path (Join-Path $From '*') -Destination $To -Recurse -Force
        $list = @($Arguments -split [char]0x1f | Where-Object { $_ -ne '' } | ForEach-Object { '"' + $_ + '"' })
        if ($list.Count -gt 0) { Start-Process -FilePath $Exe -ArgumentList $list } else { Start-Process -FilePath $Exe }
        """;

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
