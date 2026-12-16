using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Loom.Core;
using Xunit;

namespace Loom.Core.Tests;

public class LaunchArgsTests
{
    [Fact]
    public void Config_and_db_take_a_path_after_them_or_after_an_equals_sign()
    {
        var launch = LaunchArgs.Parse(["--config", "a/loom.toml", "--db=b/loom.db", "--other"]);
        Assert.Equal(Path.GetFullPath("a/loom.toml"), launch.Config);
        Assert.Equal(Path.GetFullPath("b/loom.db"), launch.Database);
        Assert.True(launch.Pinned);
    }

    [Fact]
    public void No_flags_open_the_users_setup()
    {
        var launch = LaunchArgs.Parse(["--verbose"]);
        Assert.Null(launch.Config);
        Assert.Null(launch.Database);
        Assert.False(launch.Pinned);
    }

    [Theory]
    [InlineData("--db")]
    [InlineData("--db=")]
    [InlineData("--config", "--db", "x.db")]
    public void A_flag_without_a_path_stops_rather_than_fall_back_to_the_live_database(params string[] args)
    {
        var error = Assert.Throws<LoomException>(() => LaunchArgs.Parse(args));
        Assert.Contains("needs a path", error.Message);
    }

    [Fact]
    public void A_tilde_is_the_home_folder()
    {
        var launch = LaunchArgs.Parse(["--db", "~/scratch/loom.db"]);
        var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        Assert.Equal(Path.GetFullPath(Path.Combine(home, "scratch/loom.db")), launch.Database);
    }
}

public class EnvelopeTests
{
    [Fact]
    public void Ok_answers_decode_and_errors_keep_looms_words()
    {
        Assert.Equal(3, Envelope.Decode<ChangePage>("""{"ok":{"events":[],"next_seq":3,"changed":true,"has_more":false}}""").NextSeq);
        var error = Assert.Throws<LoomException>(() => Envelope.Ok("""{"error":{"code":"refused","exit":3,"message":"this action needs the desktop owner"}}"""));
        Assert.Equal("this action needs the desktop owner", error.Message);
        Assert.Equal("refused", error.Code);
    }

    [Fact]
    public void Arguments_are_snake_case()
    {
        Assert.Equal("""{"id":"x","horizon":"now"}""", Envelope.Encode(new SharedOrder("x", null, "now")));
        Assert.Equal("""{"after_seq":-1}""", Envelope.Encode(new { after_seq = -1 }));
        Assert.Equal("{}", Envelope.Encode(null));
    }
}

/// <summary>The models read every fixture of loom's desktop contract (loom/fixtures/contract).</summary>
public class ContractFixtureTests
{
    private static string Fixture(string name) => File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "contract", name));

    private static T Read<T>(string name) =>
        JsonSerializer.Deserialize<T>(Fixture(name), Envelope.Options) ?? throw new InvalidOperationException(name);

    [Fact]
    public void Shared_item()
    {
        var item = Read<SharedCard>("shared-item.json");
        Assert.StartsWith("shared:", item.Id);
        Assert.Equal("in_pr", item.Stage);
        Assert.Single(item.Comments);
        Assert.Equal("title", item.History[0].Field);
        Assert.Equal("Draft notes", Json.Text(item.History[0].Old));
        Assert.NotEmpty(item.Link);
    }

    [Fact]
    public void Github_status_repo_and_teammates()
    {
        var status = Read<GithubStatus>("github-status.json");
        Assert.True(status.Connected);
        Assert.True(status.ClientIdSet);
        var repo = Read<GithubRepo>("github-repo.json");
        Assert.Equal("acme/app", repo.FullName);
        Assert.Equal("app", repo.Key);
        var people = Read<List<Teammate>>("teammates.json");
        Assert.Equal(["Alex", "sam"], people.Select(p => p.Label));
    }

    [Fact]
    public void Changes_page()
    {
        var page = Read<ChangePage>("changes-page.json");
        Assert.Equal(13, page.NextSeq);
        Assert.True(page.Changed);
    }

    [Fact]
    public void Every_operation_the_app_calls_is_in_the_contract()
    {
        var operations = JsonSerializer.Deserialize<List<string>>(Fixture("operations.json"))!;
        string[] called =
        [
            "today.get", "agent.list", "team.list", "agent.get", "shared.list", "shared.create", "shared.order",
            "decision.answer", "settings.set", "changes.poll", "github.status", "github.connect.start",
            "github.connect.poll", "github.disconnect", "github.repos", "github.repos.pick",
        ];
        Assert.Empty(called.Except(operations));
    }
}

