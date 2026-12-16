using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text.Json;

namespace Loom.Core;

/// <summary>
/// The app updates itself from GitHub releases. A release tagged <c>windows-v1.2.3</c> carries the zipped install for
/// each machine (<c>Loom-windows-x64.zip</c>, <c>-arm64</c>: the launcher, <c>current</c> and <c>app-1.2.3\</c>) and a
/// manifest (<c>Loom-windows-release.json</c>) naming its version and each zip's SHA-256, signed with loom's release
/// key (<c>.sig</c>, ECDSA P-256 over SHA-256). The app trusts only what the signed manifest says: a version that is not
/// the one offered or no newer than this build, a machine it names no zip for, or a zip whose digest differs changes
/// nothing. A checked update unpacks into its own version folder (<see cref="Installation"/>) while this version keeps
/// running; no file of a running version is ever written. A build with no release key never updates.
/// </summary>
public sealed class Updater(string? repo, Version current, string? releaseKey = null, HttpClient? http = null)
{
    /// <summary>How long a download may go without receiving a byte; a slow but steady one never times out.</summary>
    private static readonly TimeSpan Stall = TimeSpan.FromSeconds(60);

    public const string ManifestName = "Loom-windows-release.json";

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

    /// <summary>What a signed manifest allows: the version it names (parsed, and as spelled) and the SHA-256 of this
    /// machine's zip. Refused when
    /// the signature doesn't verify, the version is no newer than <paramref name="current"/> or isn't the
    /// <paramref name="offered"/> one, or it names no zip for this machine.</summary>
    public static (Version Version, string Name, byte[] Digest) Trusted(
        byte[] manifest, byte[] signature, string releaseKey, Version current, Version offered, Architecture architecture)
    {
        if (!Verify(manifest, signature, releaseKey))
        {
            throw new LoomException("The update's manifest is not signed with loom's release key; nothing was changed.");
        }
        Version? version;
        string? name;
        string? digest;
        try
        {
            using var document = JsonDocument.Parse(manifest);
            var root = document.RootElement;
            // Exactly MAJOR.MINOR.PATCH, as release tags are, since the version folder is named after this string.
            name = root.Str("version");
            version = name is { } text && text.Split('.') is { Length: 3 } parts && parts.All(p => p.Length > 0 && p.All(char.IsAsciiDigit))
                && Version.TryParse(text, out var parsed)
                ? Normalized(parsed)
                : null;
            digest = root.TryGetProperty("assets", out var assets) && assets.ValueKind == JsonValueKind.Object
                ? assets.Str(AssetName(architecture))
                : null;
        }
        catch (JsonException)
        {
            throw new LoomException("The update's manifest can't be read; nothing was changed.");
        }
        if (version is null) throw new LoomException("The update's manifest names no MAJOR.MINOR.PATCH version; nothing was changed.");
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
        return (version, name!, Convert.FromHexString(digest));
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
        var answer = System.Text.Encoding.UTF8.GetString(await Download(http, $"https://api.github.com/repos/{Repo}/releases?per_page=30", Stall, cancel));
        using var document = JsonDocument.Parse(answer);
        return Pick(document.RootElement, current, RuntimeInformation.ProcessArchitecture);
    }

    /// <summary>Downloads the offer, checks it against its signed manifest, unpacks it beside the running version and
    /// switches the install to it on trial; the caller then restarts through the launcher. One update runs at a time.
    /// Anything that doesn't check out changes nothing.</summary>
    public async Task InstallAsync(Offer offer, Installation installation, CancellationToken cancel = default)
    {
        if (ReleaseKey is not { } releaseKey) throw new LoomException("This build carries no release key, so it never updates itself.");
        using var update = installation.TryHoldUpdate() ?? throw new LoomException("Another update of Loom is running.");
        var manifest = await Download(http, offer.ManifestUrl, Stall, cancel);
        var signature = await Download(http, offer.SignatureUrl, Stall, cancel);
        var (_, name, digest) = Trusted(manifest, signature, releaseKey, current, offer.Version, RuntimeInformation.ProcessArchitecture);
        var zip = await Download(http, offer.AssetUrl, Stall, cancel);
        await Task.Run(() => Apply(installation, zip, digest, name), cancel);
    }

    /// <summary>A whole download, given up only when <paramref name="stall"/> passes without a byte.</summary>
    internal static async Task<byte[]> Download(HttpClient http, string url, TimeSpan stall, CancellationToken cancel)
    {
        HttpResponseMessage response;
        using (var waiting = CancellationTokenSource.CreateLinkedTokenSource(cancel))
        {
            waiting.CancelAfter(stall);
            response = await http.GetAsync(url, HttpCompletionOption.ResponseHeadersRead, waiting.Token);
        }
        using var answer = response;
        answer.EnsureSuccessStatusCode();
        await using var body = await answer.Content.ReadAsStreamAsync(cancel);
        using var memory = new MemoryStream();
        var buffer = new byte[81920];
        while (true)
        {
            using var idle = CancellationTokenSource.CreateLinkedTokenSource(cancel);
            idle.CancelAfter(stall);
            var read = await body.ReadAsync(buffer, idle.Token);
            if (read == 0) return memory.ToArray();
            memory.Write(buffer, 0, read);
        }
    }

    /// <summary>Unpacks a zip whose SHA-256 is <paramref name="digest"/> into the folder of version
    /// <paramref name="name"/>, spelled as the signed manifest spells it, and switches the install to it on trial. A zip
    /// that differs is refused before anything is written.</summary>
    public static void Apply(Installation installation, byte[] zip, byte[] digest, string name)
    {
        if (!CryptographicOperations.FixedTimeEquals(SHA256.HashData(zip), digest))
        {
            throw new LoomException("The downloaded update doesn't match its signed manifest; nothing was changed.");
        }
        var folder = Installation.FolderPrefix + name;
        installation.Extract(zip, folder);
        installation.Switch(folder);
    }

    private static Version Normalized(Version version) =>
        new(version.Major, version.Minor, Math.Max(version.Build, 0), Math.Max(version.Revision, 0));

    private static HttpClient Default()
    {
        // Each download sets its own stall limit; a whole slow download is no failure.
        var client = new HttpClient { Timeout = Timeout.InfiniteTimeSpan };
        client.DefaultRequestHeaders.UserAgent.ParseAdd("loom-desktop-windows");
        client.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
        return client;
    }
}
