using System.Diagnostics;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Loom.Core;

/// <summary>
/// How a second start of an install reaches the app already running it: the running app listens on a pipe named for
/// the install, and a second start (from the Start menu, a pin or a <c>loom://</c> link) hands it its arguments and
/// exits. The running app brings its window forward and opens a link it was given.
/// </summary>
public sealed partial class InstanceChannel : IDisposable
{
    /// <summary>What became of a second start: no app holds the install (start one), the running app took the
    /// arguments, or an app holds the install without answering (it is starting or closing; start nothing).</summary>
    public enum Handoff
    {
        NoneRunning,
        Forwarded,
        NoAnswer,
    }

    private const int MaxMessage = 64 * 1024;
    private static readonly TimeSpan Attempt = TimeSpan.FromMilliseconds(200);
    private static readonly TimeSpan ReadLimit = TimeSpan.FromSeconds(5);
    private readonly CancellationTokenSource stop = new();
    private Task listening = Task.CompletedTask;

    private InstanceChannel()
    {
    }

    private static string PipeName(Installation installation) => $"loom-{installation.Key}";

    /// <summary>Listens for second starts; <paramref name="received"/> gets each one's arguments, on a pool thread. A
    /// sender that sends too much or never finishes is dropped, and the channel keeps listening.</summary>
    public static InstanceChannel Listen(Installation installation, Action<string[]> received)
    {
        var channel = new InstanceChannel();
        var name = PipeName(installation);
        channel.listening = Task.Run(async () =>
        {
            while (!channel.stop.IsCancellationRequested)
            {
                try
                {
                    await using var pipe = new NamedPipeServerStream(name, PipeDirection.In, 1, PipeTransmissionMode.Byte,
                        PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
                    await pipe.WaitForConnectionAsync(channel.stop.Token);
                    if (await ReadMessage(pipe, channel.stop.Token) is { } text) received(text.Length == 0 ? [] : text.Split('\0'));
                }
                catch (OperationCanceledException) when (channel.stop.IsCancellationRequested)
                {
                    return;
                }
                catch (Exception)
                {
                    // A pipe of this name held elsewhere, or a sender gone wrong: listen again shortly.
                    try
                    {
                        await Task.Delay(TimeSpan.FromMilliseconds(500), channel.stop.Token);
                    }
                    catch (OperationCanceledException)
                    {
                        return;
                    }
                }
            }
        });
        return channel;
    }

    private static async Task<string?> ReadMessage(Stream pipe, CancellationToken stop)
    {
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(stop);
        limit.CancelAfter(ReadLimit);
        var buffer = new byte[MaxMessage + 1];
        var length = 0;
        while (length < buffer.Length)
        {
            var read = await pipe.ReadAsync(buffer.AsMemory(length), limit.Token);
            if (read == 0) return Encoding.UTF8.GetString(buffer, 0, length);
            length += read;
        }
        return null;
    }

    /// <summary>Either holds the install's single-app lock for this start, or hands <paramref name="arguments"/> to
    /// the app that holds it and listens. Tries for up to <paramref name="wait"/>, as an app that is starting or
    /// closing holds the lock without listening. Null when the arguments went to the running app or the time ran out.</summary>
    public static FileStream? HoldOrForward(Installation installation, IReadOnlyList<string> arguments, TimeSpan wait)
    {
        var clock = Stopwatch.StartNew();
        while (true)
        {
            if (installation.TryHoldInstance(TimeSpan.Zero) is { } held) return held;
            if (TrySend(installation, arguments) || clock.Elapsed >= wait) return null;
        }
    }

    /// <summary>Hands <paramref name="arguments"/> to the app running this install. Tries for up to
    /// <paramref name="wait"/> while an app holds the install without answering, and tells that apart from no app
    /// holding it at all.</summary>
    public static Handoff ForwardIfRunning(Installation installation, IReadOnlyList<string> arguments, TimeSpan wait)
    {
        var clock = Stopwatch.StartNew();
        while (true)
        {
            using (var free = installation.TryHoldInstance(TimeSpan.Zero))
            {
                if (free is not null) return Handoff.NoneRunning;
            }
            if (TrySend(installation, arguments)) return Handoff.Forwarded;
            if (clock.Elapsed >= wait) return Handoff.NoAnswer;
        }
    }

    private static bool TrySend(Installation installation, IReadOnlyList<string> arguments)
    {
        try
        {
            using var pipe = new NamedPipeClientStream(".", PipeName(installation), PipeDirection.Out, PipeOptions.CurrentUserOnly);
            pipe.Connect(Attempt);
            // The running app may then take the foreground, which Windows grants only to the process the user started.
            if (OperatingSystem.IsWindows() && GetNamedPipeServerProcessId(pipe.SafePipeHandle, out var server))
            {
                AllowSetForegroundWindow(server);
            }
            pipe.Write(Encoding.UTF8.GetBytes(string.Join('\0', arguments)));
            pipe.Flush();
            return true;
        }
        catch (Exception error) when (error is TimeoutException or IOException or UnauthorizedAccessException)
        {
            Thread.Sleep(Attempt);
            return false;
        }
    }

    [LibraryImport("kernel32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool GetNamedPipeServerProcessId(SafePipeHandle pipe, out uint processId);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool AllowSetForegroundWindow(uint processId);

    /// <summary>Stops listening; a second start after this no longer reaches this app. Never throws.</summary>
    public void Dispose()
    {
        stop.Cancel();
        try
        {
            listening.Wait(TimeSpan.FromSeconds(2));
        }
        catch (AggregateException)
        {
        }
    }
}