public class UpdaterTests
{
    [Theory]
    [InlineData("windows-v1.2.3", "1.2.3.0")]
    [InlineData("v0.4.0", "0.4.0.0")]
    [InlineData("2.0", "2.0.0.0")]
    [InlineData("v1.2.3-beta.1", "1.2.3.0")]
    public void Tags_name_versions(string tag, string version) => Assert.Equal(Version.Parse(version), Updater.TagVersion(tag));

    [Theory]
    [InlineData("nightly")]
    [InlineData("v1")]
    [InlineData("")]
    public void Other_tags_are_not_releases_of_the_app(string tag) => Assert.Null(Updater.TagVersion(tag));

    private static JsonElement Releases(string json) => JsonDocument.Parse(json).RootElement;

    private const string Listed = """
        [
          {"tag_name":"windows-v0.3.5","draft":false,"prerelease":false,"body":"no manifest",
           "assets":[{"name":"Loom-windows-x64.zip","browser_download_url":"https://example.com/0.3.5-x64.zip"}]},
          {"tag_name":"windows-v0.3.0","draft":false,"prerelease":false,"body":"three",
           "assets":[{"name":"Loom-windows-x64.zip","browser_download_url":"https://example.com/0.3.0-x64.zip"},
                     {"name":"Loom-windows-release.json","browser_download_url":"https://example.com/0.3.0.json"},
                     {"name":"Loom-windows-release.json.sig","browser_download_url":"https://example.com/0.3.0.json.sig"}]},
          {"tag_name":"windows-v0.5.0","draft":false,"prerelease":true,"body":"",
           "assets":[{"name":"Loom-windows-x64.zip","browser_download_url":"https://example.com/0.5.0-x64.zip"}]},
          {"tag_name":"windows-v0.4.0","draft":true,"prerelease":false,"body":"",
           "assets":[{"name":"Loom-windows-x64.zip","browser_download_url":"https://example.com/0.4.0-x64.zip"}]},
          {"tag_name":"windows-v0.2.0","draft":false,"prerelease":false,"body":"",
           "assets":[{"name":"Loom-windows-arm64.zip","browser_download_url":"https://example.com/0.2.0-arm64.zip"},
                     {"name":"Loom-windows-release.json","browser_download_url":"https://example.com/0.2.0.json"},
                     {"name":"Loom-windows-release.json.sig","browser_download_url":"https://example.com/0.2.0.json.sig"}]}
        ]
        """;

    [Fact]
    public void The_newest_published_release_with_this_machines_zip_and_manifest_is_offered()
    {
        var offer = Updater.Pick(Releases(Listed), new Version(0, 1, 0), Architecture.X64);
        Assert.NotNull(offer);
        Assert.Equal(new Version(0, 3, 0, 0), offer.Version);
        Assert.Equal("https://example.com/0.3.0-x64.zip", offer.AssetUrl);
        Assert.Equal("https://example.com/0.3.0.json", offer.ManifestUrl);
        Assert.Equal("https://example.com/0.3.0.json.sig", offer.SignatureUrl);
        Assert.Equal("three", offer.Notes);
    }

    [Fact]
    public void Drafts_prereleases_and_older_builds_are_never_offered()
    {
        Assert.Null(Updater.Pick(Releases(Listed), new Version(0, 3, 0), Architecture.X64));
        var arm = Updater.Pick(Releases(Listed), new Version(0, 1, 0), Architecture.Arm64);
        Assert.Equal(new Version(0, 2, 0, 0), arm?.Version);
    }

    private static readonly ECDsa Release = ECDsa.Create(ECCurve.NamedCurves.nistP256);
    private static string ReleaseKey => Convert.ToBase64String(Release.ExportSubjectPublicKeyInfo());

