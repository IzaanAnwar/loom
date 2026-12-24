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
    public void Item_ids_of_two_keys_read_as_given()
    {
        var cards = Read<List<AgentCard>>("agent-cards.json");
        Assert.Equal(["ITEM-12", "OPS-3"], cards.Select(c => c.Id));
        Assert.Equal("ITEM-12", cards[1].ParentId);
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
            "today.get", "agent.list", "agent.link", "team.list", "agent.get", "shared.list", "shared.create", "shared.order",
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
        var (version, name, digest) = Updater.Trusted(manifest, Sign(Release, manifest), ReleaseKey, one, two, Architecture.X64);
        Assert.Equal(new Version(2, 0, 0, 0), version);
        Assert.Equal("2.0.0", name);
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
        await Assert.ThrowsAsync<LoomException>(() => updater.InstallAsync(offer, new Installation(Path.GetTempPath())));
    }

    [Theory]
    [InlineData("2.0")]
    [InlineData("2.0.0.1")]
    [InlineData("2.0.0-beta")]
    [InlineData(" 2.0.0")]
    public void A_version_other_than_major_minor_patch_is_refused(string spelled)
    {
        // The version folder is named after the signed version, so only the spelling release tags have is taken.
        var manifest = Manifest(spelled, Zip(("Loom.exe", "new")));
        Assert.Throws<LoomException>(() =>
            Updater.Trusted(manifest, Sign(Release, manifest), ReleaseKey, new Version(1, 0, 0), new Version(2, 0, 0), Architecture.X64));
    }

    [Fact]
    public async Task A_slow_download_that_keeps_coming_finishes_and_a_stalled_one_gives_up()
    {
        using var steady = new HttpClient(new Serve(() => new Trickle(8, TimeSpan.FromMilliseconds(100))));
        var body = await Updater.Download(steady, "https://example.invalid/a.zip", TimeSpan.FromMilliseconds(400), CancellationToken.None);
        Assert.Equal(8, body.Length);
        using var stalled = new HttpClient(new Serve(() => new Trickle(2, TimeSpan.FromSeconds(5))));
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() =>
            Updater.Download(stalled, "https://example.invalid/a.zip", TimeSpan.FromMilliseconds(200), CancellationToken.None));
    }

    private sealed class Serve(Func<Stream> body) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancel) =>
            Task.FromResult(new HttpResponseMessage(System.Net.HttpStatusCode.OK) { Content = new StreamContent(body()) });
    }

    /// <summary>A body that sends one byte per gap.</summary>
    private sealed class Trickle(int bytes, TimeSpan gap) : Stream
    {
        private int sent;

        public override async ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancel = default)
        {
            if (sent == bytes) return 0;
            await Task.Delay(gap, cancel);
            buffer.Span[0] = (byte)++sent;
            return 1;
        }

        public override Task<int> ReadAsync(byte[] buffer, int offset, int count, CancellationToken cancel) =>
            ReadAsync(buffer.AsMemory(offset, count), cancel).AsTask();

        public override int Read(byte[] buffer, int offset, int count) => ReadAsync(buffer, offset, count, default).GetAwaiter().GetResult();
        public override bool CanRead => true;
        public override bool CanSeek => false;
        public override bool CanWrite => false;
        public override long Length => throw new NotSupportedException();
        public override long Position { get => throw new NotSupportedException(); set => throw new NotSupportedException(); }
        public override void Flush() { }
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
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
        Assert.Empty(core.Call<AgentBoard>("agent.list", new { done = false }).Items);
        Assert.Empty(today.Cards);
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

    [Fact]
    public void Every_link_the_app_copies_opens_what_it_names()
    {
        Assert.Equal(new ItemLink.Target(ItemLink.Kinds.Shared, "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV"), ItemLink.Parse("loom://work/shared:01arz3ndektsv4rrffq69g5fav"));
        Assert.Equal(new ItemLink.Target(ItemLink.Kinds.Work, "LM-212"), ItemLink.Parse("loom://work/lm-212/"));
        Assert.Equal(new ItemLink.Target(ItemLink.Kinds.Decision, "D-1712"), ItemLink.Parse("loom://decision/D-1712"));
        Assert.Equal(new ItemLink.Target(ItemLink.Kinds.Session, "Kaze/builder-2"), ItemLink.Parse("loom://session/Kaze/builder-2"));
        Assert.Equal(new ItemLink.Target(ItemLink.Kinds.Place, "agents"), ItemLink.Parse("loom://Agents"));
        Assert.Equal(new ItemLink.Target(ItemLink.Kinds.Settings, "settings"), ItemLink.Parse("loom://settings"));
        Assert.Equal(ItemLink.Kinds.Work, ItemLink.TargetFromArguments(["--db", "x", "loom://work/ENG-1"])!.Kind);
    }

    [Theory]
    [InlineData("loom://work/ENG-1?x=1")]
    [InlineData("loom://work/../ENG-1")]
    [InlineData("loom://session/../etc")]
    [InlineData("loom://session/a..b")]
    [InlineData("loom://decision/1712")]
    [InlineData("loom://nowhere")]
    [InlineData("https://hub.example/work/ENG-1")]
    public void A_malformed_link_opens_nothing(string link) => Assert.Null(ItemLink.Parse(link));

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
        var installation = new Installation(root, Locks(root));
        installation.Write(new Installation.State("app-" + version, null, Trial: false));
        return installation;
    }

    /// <summary>Where a test install keeps its lock and start files, apart from the user's real ones.</summary>
    private static string Locks(string root) => root + "-locks";

    private static void Remove(Installation installation)
    {
        Directory.Delete(installation.Root, recursive: true);
        if (Directory.Exists(Locks(installation.Root))) Directory.Delete(Locks(installation.Root), recursive: true);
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

    private static string FolderOf(string exe) => Path.GetFileName(Path.GetDirectoryName(exe))!;

    [Fact]
    public void An_update_unpacks_beside_the_running_version_and_never_into_it()
    {
        var installation = Installed();
        var zip = Zip(("Loom.exe", "launcher"), ("app-2.0.0/Loom.exe", "new"), ("app-2.0.0/lib/core.dll", "core"));
        Updater.Apply(installation, zip, SHA256.HashData(zip), "2.0.0");
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: true), installation.Read());
        Assert.Equal("new", File.ReadAllText(Path.Combine(installation.Folder("app-2.0.0"), "Loom.exe")));
        Assert.Equal("core", File.ReadAllText(Path.Combine(installation.Folder("app-2.0.0"), "lib", "core.dll")));
        Assert.Equal("running 1.0.0", File.ReadAllText(Path.Combine(installation.Folder("app-1.0.0"), "Loom.exe")));
        Remove(installation);
    }

    [Fact]
    public void An_unpacking_cut_off_part_way_leaves_the_current_version_as_it_was()
    {
        var installation = Installed();
        var zip = Zip(("app-2.0.0/Loom.exe", "new"), ("app-2.0.0/../../outside.txt", "x"));
        Assert.Throws<LoomException>(() => Updater.Apply(installation, zip, SHA256.HashData(zip), "2.0.0"));
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        Assert.Equal(["app-1.0.0"], Folders(installation));
        // A crash leaves a half-unpacked folder: it runs nothing, and the next clean-up removes it.
        Directory.CreateDirectory(installation.Folder("app-2.0.0.partial-0123"));
        installation.CleanUp();
        Assert.Equal(["app-1.0.0"], Folders(installation));
        Assert.Equal("running 1.0.0", File.ReadAllText(Path.Combine(installation.Folder("app-1.0.0"), "Loom.exe")));
        Remove(installation);
    }

    [Fact]
    public void A_signature_or_digest_that_differs_is_refused_before_anything_is_unpacked()
    {
        var installation = Installed();
        var zip = Zip(("app-2.0.0/Loom.exe", "new"));
        Assert.Throws<LoomException>(() => Updater.Apply(installation, zip, SHA256.HashData(Zip(("app-2.0.0/Loom.exe", "other"))), "2.0.0"));
        Assert.Equal(["app-1.0.0"], Folders(installation));
        using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        using var other = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var manifest = Encoding.UTF8.GetBytes("{}");
        var signature = other.SignData(manifest, HashAlgorithmName.SHA256, DSASignatureFormat.Rfc3279DerSequence);
        Assert.Throws<LoomException>(() => Updater.Trusted(manifest, signature, Convert.ToBase64String(key.ExportSubjectPublicKeyInfo()),
            new Version(1, 0, 0), new Version(2, 0, 0), Architecture.X64));
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        Remove(installation);
    }

    [Fact]
    public void The_pointer_switches_in_one_rename_and_says_its_format()
    {
        var installation = Installed();
        Directory.CreateDirectory(installation.Folder("app-2.0.0"));
        installation.Switch("app-2.0.0");
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: true), installation.Read());
        var pointer = Path.Combine(installation.Root, Installation.Pointer);
        Assert.Equal("loom-current 1\napp-2.0.0\napp-1.0.0\ntrial\n", File.ReadAllText(pointer));
        Assert.Empty(Directory.GetFiles(installation.Root, "*.tmp"));
        // A pointer in a format this build doesn't know names nothing it can run.
        File.WriteAllText(pointer, "loom-current 2\napp-2.0.0\n\n\n");
        Assert.Null(installation.Read());
        File.WriteAllText(pointer, "app-2.0.0\n\n\n");
        Assert.Null(installation.Read());
        Remove(installation);
    }

    [Fact]
    public async Task The_pointer_is_replaced_while_another_writer_or_a_scanner_holds_files_up()
    {
        var installation = Installed();
        // Another writer part way through its own switch: each writer has its own temporary file.
        using (new FileStream(Path.Combine(installation.Root, Installation.Pointer + ".tmp"), FileMode.Create, FileAccess.Write, FileShare.None))
        {
            installation.Write(new Installation.State("app-1.0.0", null, Trial: false));
        }
        // The replace is held up for a moment (a reader without share-delete, or a scanner): it is tried again.
        var pointer = Path.Combine(installation.Root, Installation.Pointer);
        File.Delete(pointer);
        Directory.CreateDirectory(pointer);
        File.WriteAllText(Path.Combine(pointer, "held"), "");
        var letGo = Task.Delay(300).ContinueWith(_ => Directory.Delete(pointer, recursive: true));
        installation.Write(new Installation.State("app-1.0.0", null, Trial: false));
        await letGo;
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        Remove(installation);
    }

    [Fact]
    public async Task An_unpacked_folder_is_moved_into_place_once_a_scanner_lets_go()
    {
        var installation = Installed();
        var target = installation.Folder("app-2.0.0");
        File.WriteAllText(target, "held");
        var letGo = Task.Delay(300).ContinueWith(_ => File.Delete(target));
        var zip = Zip(("app-2.0.0/Loom.exe", "new"));
        Updater.Apply(installation, zip, SHA256.HashData(zip), "2.0.0");
        await letGo;
        Assert.Equal("new", File.ReadAllText(Path.Combine(target, "Loom.exe")));
        Remove(installation);
    }

    private sealed class Fake(Action? onStart = null, bool exits = false, Action? onKill = null) : Installation.IRunning
    {
        public bool Killed { get; private set; }
        public bool Waited { get; private set; }
        public bool HasExited => exits || Waited;

        public void Kill()
        {
            Killed = true;
            onKill?.Invoke();
        }

        public bool WaitForExit(TimeSpan wait) => Waited = Killed;

        public Fake Started()
        {
            onStart?.Invoke();
            return this;
        }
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
        var left = installation.Launch(exe => { started.Add(FolderOf(exe)); return new Fake(exits: true); },
            TimeSpan.FromSeconds(5), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-1.0.0", left);
        Assert.Equal(["app-2.0.0", "app-1.0.0"], started);
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        Remove(installation);
    }

    [Fact]
    public void A_new_version_that_cannot_start_is_switched_back()
    {
        var installation = OnTrial();
        var started = new List<string>();
        var left = installation.Launch(exe =>
        {
            if (FolderOf(exe) == "app-2.0.0") throw new System.ComponentModel.Win32Exception("quarantined");
            started.Add(FolderOf(exe));
            return new Fake();
        }, TimeSpan.FromSeconds(5), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-1.0.0", left);
        Assert.Equal(["app-1.0.0"], started);
        Assert.Equal(new Installation.State("app-1.0.0", null, Trial: false), installation.Read());
        // A version past its trial whose exe can no longer start falls back the same way.
        installation.Switch("app-2.0.0");
        Assert.True(installation.Confirm("app-2.0.0"));
        left = installation.Launch(exe => FolderOf(exe) == "app-2.0.0" ? throw new IOException("gone") : new Fake(),
            TimeSpan.FromSeconds(5), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-1.0.0", left);
        Assert.Equal("app-1.0.0", installation.Read()?.Active);
        Remove(installation);
    }

    [Fact]
    public void A_new_version_that_never_reports_in_is_stopped_and_switched_back()
    {
        var installation = OnTrial();
        var hung = new Fake();
        var left = installation.Launch(exe => exe.Contains("app-2.0.0") ? hung : new Fake(), TimeSpan.FromMilliseconds(200), TimeSpan.FromMilliseconds(10));
        Assert.True(hung.Killed);
        Assert.Equal("app-1.0.0", left);
        Remove(installation);
    }

    [Fact]
    public void A_stopped_version_has_let_go_of_the_install_before_the_one_before_it_starts()
    {
        var installation = OnTrial();
        // The stopped version's process takes a moment to end and close its lock.
        var dying = installation.TryHoldInstance(TimeSpan.Zero)!;
        var hung = new Fake(onKill: () => Task.Delay(300).ContinueWith(_ => dying.Dispose()));
        var previousFound = "";
        installation.Launch(exe =>
        {
            if (FolderOf(exe) == "app-2.0.0") return hung;
            using var free = installation.TryHoldInstance(TimeSpan.Zero);
            previousFound = $"waited {hung.Waited}, install free {free is not null}";
            return new Fake();
        }, TimeSpan.FromMilliseconds(100), TimeSpan.FromMilliseconds(10));
        Assert.Equal("waited True, install free True", previousFound);
        Remove(installation);
    }

    [Fact]
    public void A_new_version_that_reported_its_start_is_watched_past_the_start_deadline()
    {
        var installation = OnTrial();
        // A slow first open (a cold start, a large database) reports in, then shows its window later.
        Fake? running = null;
        var left = installation.Launch(exe =>
        {
            installation.ReportStarted("app-2.0.0");
            _ = Task.Delay(500).ContinueWith(_ => installation.Confirm("app-2.0.0"));
            return running = new Fake();
        }, TimeSpan.FromMilliseconds(100), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-2.0.0", left);
        Assert.False(running!.Killed);
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: false), installation.Read());
        Remove(installation);
    }

    [Fact]
    public void A_new_version_that_starts_well_stays_and_old_versions_go_after()
    {
        var installation = OnTrial();
        Directory.CreateDirectory(installation.Folder("app-0.9.0"));
        var left = installation.Launch(_ => new Fake(onStart: () => installation.Confirm("app-2.0.0")).Started(),
            TimeSpan.FromSeconds(5), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-2.0.0", left);
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: false), installation.Read());
        // Ending the trial removes nothing; the clean-up after it does.
        Assert.Equal(["app-0.9.0", "app-1.0.0", "app-2.0.0"], Folders(installation));
        installation.CleanUp();
        Assert.Equal(["app-1.0.0", "app-2.0.0"], Folders(installation));
        Remove(installation);
    }

    [Fact]
    public void Only_the_version_on_trial_can_end_its_trial()
    {
        var installation = OnTrial();
        // The version before it, started directly while no launcher watches, vouches for nothing.
        Assert.False(installation.Confirm("app-1.0.0"));
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: true), installation.Read());
        installation.CleanUp();
        Assert.Equal(["app-1.0.0", "app-2.0.0"], Folders(installation));
        Assert.True(installation.Confirm("app-2.0.0"));
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: false), installation.Read());
        Remove(installation);
    }

    [Fact]
    public void An_older_version_started_directly_is_not_the_one_to_run()
    {
        var installation = OnTrial();
        Assert.True(installation.Confirm("app-2.0.0"));
        Assert.False(installation.IsActive("app-1.0.0"));
        Assert.True(installation.IsActive("app-2.0.0"));
        Remove(installation);
    }

    [Fact]
    public void The_launcher_starts_a_version_with_its_arguments_in_the_callers_working_directory()
    {
        var start = Installation.StartInfo(Path.Combine("root", "app-2.0.0", "Loom.exe"), ["--db", "scratch.db"]);
        Assert.Equal("", start.WorkingDirectory);
        Assert.Equal(["--db", "scratch.db"], start.ArgumentList);
        Assert.False(start.UseShellExecute);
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
        var refused = await Assert.ThrowsAsync<LoomException>(() => updater.InstallAsync(offer, installation));
        Assert.Contains("Another update", refused.Message);
        Remove(installation);
    }

    [Fact]
    public async Task A_second_start_hands_its_arguments_to_the_running_app()
    {
        var installation = Installed();
        const string link = "loom://item/shared:01JQ0000000000000000000000";
        Assert.Equal(InstanceChannel.Handoff.NoneRunning, InstanceChannel.ForwardIfRunning(installation, [link], TimeSpan.FromSeconds(5)));
        using var running = InstanceChannel.HoldOrForward(installation, [], TimeSpan.FromSeconds(1));
        Assert.NotNull(running);
        // Held while still opening (or closing), with no one answering yet: the second start starts nothing.
        Assert.Equal(InstanceChannel.Handoff.NoAnswer, InstanceChannel.ForwardIfRunning(installation, [link], TimeSpan.FromMilliseconds(300)));
        var received = new TaskCompletionSource<string[]>();
        using (InstanceChannel.Listen(installation, args => received.TrySetResult(args)))
        {
            Assert.Null(InstanceChannel.HoldOrForward(installation, ["--theme", "dark", link], TimeSpan.FromSeconds(5)));
            Assert.Equal(["--theme", "dark", link], await received.Task.WaitAsync(TimeSpan.FromSeconds(5)));
        }
        Remove(installation);
    }

    [Fact]
    public void An_install_in_a_folder_it_cannot_write_still_runs_and_does_not_update()
    {
        if (OperatingSystem.IsWindows()) return;
        var installation = Installed();
        var root = installation.Root;
        File.SetUnixFileMode(root, UnixFileMode.UserRead | UnixFileMode.UserExecute);
        try
        {
            var installed = Installation.Of(installation.Folder("app-1.0.0"), Locks(root))!;
            using var instance = installed.TryHoldInstance(TimeSpan.Zero);
            Assert.NotNull(instance);
            Assert.False(installed.CanUpdate());
        }
        finally
        {
            File.SetUnixFileMode(root, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        }
        Assert.True(installation.CanUpdate());
        Remove(installation);
    }

    [Fact]
    public void An_install_is_the_same_spelled_with_or_without_a_trailing_separator()
    {
        var installation = Installed();
        var launcher = new Installation(installation.Root + Path.DirectorySeparatorChar);
        var app = Installation.Of(installation.Folder("app-1.0.0"))!;
        Assert.Equal(app.Root, launcher.Root);
        Assert.Equal(app.Key, launcher.Key);
        Remove(installation);
    }

    [Fact]
    public void The_launcher_sees_the_start_the_app_reports_from_its_own_folder()
    {
        var installation = OnTrial();
        // As installed: the launcher from its exe's folder (trailing separator), the app from its version folder.
        var launcher = new Installation(installation.Root + Path.DirectorySeparatorChar, Locks(installation.Root));
        var app = Installation.Of(installation.Folder("app-2.0.0"), Locks(installation.Root))!;
        Fake? running = null;
        var left = launcher.Launch(exe =>
        {
            app.ReportStarted("app-2.0.0");
            _ = Task.Delay(500).ContinueWith(_ => app.Confirm("app-2.0.0"));
            return running = new Fake();
        }, TimeSpan.FromMilliseconds(100), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-2.0.0", left);
        Assert.False(running!.Killed);
        Remove(installation);
    }

    [Fact]
    public void A_second_start_that_loses_the_install_to_the_version_on_trial_changes_nothing()
    {
        var installation = OnTrial();
        // The version on trial runs, has reported its start and holds the install; its window is still minutes away.
        var app = Installation.Of(installation.Folder("app-2.0.0"), Locks(installation.Root))!;
        using var first = app.TryHoldInstance(TimeSpan.Zero);
        app.ReportStarted("app-2.0.0");
        var started = new List<string>();
        var left = installation.Launch(exe => { started.Add(FolderOf(exe)); return new Fake(exits: true); },
            TimeSpan.FromSeconds(5), TimeSpan.FromMilliseconds(10));
        Assert.Equal("app-2.0.0", left);
        Assert.Equal(["app-2.0.0"], started);
        Assert.Equal(new Installation.State("app-2.0.0", "app-1.0.0", Trial: true), installation.Read());
        Remove(installation);
    }

    [Fact]
    public void Clean_up_waits_for_an_update_that_is_running()
    {
        var installation = Installed();
        Directory.CreateDirectory(installation.Folder("app-2.0.0.partial-0123"));
        using (installation.TryHoldUpdate())
        {
            installation.CleanUp();
            Assert.Equal(["app-1.0.0", "app-2.0.0.partial-0123"], Folders(installation));
        }
        installation.CleanUp();
        Assert.Equal(["app-1.0.0"], Folders(installation));
        Remove(installation);
    }

    [Fact]
    public async Task A_sender_that_sends_too_much_is_dropped_and_the_app_keeps_listening()
    {
        var installation = Installed();
        using var running = installation.TryHoldInstance(TimeSpan.Zero);
        var received = new List<string[]>();
        var link = new TaskCompletionSource();
        var channel = InstanceChannel.Listen(installation, args =>
        {
            lock (received) received.Add(args);
            if (args is ["loom://item/shared:01JQ0000000000000000000000"]) link.TrySetResult();
        });
        Assert.Null(InstanceChannel.HoldOrForward(installation, [new string('x', 70 * 1024)], TimeSpan.FromSeconds(5)));
        Assert.Null(InstanceChannel.HoldOrForward(installation, ["loom://item/shared:01JQ0000000000000000000000"], TimeSpan.FromSeconds(5)));
        await link.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Single(received);
        channel.Dispose();
        channel.Dispose();
        Remove(installation);
    }

    [Fact]
    public void Only_a_version_folder_beside_a_pointer_is_an_installed_app()
    {
        var installation = Installed();
        Assert.Equal(installation.Root, Installation.Of(installation.Folder("app-1.0.0"))?.Root);
        Assert.Null(Installation.Of(installation.Root));
        Assert.Null(Installation.Of(Path.GetTempPath()));
        Remove(installation);
    }
}

public class AnswerCreditTests
{
    private static string Words(string json)
    {
        using var document = JsonDocument.Parse(json);
        return AnswerCredit.Words(document.RootElement);
    }

    [Fact]
    public void Only_the_owners_own_answer_says_you_said()
    {
        Assert.Equal("You said “By item id”", Words("""{"answer":"By item id","answered_by":"owner","answer_from":{"via":"board","actor":"owner"}}"""));
        Assert.Equal("You said “Yes”", Words("""{"answer":"Yes","answered_by":"owner","answer_from":{"via":"terminal","actor":"owner"}}"""));
    }

    [Fact]
    public void Loom_a_rule_or_an_agent_is_named_as_the_one_who_answered()
    {
        Assert.Equal("loom answered (full throttle) “By item id”",
            Words("""{"answer":"By item id","answered_by":"service:loom","answer_from":{"via":"session","actor":"service:loom"}}"""));
        Assert.Equal("Answered by rule R-3 “Keep them”",
            Words("""{"answer":"Keep them","answered_by":"service:rules","answer_from":{"via":"rule","actor":"service:rules","context":"R-3: keep export columns"}}"""));
        Assert.Equal("Kaze answered under your grant “Merge”",
            Words("""{"answer":"Merge","answered_by":"agent:main","answered_grant":"G-2","answer_from":{"via":"session","actor":"agent:main","handle":"Kaze"}}"""));
        Assert.Equal("Kaze passed on your answer “Later”",
            Words("""{"answer":"Later","answered_by":"agent:main","answer_from":{"via":"session","actor":"agent:main","handle":"Kaze","relayed":true}}"""));
        Assert.Equal("A session answered “Ship it”", Words("""{"answer":"Ship it","answered_by":"agent:main"}"""));
        Assert.Equal("Closed without an answer", Words("""{"state":"done"}"""));
    }
}
