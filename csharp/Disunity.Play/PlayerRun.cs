using Stopwatch = System.Diagnostics.Stopwatch;
using System.Reflection;
using System.Runtime.Loader;
using System.Text.Json;
using Disunity.Hosting;
using UnityEngine;

namespace Disunity.Play;

/// <summary>
/// Starts a built Unity player the way its runtime does: the player's assemblies resolve in
/// the bridge's load context, its startup hooks run in Unity's phase order around the first
/// scene, and the scene loads from its plan. A player request is
/// <c>{"player": data directory, "plan": path, "resources": path, "identity": {...},
/// "persistent": directory, "arguments": [the player's command line after its executable path],
/// "first_texture": 1, "plugins": [extra native plugin directories], "callback_cache": directory for rewritten game assemblies,
/// "fonts": {exact font name: file path},
/// "quality": {"names": [...], "current": 0},
/// "project": {"color_space": "linear", "lights_use_linear_intensity": false, "lights_use_color_temperature": false},
/// "scenes": [{"name": ..., "path": ..., "plan": path or null, "error": why it has no plan}]}</c>, with the scene and
/// resource plans, the player identity, its quality levels (when it defines any) and its project color space (when its settings layout is known)
/// <c>unity-import</c> writes. <c>scenes</c> lists the player's build in build order for <c>SceneManager</c>. Each step writes a line
/// to standard error, so the first one that fails is the last line written.
/// </summary>
internal static class PlayerRun
{
    public static LoadedScene Start(JsonElement request, AssemblyLoadContext context)
    {
        var data = request.GetProperty("player").GetString()!;
        var playerFontBytes = PlayerFontResolver(request);
        var manifest = PlayerManifest.Read(data);
        Log($"player {data}: {manifest.GameAssemblies.Count} game assemblies, {manifest.Hooks.Count} startup hooks");
        var plugins = new PlayerNativePlugins(data, DisunityHost.NativeLibraryDirectory, Log, ExtraPluginDirectories(request));
        // A Mono player gets some class libraries from its runtime and does not ship them; the bridge carries them.
        var bridge = Path.GetDirectoryName(typeof(PlayerRun).Assembly.Location);
        // A player's runtime keeps a native thunk for a static callback callable; the host gets the same by loading
        // assemblies rewritten into the request's cache directory (see PlayerCallbackRewriter).
        var assemblies = new PlayerAssemblies(Path.Combine(data, "Managed"), typeof(DisunityHost).Assembly, manifest.GameAssemblies, plugins, bridge,
            CallbackCache(request), Log);
        assemblies.Attach(context);
        assemblies.ServeDefaultContext();
        // Unity's Mono runtime loads a player into one domain, so a lookup by name, such as
        // BinaryFormatter's or Type.GetType's from class-library code, finds the game's assemblies.
        // Entering the player's context makes those lookups resolve there for the rest of the run.
        context.EnterContextualReflection();
        Assembly Load(string name) => context.LoadFromAssemblyName(new AssemblyName(name));
        // A player's runtime loads every listed assembly at startup; packages that find their types by enumerating
        // the loaded assemblies (a pipeline's volume components, for one) rely on it.
        Log($"loaded {assemblies.LoadListed(Log)} of {manifest.GameAssemblies.Count} listed assemblies");
        HostingStartup.Report("callback_cache", assemblies.CallbackResolutionTime);
        // The screen is the window the frame is drawn into, so the game's canvases scale for the size they are drawn at.
        var (screenWidth, screenHeight) = PlayerScreen.Size(request);
        DisunityHost.SetScreen(screenWidth, screenHeight, 96f, 60f);
        var commandLine = PlayerCommandLine.Build(request);
        PlayerCommandLine.Install(commandLine);
        Log($"command line: {string.Join(' ', commandLine)}");
        DisunityHost.ConfigurePlayer(Environment(data, request));
        if (request.TryGetProperty("fixed_realtime", out var fixedRealtime) && fixedRealtime.GetBoolean())
            Time.UseEngineRealtime();
        if (request.TryGetProperty("lifecycle_trace", out var trace))
            DisunityHost.ConfigureLifecycleTrace(trace.GetProperty("filter").GetString(), trace.GetProperty("max_rows").GetInt32());
        Seed(request);
        ApplyQuality(request);
        if (PlayerProjectGraphics.Apply(request) is { } graphics) Log(graphics);
        // The player runs without a window; it reports the renderer's guaranteed limits and the formats it draws into,
        // not a device of zeros.
        DisunityHost.SetGraphicsDevice(PlayerDevice.Of(request));
        DisunityHost.LoadPlayerResources(request.GetProperty("resources").GetString()!, Load, playerFontBytes);
        DisunityHost.ApplyRenderPipelineAssets(Log);
        DisunityHost.ApplyInputAxes(Log);
        var hooks = RuntimeHooks.Resolve(manifest.Hooks, Load);
        foreach (var unresolved in hooks.Unresolved) Log($"startup hook unresolved: {unresolved.Hook}: {unresolved.Reason}");
        var beforeScene = RuntimeHooks.PhaseOrder.Where(phase => phase != RuntimeInitializeLoadType.AfterSceneLoad);
        foreach (var phase in beforeScene) RunPhase(hooks, phase);
        // The pipeline package resets its static state in its startup hooks, so a pipeline made before they ran
        // would lose the volume system it set up. Unity makes it when it first renders, after the hooks.
        DisunityHost.StartRenderPipeline();
        // Player plans name each script's assembly, so the default scripts assembly is unused.
        var options = new SceneLoadOptions(typeof(PlayerRun).Assembly, name => playerFontBytes(name) ?? NoFont(name))
        {
            FirstTextureIdentity = request.GetProperty("first_texture").GetUInt64(),
            Assemblies = Load,
            PlayerFontBytes = playerFontBytes,
        };
        if (request.TryGetProperty("scenes", out var scenes)) DisunityHost.SetBuildScenes(BuildScenes(scenes), options);
        var planPath = request.GetProperty("plan").GetString()!;
        Log($"loading scene {planPath}");
        var start = Stopwatch.GetTimestamp();
        var scene = DisunityHost.LoadScene(File.ReadAllText(planPath), options with { Startup = true });
        HostingStartup.Report("scene_load", start);
        try
        {
            foreach (var line in scene.Differences) Log($"not reproduced: {line}");
            RunPhase(hooks, RuntimeInitializeLoadType.AfterSceneLoad);
        }
        catch
        {
            scene.Dispose();
            throw;
        }
        Log("scene loaded");
        return scene;
    }