    private static byte[] Sign(ECDsa by, byte[] data) =>
        by.SignData(data, HashAlgorithmName.SHA256, DSASignatureFormat.Rfc3279DerSequence);

    private static byte[] Manifest(string version, byte[] zip) => JsonSerializer.SerializeToUtf8Bytes(new
    {
        version,
        assets = new Dictionary<string, string> { ["Loom-windows-x64.zip"] = Convert.ToHexString(SHA256.HashData(zip)) },
    });

    private static byte[] Zip(params (string Name, string Text)[] files)
    {
        using var memory = new MemoryStream();
        using (var archive = new ZipArchive(memory, ZipArchiveMode.Create, leaveOpen: true))
        {
            foreach (var (name, text) in files)
            {
                using var entry = archive.CreateEntry(name).Open();
                entry.Write(Encoding.UTF8.GetBytes(text));
            }
        }
        return memory.ToArray();
    }

    [Fact]
    public void Only_data_signed_with_the_release_key_verifies()
    {
        using var other = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var data = Encoding.UTF8.GetBytes("the manifest");
        Assert.True(Updater.Verify(data, Sign(Release, data), ReleaseKey));
        Assert.False(Updater.Verify(Encoding.UTF8.GetBytes("the manifest, changed"), Sign(Release, data), ReleaseKey));
        Assert.False(Updater.Verify(data, Sign(other, data), ReleaseKey), "another key's signature");
        Assert.False(Updater.Verify(data, [1, 2, 3], ReleaseKey), "a malformed signature");
        Assert.False(Updater.Verify(data, Sign(Release, data), "not a key"));
    }

    [Fact]
    public void The_signed_manifest_alone_says_the_version_and_the_zip()
    {
        var zip = Zip(("Loom.exe", "new"));
        var manifest = Manifest("2.0.0", zip);
        var (one, two) = (new Version(1, 0, 0), new Version(2, 0, 0));
        var (version, digest) = Updater.Trusted(manifest, Sign(Release, manifest), ReleaseKey, one, two, Architecture.X64);
        Assert.Equal(new Version(2, 0, 0, 0), version);
        Assert.Equal(SHA256.HashData(zip), digest);
        // An older signed build offered under a newer tag is refused by its own signed version.
        var older = Manifest("0.9.0", zip);
        Assert.Throws<LoomException>(() => Updater.Trusted(older, Sign(Release, older), ReleaseKey, one, two, Architecture.X64));
        Assert.Throws<LoomException>(() => Updater.Trusted(manifest, Sign(Release, older), ReleaseKey, one, two, Architecture.X64));
        Assert.Throws<LoomException>(() => Updater.Trusted(manifest, Sign(Release, manifest), ReleaseKey, one, two, Architecture.Arm64));
        // A signed build newer than this one but not the version offered (an old release served under the newest tag).
        var stale = Manifest("1.5.0", zip);
        Assert.Throws<LoomException>(() => Updater.Trusted(stale, Sign(Release, stale), ReleaseKey, one, two, Architecture.X64));
    }

    [Fact]
    public async Task A_build_without_a_release_key_never_updates()
    {
        var updater = new Updater("acme/loom", new Version(1, 0, 0), releaseKey: " ");
        Assert.False(updater.Enabled);
        Assert.Null(await updater.CheckAsync());
        var offer = new Updater.Offer(new Version(2, 0, 0), "windows-v2.0.0", "https://example.com/a.zip", "https://example.com/m.json", "https://example.com/m.json.sig", "");
        await Assert.ThrowsAsync<LoomException>(() => updater.InstallAsync(offer, new Installation(Path.GetTempPath()), []));
    }

    [Fact]
    public async Task A_build_without_a_release_source_never_checks()
    {
        var updater = new Updater("  ", new Version(1, 0, 0));
        Assert.False(updater.Enabled);
        Assert.Null(await updater.CheckAsync());
    }
}

