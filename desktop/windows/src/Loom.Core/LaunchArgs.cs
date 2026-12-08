namespace Loom.Core;

/// <summary>
/// <c>--config &lt;path&gt;</c> and <c>--db &lt;path&gt;</c> (or <c>--db=&lt;path&gt;</c>), as on the Mac: a test run opens
/// only these files. A flag without a path stops the app rather than fall back to the live database; loom itself
/// refuses <c>--config</c> without <c>--db</c>.
/// </summary>
public sealed record LaunchArgs(string? Config, string? Database)
{
    public static LaunchArgs Parse(IReadOnlyList<string> arguments)
    {
        string? config = null;
        string? database = null;
        var index = 0;
        while (index < arguments.Count)
        {
            var argument = arguments[index++];
            var parts = argument.Split('=', 2);
            var flag = parts[0];
            if (flag is not ("--config" or "--db")) continue;
            var path = parts.Length == 2 ? parts[1] : null;
            if (path is null && index < arguments.Count)
            {
                path = arguments[index++];
            }
            if (string.IsNullOrEmpty(path) || path.StartsWith("--", StringComparison.Ordinal))
            {
                throw new LoomException($"{flag} needs a path.");
            }
            var absolute = Absolute(path);
            if (flag == "--config") config = absolute;
            else database = absolute;
        }
        return new LaunchArgs(config, database);
    }

    /// <summary>Whether this run is pinned to given files (a test or a scratch database).</summary>
    public bool Pinned => Database is not null;

    private static string Absolute(string path)
    {
        if (path == "~" || path.StartsWith("~/", StringComparison.Ordinal) || path.StartsWith("~\\", StringComparison.Ordinal))
        {
            path = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), path.Length > 2 ? path[2..] : "");
        }
        return Path.GetFullPath(path);
    }
}
