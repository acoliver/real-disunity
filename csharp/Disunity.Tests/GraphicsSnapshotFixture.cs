using System.Runtime.InteropServices;
using System.Text;
using Disunity.Hosting;

// These entry points let the Rust host own the lifecycle of the worlds used by snapshot checks.
internal static unsafe class GraphicsSnapshotFixture
{
    private static string _error = "";
    private static int _tokens;

    internal static delegate* unmanaged[Cdecl]<nint, nint, ulong, ulong, int> Checkpoint;
    internal static nint Context;

    internal static void Check(string name, ulong first = 0, ulong second = 0)
    {
        var text = Marshal.StringToCoTaskMemUTF8(name);
        try
        {
            if (Checkpoint(Context, text, first, second) != 0)
                throw new InvalidOperationException($"Rust graphics snapshot check failed: {name}");
        }
        finally { Marshal.FreeCoTaskMem(text); }
    }

    internal static void LoadWorld() => Check("load");
    internal static void UnloadWorld() => Check("unload");
    internal static void Capture() => Check("capture");

    [UnmanagedCallersOnly]
    public static int ConfigureNativeLibrary(nint path) => Invoke(() =>
        DisunityHost.BeginBridgeSession(Marshal.PtrToStringUTF8(path) ?? throw new ArgumentNullException(nameof(path))));

    [UnmanagedCallersOnly]
    public static int Run(nint fixture) => Invoke(DisunityHost.LoadWorld);

    [UnmanagedCallersOnly]
    public static int Unload() => Invoke(DisunityHost.UnloadWorld);

    [UnmanagedCallersOnly]
    public static ulong WorldHandle() => DisunityHost.WorldHandle;

    [UnmanagedCallersOnly]
    public static int Dispatch(ulong identity, uint message) => Invoke(() => DisunityHost.Dispatch(identity, message));

    [UnmanagedCallersOnly]
    public static int ReadPosition(ulong identity, float* position) => Invoke(() =>
    {
        var value = DisunityHost.ObjectPosition(identity);
        position[0] = value.x;
        position[1] = value.y;
        position[2] = value.z;
    });

    [UnmanagedCallersOnly]
    public static int Error(byte* output, uint capacity, uint* written)
    {
        var bytes = Encoding.UTF8.GetBytes(_error);
        *written = (uint)bytes.Length;
        if (capacity < bytes.Length) return 2;
        bytes.CopyTo(new Span<byte>(output, bytes.Length));
        return 0;
    }

    [UnmanagedCallersOnly]
    public static nint TokenAlloc()
    {
        _tokens++;
        return GCHandle.ToIntPtr(GCHandle.Alloc(new object()));
    }

    [UnmanagedCallersOnly]
    public static void TokenFree(nint token)
    {
        GCHandle.FromIntPtr(token).Free();
        _tokens--;
    }

    [UnmanagedCallersOnly]
    public static int TokenLive() => _tokens;

    private static int Invoke(Action action)
    {
        try { action(); return 0; }
        catch (Exception error) { _error = error.ToString(); return -1; }
    }
}