/// <summary>The real loom_ffi library, on a scratch database (it runs in CI, where the library is built first; a
/// machine without it skips these unless LOOM_FFI_REQUIRED=1).</summary>
public class NativeTests
{
    private static bool Available()
    {
        var names = new[] { "loom_ffi.dll", "libloom_ffi.so", "libloom_ffi.dylib" };
        var present = names.Any(name => File.Exists(Path.Combine(AppContext.BaseDirectory, name)));
        if (!present && Environment.GetEnvironmentVariable("LOOM_FFI_REQUIRED") == "1")
        {
            throw new InvalidOperationException("LOOM_FFI_REQUIRED=1 but loom_ffi was not copied beside the tests");
        }
        return present;
    }

    private static (string Config, string Database) Scratch()
    {
        var folder = Path.Combine(Path.GetTempPath(), $"loom-win-core-{Guid.NewGuid():N}");
        Directory.CreateDirectory(folder);
        var config = Path.Combine(folder, "loom.toml");
        File.Copy(Path.Combine(AppContext.BaseDirectory, "test-loom.toml"), config);
        return (config, Path.Combine(folder, "loom.db"));
    }

    [Fact]
    public void Launch_paths_pin_the_database_and_refuse_config_alone()
    {
        if (!Available()) return;
        var (config, database) = Scratch();
        var paths = Envelope.Ok(Native.Paths(config, database));
        Assert.Equal(database, paths.Str("database"));
        Assert.True(paths.Bool("pinned"));
        var refused = Assert.Throws<LoomException>(() => Envelope.Ok(Native.Paths(config, null)));
        Assert.Contains("--db", refused.Message);
    }

    [Fact]
    public void A_scratch_database_opens_answers_today_and_polls_changes()
    {
        if (!Available()) return;
        Environment.SetEnvironmentVariable("LOOM_OWNER_PROOF", "off");
        var (config, database) = Scratch();
        using var core = DesktopCore.Open(new LaunchArgs(config, database));
        Assert.Equal(database, core.DatabasePath);
        var today = core.Call<TodaySnapshot>("today.get");
        Assert.False(string.IsNullOrEmpty(today.Date));
        Assert.Empty(core.Call<List<AgentCard>>("agent.list", new { done = false }));
        var start = core.Poll(-1);
        Assert.True(start.NextSeq >= 0);
        Assert.False(core.Poll(start.NextSeq).HasMore);
        var unknown = Assert.Throws<LoomException>(() => core.Call("no.such.operation"));
        Assert.Contains("unknown desktop operation", unknown.Message);
        var status = core.Call<GithubStatus>("github.status");
        Assert.False(string.IsNullOrEmpty(status.Host));
    }

    [Fact]
    public void The_owner_window_can_be_set_and_cleared()
    {
        if (!Available()) return;
        DesktopCore.SetOwnerWindow(42);
        DesktopCore.SetOwnerWindow(0);
    }
}

public class ItemLinkTests
{
    [Fact]
    public void An_item_link_names_a_shared_item()
    {
        Assert.Equal("shared:01ARZ3NDEKTSV4RRFFQ69G5FAV", ItemLink.SharedId("loom://item/shared:01ARZ3NDEKTSV4RRFFQ69G5FAV"));
        Assert.Equal("shared:01ARZ3NDEKTSV4RRFFQ69G5FAV", ItemLink.FromArguments(["--db", "x", "loom://item/shared:01arz3ndektsv4rrffq69g5fav/"]));
    }

    [Theory]
    [InlineData("loom://item/shared:01ARZ3NDEKTSV4RRFFQ69G5FA")]
    [InlineData("loom://item/shared:01ARZ3NDEKTSV4RRFFQ69G5FAV?x=1")]
    [InlineData("loom://item/../shared:01ARZ3NDEKTSV4RRFFQ69G5FAV")]
    [InlineData("https://hub.example/hub/open/shared:01ARZ3NDEKTSV4RRFFQ69G5FAV")]
    [InlineData("loom://item/TEAM-1")]
    public void Anything_else_opens_nothing(string link) => Assert.Null(ItemLink.SharedId(link));
}

