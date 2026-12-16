using System.Diagnostics;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;

namespace Loom.Core;

/// <summary>
/// How a second start of an install reaches the app already running it: the running app listens on a pipe named for
/// the install, and a second start (from the Start menu, a pin or a <c>loom://</c> link) hands it its arguments and
/// exits. The running app brings its window forward and opens a link it was given.
/// </summary>
public sealed partial class InstanceChannel : IDisposable
{
    private static readonly TimeSpan Attempt = TimeSpan.FromMilliseconds(200);
    private readonly CancellationTokenSource stop = new();
    private Task listening = Task.CompletedTask;

    private InstanceChannel()
    {
    }

    private static string PipeName(Installation installation) => $"loom-{installation.Key}";

    /// <summary>Listens for second starts; <paramref name="received"/> gets each one's arguments, on a pool thread.</summary>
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
                    using var reader = new StreamReader(pipe, Encoding.UTF8);
                    var text = await reader.ReadToEndAsync(channel.stop.Token);
                    received(text.Length == 0 ? [] : text.Split('\0'));
                }
                catch (OperationCanceledException)
                {
                    return;
                }
                catch (IOException)
                {
                }
            }
        });
        return channel;
    }

    /// <summary>Either holds the install's single-app lock for this start, or hands <paramref name="arguments"/> to
    /// the app that holds it and listens. Tries for up to <paramref name="wait"/>, as an app that is closing holds the
    /// lock without listening. Null when the arguments went to the running app or the time ran out.</summary>
    public static FileStream? HoldOrForward(Installation installation, IReadOnlyList<string> arguments, TimeSpan wait)
    {
        var clock = Stopwatch.StartNew();
        while (true)
        {
            if (installation.TryHoldInstance(TimeSpan.Zero) is { } held) return held;
            if (TrySend(installation, arguments) || clock.Elapsed >= wait) return null;
        }
    }

    /// <summary>Hands <paramref name="arguments"/> to the app running this install, if one runs and listens; false
    /// once no app holds the install, or after <paramref name="wait"/>.</summary>
    public static bool ForwardIfRunning(Installation installation, IReadOnlyList<string> arguments, TimeSpan wait)
    {
        var clock = Stopwatch.StartNew();
        while (true)
        {
            using (var free = installation.TryHoldInstance(TimeSpan.Zero))
            {
                if (free is not null) return false;
            }
            if (TrySend(installation, arguments)) return true;
            if (clock.Elapsed >= wait) return false;
        }
    }

    private static bool TrySend(Installation installation, IReadOnlyList<string> arguments)
    {
        try
        {
            using var pipe = new NamedPipeClientStream(".", PipeName(installation), PipeDirection.Out, PipeOptions.CurrentUserOnly);
            pipe.Connect(Attempt);
            // The running app may then take the foreground, which Windows grants only to the process the user started.
            if (OperatingSystem.IsWindows()) AllowSetForegroundWindow(-1);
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

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool AllowSetForegroundWindow(int processId);

    /// <summary>Stops listening; a second start after this no longer reaches this app.</summary>
    public void Dispose()
    {
        stop.Cancel();
        listening.Wait(TimeSpan.FromSeconds(2));
    }
}
