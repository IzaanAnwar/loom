// App settings in a JSON file, adapted from OpenBoard's Settings.cs (MIT). See THIRD_PARTY_NOTICES.md.
using System.Text.Json;

namespace Loom.Core;

/// <summary>A space's window theme: up to three colors, a light, dark or system look, and how strong the tint is.</summary>
public sealed record SpaceStyle
{
    public List<string> Colors { get; init; } = [];
    /// <summary>auto, light or dark.</summary>
    public string Mode { get; init; } = "auto";
    /// <summary>0 to 100.</summary>
    public int Intensity { get; init; } = 40;

    /// <summary>The style a space starts with: one color picked from its key, so each space looks different.</summary>
    public static SpaceStyle Standard(string key) => new() { Colors = [Palette[Math.Abs(StableHash(key)) % Palette.Length]] };

    public static readonly string[] Palette = ["#0078D4", "#8764B8", "#C239B3", "#E74856", "#F7630C", "#CA5010", "#498205", "#00B7C3", "#5D5A58"];

    private static int StableHash(string text)
    {
        unchecked
        {
            var hash = 17;
            foreach (var c in text) hash = hash * 31 + c;
            return hash == int.MinValue ? 0 : hash;
        }
    }
}

/// <summary>This app's own view settings (never loom's): the last space, space themes (opt-in), card density and look,
/// and Today's in-flight limit. Kept in
/// a JSON file; a run pinned with --db keeps its own beside that database.</summary>
public sealed class AppSettings
{
    public sealed record Values
    {
        public string? LastSpace { get; init; }
        public Dictionary<string, SpaceStyle> Styles { get; init; } = [];
        public bool Compact { get; init; }
        public bool SolidCards { get; init; } = true;
        /// <summary>Settings, Advanced: tint the window with the space's theme. Off by default: one calm system look.</summary>
        public bool SpaceThemes { get; init; }
        /// <summary>Building plus In review per person before Today warns.</summary>
        public int FlightLimit { get; init; } = 4;
        /// <summary>Days merged work may wait for a release before Today nudges.</summary>
        public int ShipDays { get; init; } = 2;
    }

    private readonly string path;

    public AppSettings(string path)
    {
        this.path = path;
        Current = Load(path);
    }

    public Values Current { get; private set; }

    public static string DefaultPath(LaunchArgs launch) => launch.Database is { } database
        ? Path.Combine(Path.GetDirectoryName(database)!, "desktop-settings.json")
        : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Loom", "desktop-settings.json");

    public SpaceStyle Style(string key) => Current.Styles.TryGetValue(key, out var style) ? style : SpaceStyle.Standard(key);

    public void Save(Func<Values, Values> change)
    {
        Current = change(Current);
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path, JsonSerializer.Serialize(Current, Envelope.Options));
        }
        catch (IOException)
        {
            // A read-only folder keeps the change for this run only.
        }
        catch (UnauthorizedAccessException)
        {
        }
    }

    private static Values Load(string path)
    {
        try
        {
            return File.Exists(path) ? JsonSerializer.Deserialize<Values>(File.ReadAllText(path), Envelope.Options) ?? new() : new();
        }
        catch (Exception error) when (error is IOException or JsonException or UnauthorizedAccessException)
        {
            return new();
        }
    }
}