public class InstallationTests
{
    private static Installation Installed(string version = "1.0.0")
    {
        var root = Path.Combine(Path.GetTempPath(), $"loom-install-{Guid.NewGuid():N}");
        Directory.CreateDirectory(Path.Combine(root, "app-" + version));
        File.WriteAllText(Path.Combine(root, "app-" + version, Installation.Exe), "running " + version);
        var installation = new Installation(root);
        installation.Write(new Installation.State("app-" + version, null, Trial: false));
        return installation;
    }

    private static byte[] Zip(params (string Name, string Text)[] files)
    {
        using var memory = new MemoryStream();
        using (var archive = new ZipArchive(memory, ZipArchiveMode.Create, leaveOpen: true))
        {
            foreach (var (name, text) in files)
            {
                using var entry = archive.CreateEntry(name).Open();
                entry.Write(Encoding.UTF8.GetBytes(text));
            }
        }
        return memory.ToArray();
    }

    private static string[] Folders(Installation installation) =>
        Directory.EnumerateDirectories(installation.Root).Select(Path.GetFileName).Order().ToArray()!;

    [Fact]
    public void An_update_unpacks_beside_the_running_version_and_never_into_it()
    {
        var installation = Installed();
        var zip = Zip(("Loom.exe", "launcher"), ("app-2.0.0/Loom.exe", "new"), ("app-2.0.0/lib/core.dll", "core"));
        Updater.Apply(installation, zip, SHA256.HashData(zip), new Version(2, 0, 0));
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: true), installation.Read());
        Assert.Equal("new", File.ReadAllText(Path.Combine(installation.Folder("app-2.0.0"), "Loom.exe")));
        Assert.Equal("core", File.ReadAllText(Path.Combine(installation.Folder("app-2.0.0"), "lib", "core.dll")));
        Assert.Equal("running 1.0.0", File.ReadAllText(Path.Combine(installation.Folder("app-1.0.0"), "Loom.exe")));
        Directory.Delete(installation.Root, recursive: true);
    }

    [Fact]
    public void An_unpacking_cut_off_part_way_leaves_the_current_version_as_it_was()
    {
        var installation = Installed();
        var zip = Zip(("app-2.0.0/Loom.exe", "new"), ("app-2.0.0/../../outside.txt", "x"));
        Assert.Throws<LoomException>(() => Updater.Apply(installation, zip, SHA256.HashData(zip), new Version(2, 0, 0)));
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        Assert.Equal(["app-1.0.0"], Folders(installation));
        // A crash leaves a half-unpacked folder: it runs nothing, and the next good start removes it.
        Directory.CreateDirectory(installation.Folder("app-2.0.0.partial-0123"));
        installation.Confirm();
        Assert.Equal(["app-1.0.0"], Folders(installation));
        Assert.Equal("running 1.0.0", File.ReadAllText(Path.Combine(installation.Folder("app-1.0.0"), "Loom.exe")));
        Directory.Delete(installation.Root, recursive: true);
    }

    [Fact]
    public void A_signature_or_digest_that_differs_is_refused_before_anything_is_unpacked()
    {
        var installation = Installed();
        var zip = Zip(("app-2.0.0/Loom.exe", "new"));
        Assert.Throws<LoomException>(() => Updater.Apply(installation, zip, SHA256.HashData(Zip(("app-2.0.0/Loom.exe", "other"))), new Version(2, 0, 0)));
        Assert.Equal(["app-1.0.0"], Folders(installation));
        using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        using var other = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var manifest = Encoding.UTF8.GetBytes("{}");
        var signature = other.SignData(manifest, HashAlgorithmName.SHA256, DSASignatureFormat.Rfc3279DerSequence);
        Assert.Throws<LoomException>(() => Updater.Trusted(manifest, signature, Convert.ToBase64String(key.ExportSubjectPublicKeyInfo()),
            new Version(1, 0, 0), new Version(2, 0, 0), Architecture.X64));
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        Directory.Delete(installation.Root, recursive: true);
    }

    [Fact]
    public void The_pointer_switches_in_one_rename()
    {
        var installation = Installed();
        Directory.CreateDirectory(installation.Folder("app-2.0.0"));
        // A switch cut off before its rename leaves only its temporary file: the pointer is the old one, whole.
        File.WriteAllText(Path.Combine(installation.Root, Installation.Pointer + ".tmp"), "app-2.0");
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        installation.Switch("app-2.0.0");
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: true), installation.Read());
        Assert.False(File.Exists(Path.Combine(installation.Root, Installation.Pointer + ".tmp")));
        Directory.Delete(installation.Root, recursive: true);
    }

    private sealed class Fake(Action? onStart = null, bool exits = false) : Installation.IRunning
    {
        public bool Killed { get; private set; }
        public bool HasExited => exits || Killed;
        public void Kill() => Killed = true;
        public Fake Started() { onStart?.Invoke(); return this; }
    }

    private static Installation OnTrial()
    {
        var installation = Installed();
        Directory.CreateDirectory(installation.Folder("app-2.0.0"));
        installation.Switch("app-2.0.0");
        return installation;
    }

    [Fact]
    public void A_new_version_that_exits_before_a_good_start_is_switched_back()
    {
        var installation = OnTrial();
        var started = new List<string>();
        var left = installation.Launch(exe => { started.Add(Path.GetFileName(Path.GetDirectoryName(exe))!); return new Fake(exits: true); },
            TimeSpan.FromSeconds(5), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-1.0.0", left);
        Assert.Equal(["app-2.0.0", "app-1.0.0"], started);
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        Directory.Delete(installation.Root, recursive: true);
    }

    [Fact]
    public void A_new_version_that_never_reports_in_is_stopped_and_switched_back()
    {
        var installation = OnTrial();
        var hung = new Fake();
        var left = installation.Launch(exe => exe.Contains("app-2.0.0") ? hung : new Fake(), TimeSpan.FromMilliseconds(200), TimeSpan.FromMilliseconds(10));
        Assert.True(hung.Killed);
        Assert.Equal("app-1.0.0", left);
        Directory.Delete(installation.Root, recursive: true);
    }

    [Fact]
    public void A_new_version_that_starts_well_stays_and_old_versions_go()
    {
        var installation = OnTrial();
        Directory.CreateDirectory(installation.Folder("app-0.9.0"));
        var left = installation.Launch(_ => new Fake(onStart: installation.Confirm).Started(), TimeSpan.FromSeconds(5), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-2.0.0", left);
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: false), installation.Read());
        Assert.Equal(["app-1.0.0", "app-2.0.0"], Folders(installation));
        Directory.Delete(installation.Root, recursive: true);
    }

    [Fact]
    public async Task A_second_app_and_a_second_update_are_refused()
    {
        var installation = Installed();
        using (var first = installation.TryHoldInstance(TimeSpan.Zero))
        {
            Assert.NotNull(first);
            Assert.Null(installation.TryHoldInstance(TimeSpan.FromMilliseconds(300)));
        }
        Assert.NotNull(installation.TryHoldInstance(TimeSpan.Zero));
        using var update = installation.TryHoldUpdate();
        Assert.NotNull(update);
        Assert.Null(installation.TryHoldUpdate());
        using var release = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var updater = new Updater("acme/loom", new Version(1, 0, 0), Convert.ToBase64String(release.ExportSubjectPublicKeyInfo()));
        var offer = new Updater.Offer(new Version(2, 0, 0), "windows-v2.0.0", "https://example.invalid/a.zip", "https://example.invalid/m.json", "https://example.invalid/m.json.sig", "");
        var refused = await Assert.ThrowsAsync<LoomException>(() => updater.InstallAsync(offer, installation, []));
        Assert.Contains("Another update", refused.Message);
        Directory.Delete(installation.Root, recursive: true);
    }

    [Fact]
    public void Only_a_version_folder_beside_a_pointer_is_an_installed_app()
    {
        var installation = Installed();
        Assert.Equal(installation.Root, Installation.Of(installation.Folder("app-1.0.0"))?.Root);
        Assert.Null(Installation.Of(installation.Root));
        Assert.Null(Installation.Of(Path.GetTempPath()));
        Directory.Delete(installation.Root, recursive: true);
    }
}
