using Loom.Core;
using Xunit;

namespace Loom.Core.Tests;

public class SettingsTests
{
    [Fact]
    public void A_pinned_run_keeps_its_settings_beside_its_database()
    {
        var database = Path.Combine(Path.GetTempPath(), "loom-pinned", "loom.db");
        Assert.Equal(Path.Combine(Path.GetTempPath(), "loom-pinned", "desktop-settings.json"), AppSettings.DefaultPath(new LaunchArgs(null, database)));
        Assert.EndsWith(Path.Combine("Loom", "desktop-settings.json"), AppSettings.DefaultPath(new LaunchArgs(null, null)));
    }

    [Fact]
    public void Settings_survive_a_restart_and_a_broken_file_starts_fresh()
    {
        var folder = Path.Combine(Path.GetTempPath(), $"loom-settings-{Guid.NewGuid():N}");
        var path = Path.Combine(folder, "desktop-settings.json");
        var settings = new AppSettings(path);
        Assert.True(settings.Current.SolidCards);
        settings.Save(v => v with { LastSpace = "app", Compact = true, Styles = new() { ["app"] = new SpaceStyle { Colors = ["#0078D4"], Mode = "dark", Intensity = 70 } } });
        var again = new AppSettings(path);
        Assert.Equal("app", again.Current.LastSpace);
        Assert.True(again.Current.Compact);
        Assert.Equal(("dark", 70), (again.Style("app").Mode, again.Style("app").Intensity));
        File.WriteAllText(path, "{ not json");
        Assert.Null(new AppSettings(path).Current.LastSpace);
        Directory.Delete(folder, recursive: true);
    }

    [Fact]
    public void Each_space_starts_with_its_own_stable_color()
    {
        Assert.Contains(SpaceStyle.Standard("api").Colors[0], SpaceStyle.Palette);
        Assert.Equal(SpaceStyle.Standard("app").Colors, SpaceStyle.Standard("app").Colors);
    }
}