    /// <summary>Resolves a built player's exact-name font override, then its bundled legacy default.</summary>
    private static Func<string, byte[]?> PlayerFontResolver(JsonElement request)
    {
        var files = new Dictionary<string, string>(StringComparer.Ordinal);
        if (request.TryGetProperty("fonts", out var fonts))
            foreach (var font in fonts.EnumerateObject())
                files.Add(font.Name, font.Value.GetString() ?? throw new InvalidDataException($"player font {font.Name} has no file path"));
        var bundled = new Lazy<byte[]>(BundledDefaultFont, LazyThreadSafetyMode.ExecutionAndPublication);
        return name => files.TryGetValue(name, out var file) ? File.ReadAllBytes(file) : bundled.Value;
    }

    private static byte[] BundledDefaultFont()
    {
        using var stream = typeof(PlayerRun).Assembly.GetManifestResourceStream(
            "Disunity.Play.Assets.LiberationSans-Regular.ttf")
            ?? throw new InvalidOperationException("the bundled Liberation Sans Regular resource is missing");
        using var bytes = new MemoryStream();
        stream.CopyTo(bytes);
        return bytes.ToArray();
    }

    /// <summary>The request's <c>callback_cache</c>: where rewritten game assemblies are kept, or null for none.</summary>
    /// <summary>Seeds <see cref="UnityEngine.Random"/> from the request's <c>seed</c>, when it names
    /// one, before the startup hooks and the scene run, so two runs of one seed draw the same values.
    /// A request without one leaves the generator as it seeded itself.</summary>
    internal static void Seed(JsonElement request)
    {
        if (request.TryGetProperty("seed", out var seed)) UnityEngine.Random.InitState(seed.GetInt32());
    }

