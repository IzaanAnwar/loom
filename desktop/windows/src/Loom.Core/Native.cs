// The C ABI bridge, adapted from OpenBoard's Native.cs (MIT). See THIRD_PARTY_NOTICES.md.
using System.Runtime.InteropServices;

namespace Loom.Core;

/// <summary>loom-ffi's C ABI (loom/loom-ffi/src/c_abi.rs and c_abi_launch.rs): one JSON call plus changes_poll.
/// Every string Rust returns is freed here, once.</summary>
internal static partial class Native
{
    private const string Library = "loom_ffi";

    [LibraryImport(Library, EntryPoint = "loom_desktop_paths", StringMarshalling = StringMarshalling.Utf8)]
    private static partial IntPtr loom_desktop_paths(string? config, string? database);

    [LibraryImport(Library, EntryPoint = "loom_desktop_open", StringMarshalling = StringMarshalling.Utf8)]
    private static partial IntPtr loom_desktop_open(string options, out IntPtr error);

    [LibraryImport(Library, EntryPoint = "loom_desktop_call", StringMarshalling = StringMarshalling.Utf8)]
    private static partial IntPtr loom_desktop_call(CoreHandle core, string name, string args);

    [LibraryImport(Library, EntryPoint = "loom_desktop_changes_poll")]
    private static partial IntPtr loom_desktop_changes_poll(CoreHandle core, long afterSeq, uint limit);

    [LibraryImport(Library, EntryPoint = "loom_desktop_close")]
    private static partial void loom_desktop_close(IntPtr core);

    [LibraryImport(Library, EntryPoint = "loom_desktop_string_free")]
    private static partial void loom_desktop_string_free(IntPtr value);

    [LibraryImport(Library, EntryPoint = "loom_desktop_owner_window")]
    private static partial void loom_desktop_owner_window(nint window);

    internal sealed class CoreHandle : SafeHandle
    {
        public CoreHandle() : base(IntPtr.Zero, ownsHandle: true) { }

        public override bool IsInvalid => handle == IntPtr.Zero;

        protected override bool ReleaseHandle()
        {
            loom_desktop_close(handle);
            return true;
        }

        internal static CoreHandle Wrap(IntPtr raw)
        {
            var wrapped = new CoreHandle();
            wrapped.SetHandle(raw);
            return wrapped;
        }
    }

    public static string Paths(string? config, string? database)
    {
        try
        {
            return Take(loom_desktop_paths(config, database)) ?? throw new LoomException("Loom gave no launch paths.");
        }
        catch (DllNotFoundException error)
        {
            throw new LoomException($"Loom's core library (loom_ffi) is missing: {error.Message}");
        }
    }

    public static CoreHandle Open(string options)
    {
        var raw = loom_desktop_open(options, out var error);
        if (raw == IntPtr.Zero)
        {
            var answer = Take(error);
            throw answer is null ? new LoomException("Loom could not open its database.") : Envelope.Failure(answer);
        }
        return CoreHandle.Wrap(raw);
    }

    public static string Call(CoreHandle core, string name, string args)
    {
        if (core.IsClosed || core.IsInvalid) throw new LoomException("Loom is closed.");
        return Take(loom_desktop_call(core, name, args)) ?? throw new LoomException("Loom gave no answer.");
    }

    public static string Poll(CoreHandle core, long afterSeq, uint limit)
    {
        if (core.IsClosed || core.IsInvalid) throw new LoomException("Loom is closed.");
        return Take(loom_desktop_changes_poll(core, afterSeq, limit)) ?? throw new LoomException("Loom gave no answer.");
    }

    public static void OwnerWindow(nint window) => loom_desktop_owner_window(window);

    private static string? Take(IntPtr value)
    {
        if (value == IntPtr.Zero) return null;
        try
        {
            return Marshal.PtrToStringUTF8(value);
        }
        finally
        {
            loom_desktop_string_free(value);
        }
    }
}
