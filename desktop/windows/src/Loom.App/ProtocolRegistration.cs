using Microsoft.Win32;

namespace Loom.App;

/// <summary>
/// Registers <c>loom://</c> for this user, pointing at this Loom.exe, so the item links the app copies and the hub's
/// Jira links open here (an unpackaged app has no manifest to declare it). A test run pinned to its own files never
/// writes the registry.
/// </summary>
internal static class ProtocolRegistration
{
    private const string Key = @"Software\Classes\" + Loom.Core.ItemLink.Scheme;

    public static void Ensure(string? exe)
    {
        if (string.IsNullOrEmpty(exe)) return;
        var command = $"\"{exe}\" \"%1\"";
        try
        {
            using var scheme = Registry.CurrentUser.CreateSubKey(Key);
            using var open = scheme.CreateSubKey(@"shell\open\command");
            if (open.GetValue(null) as string == command) return;
            scheme.SetValue(null, "URL:Loom");
            scheme.SetValue("URL Protocol", "");
            open.SetValue(null, command);
        }
        catch (Exception error) when (error is UnauthorizedAccessException or System.Security.SecurityException or IOException)
        {
            Program.Log($"loom:// not registered: {error.Message}");
        }
    }
}