    private static string? CallbackCache(JsonElement request) =>
        request.TryGetProperty("callback_cache", out var directory) ? directory.GetString() : null;

    /// <summary>The request's <c>plugins</c>: extra native plugin directories, searched after the player's own.</summary>
    private static string[] ExtraPluginDirectories(JsonElement request) =>
        request.TryGetProperty("plugins", out var plugins) ? plugins.EnumerateArray().Select(directory => directory.GetString()!).ToArray() : Array.Empty<string>();

    /// <summary>Runs a startup phase as Unity does: a hook that fails is logged with
    /// <see cref="Debug.LogException(Exception)"/> and the phase goes on.</summary>
    private static void RunPhase(RuntimeHooks hooks, RuntimeInitializeLoadType phase)
    {
        Log($"startup phase {phase}");
        hooks.Run(phase, (hook, error) =>
        {
            Log($"startup hook failed: {hook}: {error.GetType().Name}: {error.Message}");
            Debug.LogException(error);
        });
    }

    /// <summary>The player's build scenes. A scene without a plan loads by throwing the planning error.</summary>
    private static List<BuildScene> BuildScenes(JsonElement scenes) => scenes.EnumerateArray().Select(scene =>
    {
        var name = scene.GetProperty("name").GetString()!;
        var plan = scene.GetProperty("plan").GetString();
        var error = scene.TryGetProperty("error", out var why) ? why.GetString() : null;
        return new BuildScene(name, scene.GetProperty("path").GetString()!,
            plan is null ? null : () => File.ReadAllText(plan), plan is null ? error ?? "it was not planned" : null);
    }).ToList();

    private static byte[] NoFont(string name) =>
        throw new FileNotFoundException($"player plans name no package fonts, but the scene asked for {name}");

    private static void Log(string line) => Console.Error.WriteLine($"[player] {line}");

    /// <summary>Gives the engine the player's quality levels. A current level outside the names fails the
    /// run, since the player's own data contradicts itself.</summary>
    private static void ApplyQuality(JsonElement request)
    {
        if (!request.TryGetProperty("quality", out var quality)) return;
        var names = quality.GetProperty("names").EnumerateArray().Select(name => name.GetString()!).ToArray();
        var current = quality.GetProperty("current").GetInt32();
        if (current < 0 || current >= names.Length)
            throw new InvalidOperationException($"the player's current quality level {current} is not one of its {names.Length} levels");
        DisunityHost.SetQualityLevels(names, current);
        Log($"quality levels: {string.Join(", ", names)} (current {names[current]})");
    }

    /// <summary>What <c>Application</c> reports, from the player's identity.</summary>
    private static PlayerEnvironment Environment(string data, JsonElement request)
    {
        var identity = request.GetProperty("identity");
        return new PlayerEnvironment(
            Path.GetFullPath(data).Replace('\\', '/').TrimEnd('/'),
            Path.GetFullPath(request.GetProperty("persistent").GetString()!).Replace('\\', '/'),
            identity.GetProperty("company_name").GetString()!,
            identity.GetProperty("product_name").GetString()!,
            identity.GetProperty("version").GetString()!,
            identity.GetProperty("unity_version").GetString()!,
            Enum.Parse<RuntimePlatform>(identity.GetProperty("platform").GetString()!));
    }
}
