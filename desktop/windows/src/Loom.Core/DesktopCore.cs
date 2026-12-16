// The client over the bridge, adapted from OpenBoard's ProjectStore (MIT). See THIRD_PARTY_NOTICES.md.
using System.Text.Json;

namespace Loom.Core;

/// <summary>One open loom: named JSON operations (loom/fixtures/contract/operations.json) and the change poll. Calls
/// block on loom's own worker thread, so callers run them off the UI thread (<see cref="CallAsync{T}"/>).</summary>
public sealed class DesktopCore : IDisposable
{
    private readonly Native.CoreHandle handle;

    private DesktopCore(Native.CoreHandle handle, JsonElement paths)
    {
        this.handle = handle;
        Paths = paths;
    }

    /// <summary>The files this instance opened (<c>database</c>, <c>config</c>, <c>pinned</c>).</summary>
    public JsonElement Paths { get; }

    public string? DatabasePath => Paths.Str("database");

    public static DesktopCore Open(LaunchArgs launch)
    {
        var options = Envelope.Ok(Native.Paths(launch.Config, launch.Database));
        return new DesktopCore(Native.Open(options.GetRawText()), options);
    }

    public string CallRaw(string name, string args) => Native.Call(handle, name, args);

    public JsonElement Call(string name, object? args = null) => Envelope.Ok(CallRaw(name, Envelope.Encode(args)));

    public T Call<T>(string name, object? args = null) => Envelope.Decode<T>(CallRaw(name, Envelope.Encode(args)));

    public Task<T> CallAsync<T>(string name, object? args = null) => Task.Run(() => Call<T>(name, args));

    public Task<JsonElement> CallAsync(string name, object? args = null) => Task.Run(() => Call(name, args));

    public ChangePage Poll(long afterSeq, uint limit = 250) => Envelope.Decode<ChangePage>(Native.Poll(handle, afterSeq, limit));

    public Task<ChangePage> PollAsync(long afterSeq, uint limit = 250) => Task.Run(() => Poll(afterSeq, limit));

    /// <summary>The main window, so Windows Hello's dialog for a gate opens in front of the app.</summary>
    public static void SetOwnerWindow(nint window) => Native.OwnerWindow(window);

    public void Dispose() => handle.Dispose();
}
