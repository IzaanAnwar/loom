using System.Runtime.InteropServices;
using Loom.Core;

namespace Loom.App;

/// <summary>
/// How the taskbar knows an installed Loom: one app id for the install, and a pin or jump list entry that starts the
/// launcher at the install root rather than the version folder this process runs from, which a later update removes.
/// </summary>
internal static unsafe partial class TaskbarIdentity
{
    private static readonly Guid AppUserModel = new("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3");
    private const uint RelaunchCommand = 2;
    private const uint RelaunchIconResource = 3;
    private const uint RelaunchDisplayNameResource = 4;
    private const uint Id = 5;
    private const ushort Empty = 0;
    private const ushort WideString = 31;

    private static string AppId(Installation installation) => $"Loom.Desktop.{installation.Key}";

    public static void ForProcess(Installation installation) => _ = SetCurrentProcessExplicitAppUserModelID(AppId(installation));

    /// <summary>Marks <paramref name="window"/> as the install's, relaunched through its launcher.</summary>
    public static void ForWindow(nint window, Installation installation) =>
        Apply(window, [
            (Id, AppId(installation)),
            (RelaunchCommand, $"\"{installation.Launcher}\""),
            (RelaunchDisplayNameResource, "Loom"),
            (RelaunchIconResource, $"{installation.Launcher},0"),
        ]);

    /// <summary>Removes the marks before the window closes, as the shell asks.</summary>
    public static void Clear(nint window) =>
        Apply(window, [(RelaunchCommand, null), (RelaunchDisplayNameResource, null), (RelaunchIconResource, null), (Id, null)]);

    private static void Apply(nint window, (uint Key, string? Value)[] values)
    {
        var iid = new Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99");
        if (SHGetPropertyStoreForWindow(window, in iid, out var store) != 0) return;
        try
        {
            var vtable = *(nint**)store;
            var setValue = (delegate* unmanaged[Stdcall]<nint, PropertyKey*, PropVariant*, int>)vtable[6];
            var commit = (delegate* unmanaged[Stdcall]<nint, int>)vtable[7];
            foreach (var (key, value) in values)
            {
                var name = new PropertyKey { Format = AppUserModel, Id = key };
                var text = value is null ? 0 : Marshal.StringToCoTaskMemUni(value);
                try
                {
                    var variant = new PropVariant { Type = value is null ? Empty : WideString, Value = text };
                    _ = setValue(store, &name, &variant);
                }
                finally
                {
                    if (text != 0) Marshal.FreeCoTaskMem(text);
                }
            }
            _ = commit(store);
        }
        finally
        {
            Marshal.Release(store);
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PropertyKey
    {
        public Guid Format;
        public uint Id;
    }

    [StructLayout(LayoutKind.Explicit, Size = 24)]
    private struct PropVariant
    {
        [FieldOffset(0)] public ushort Type;
        [FieldOffset(8)] public nint Value;
    }

    [LibraryImport("shell32.dll")]
    private static partial int SHGetPropertyStoreForWindow(nint window, in Guid iid, out nint store);

    [LibraryImport("shell32.dll", StringMarshalling = StringMarshalling.Utf16)]
    private static partial int SetCurrentProcessExplicitAppUserModelID(string id);
}
