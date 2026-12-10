using System.Runtime.InteropServices;
using System.Runtime.Loader;
using System.Text.Json;
using Disunity.Hosting;

namespace Disunity.Play;

/// <summary>
/// The managed side of the play harness. <c>Run</c> loads the scene a play request names and
/// returns; the Rust host then advances the world, delivers input and renders each frame.
/// A request is JSON: <c>{"plan": path, "scripts": path, "fonts": {"Arial": path}, "first_texture": 1}</c>,
/// with an optional <c>"seed"</c> for <c>Random.InitState</c> before the scene loads. A request
/// with a <c>"player"</c> data directory starts a built player instead (see <see cref="PlayerRun"/>).
/// </summary>
public static class PlayBridge
{
    private static readonly HashSet<nint> Tokens = new();
    private static string LastError = "";
    private static LoadedScene? Scene;

    [UnmanagedCallersOnly]
    public static int ConfigureNativeLibrary(nint utf8Path)
    {
        try
        {
            DisunityHost.ConfigureNativeLibrary(Marshal.PtrToStringUTF8(utf8Path)
                ?? throw new ArgumentException("native library path is required"));
            return 0;
        }
        catch (Exception error) { LastError = Describe(error); return -1; }
    }

    [UnmanagedCallersOnly]
    public static int SetScreen(uint width, uint height)
    {
        try { DisunityHost.SetScreen(checked((int)width), checked((int)height), 96f, 60f); return 0; }
        catch (Exception error) { LastError = Describe(error); return -1; }
    }

    [UnmanagedCallersOnly]
    public static void BeginUpdateTimings(ulong frame) { UpdateTiming.Begin(frame); RenderTiming.Enabled = true; }

    [UnmanagedCallersOnly]
    public static void EndUpdateTimings() { RenderTiming.Enabled = false; UpdateTiming.End(); }

    [UnmanagedCallersOnly]
    public static int Run(nint utf8Request)
    {
        try
        {
            var path = Marshal.PtrToStringUTF8(utf8Request) ?? throw new ArgumentException("play request path is required");
            using var request = JsonDocument.Parse(File.ReadAllText(path));
            var root = request.RootElement;
            if (root.TryGetProperty("player", out _))
            {
                DisunityHost.LoadWorld();
                Scene = PlayerRun.Start(root, AssemblyLoadContext.GetLoadContext(typeof(PlayBridge).Assembly)!);
                return 0;
            }
            var fonts = root.GetProperty("fonts").EnumerateObject().ToDictionary(font => font.Name, font => font.Value.GetString()!);
            // The host loads this bridge into its own context; the game must bind the same
            // Disunity.Engine, so it loads there too.
            var context = AssemblyLoadContext.GetLoadContext(typeof(PlayBridge).Assembly)!;
            var scripts = context.LoadFromAssemblyPath(Path.GetFullPath(root.GetProperty("scripts").GetString()!));
            var options = new SceneLoadOptions(scripts, name =>
                fonts.TryGetValue(name, out var file) ? File.ReadAllBytes(file) : throw new FileNotFoundException($"no font file for {name}"))
            {
                FirstTextureIdentity = root.GetProperty("first_texture").GetUInt64(),
            };
            if (root.TryGetProperty("seed", out var seed)) UnityEngine.Random.InitState(seed.GetInt32());
            DisunityHost.LoadWorld();
            Scene = DisunityHost.LoadScene(File.ReadAllText(root.GetProperty("plan").GetString()!), options);
            foreach (var line in Scene.UnregisteredAxes) Console.Error.WriteLine($"input axis not registered: {line}");
            foreach (var line in Scene.Differences) Console.Error.WriteLine($"not reproduced: {line}");
            return 0;
        }
        catch (Exception error)
        {
            LastError = Describe(error);
            try { if (DisunityHost.IsLoaded) DisunityHost.UnloadWorld(); }
            catch (Exception cleanup) { LastError += Describe(cleanup); }
            finally { DisunityHost.ResetLifecycleTrace(); }
            return -3;
        }
    }

    /// <summary>
    /// An exception as text. Formatting a stack trace reads attributes of the methods in it,
    /// which can fail when a game method carries an attribute the engine lacks; the message
    /// chain is reported then, with the formatting failure.
    /// </summary>
    internal static string Describe(Exception error)
    {
        try { return error.ToString(); }
        catch (Exception formatting)
        {
            var text = new System.Text.StringBuilder();
            for (Exception? current = error; current is not null; current = current.InnerException)
                text.Append(current.GetType().FullName).Append(": ").AppendLine(current.Message);
            return text.Append("(stack trace unavailable: ").Append(formatting.Message).Append(')').ToString();
        }
    }

    /// <summary>Renders the frame the host just advanced through the current pipeline, if there is one.</summary>
    [UnmanagedCallersOnly]
    public static int RenderFrame()
    {
        try { DisunityHost.RenderFrame(); return 0; }
        catch (Exception error) { DisunityHost.ReportFault(); LastError = Describe(error); return -1; }
    }

    [UnmanagedCallersOnly]
    public static ulong WorldHandle() => DisunityHost.WorldHandle;

    [UnmanagedCallersOnly]
    public static int Unload()
    {
        try
        {
            // The renderers are read while they are live, before the world unloads.
            var whiteRenderers = DisunityHost.WhiteRendererLines();
            try
            {
                Scene?.Dispose();
                Scene = null;
                DisunityHost.UnloadWorld();
            }
            finally
            {
                // Exceptions the game threw do not fail the run, as in Unity; this line keeps them visible.
                if (DisunityHost.ScriptExceptionSummary is { } summary) Console.Error.WriteLine(summary);
                foreach (var line in whiteRenderers) Console.Error.WriteLine($"[player] {line}");
                if (DisunityHost.UnsentTextureSummary is { } unsent) Console.Error.WriteLine($"[player] textures sent as none: {unsent}");
            }
            // A player saves its preferences when it exits; the next run starts from the defaults.
            UnityEngine.PlayerPrefs.Save();
            DisunityHost.UnloadResources();
            DisunityHost.ConfigurePlayer(PlayerEnvironment.Default);
            return 0;
        }
        catch (Exception error) { LastError = Describe(error); return -1; }
        finally { DisunityHost.ResetLifecycleTrace(); }
    }

    [UnmanagedCallersOnly]
    public static int Dispatch(ulong identity, uint message)
    {
        try { DisunityHost.Dispatch(identity, message); return 0; }
        catch (Exception error) { DisunityHost.ReportFault(); LastError = Describe(error); return -1; }
    }

    [UnmanagedCallersOnly]
    public static unsafe int Error(byte* output, uint capacity, uint* written)
    {
        var bytes = System.Text.Encoding.UTF8.GetBytes(LastError);
        *written = checked((uint)bytes.Length);
        if (capacity < bytes.Length) return 2;
        bytes.CopyTo(new Span<byte>(output, (int)capacity));
        return 0;
    }

    [UnmanagedCallersOnly]
    public static unsafe int ReadPosition(ulong handle, float* xyz)
    {
        try
        {
            var value = DisunityHost.ObjectPosition(handle);
            xyz[0] = value.x; xyz[1] = value.y; xyz[2] = value.z;
            return 0;
        }
        catch (Exception error) { LastError = Describe(error); return -1; }
    }

    [UnmanagedCallersOnly]
    public static nint TokenAlloc()
    {
        var token = GCHandle.ToIntPtr(GCHandle.Alloc(new object()));
        Tokens.Add(token);
        return token;
    }

    [UnmanagedCallersOnly]
    public static void TokenFree(nint token)
    {
        if (Tokens.Remove(token)) GCHandle.FromIntPtr(token).Free();
    }

    [UnmanagedCallersOnly]
    public static int TokenLive() => Tokens.Count;
}
