using System.Reflection;
using System.Text.Json;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Disunity.Hosting;

/// <summary>How <see cref="DisunityHost.LoadScene"/> finds what a plan names but does not hold:
/// the compiled game scripts, and the bytes of package fonts by name (Unity's Arial).
/// Texture <c>i</c> of the plan gets identity <see cref="FirstTextureIdentity"/> + i.</summary>
public sealed record SceneLoadOptions(Assembly Scripts, Func<string, byte[]> Font)
{
    internal bool Startup { get; init; }

    /// <summary>Bytes for an exact-name built-player font when its plan has no embedded range.</summary>
    internal Func<string, byte[]?>? PlayerFontBytes { get; init; }

    public ulong FirstTextureIdentity { get; init; } = 1;

    /// <summary>The assembly with a given name, for scripts a player's plan names by assembly
    /// and full class name. Project plans name scripts by file and use <see cref="Scripts"/>.</summary>
    public Func<string, Assembly>? Assemblies { get; init; }

    /// <summary>The object a resource plan's asset index names, for the prefab plans of a player's
    /// resources, which refer to the resources plan's assets as <c>{"$asset": i}</c>.</summary>
    internal Func<int, Type, object>? ResourceAsset { get; init; }
}

/// <summary>A plan texture with the identity its sprites use, for the host to upload.</summary>
public sealed record SceneTexture(ulong Identity, string Path, uint Width, uint Height);

/// <summary>
/// A scene built from a plan. Its objects are live in the world; its prefab templates stay
/// unpublished for <c>Instantiate</c> until <see cref="Dispose"/> destroys them.
/// </summary>
public sealed class LoadedScene : IDisposable
{
    private readonly Construction templates;
    internal LoadedScene(Construction templates, IReadOnlyList<GameObject> objects, IReadOnlyList<SceneTexture> textures,
        IReadOnlyList<string> unregisteredAxes, IReadOnlyList<string> differences, IReadOnlySet<GameObject> templateObjects)
    {
        TemplateObjects = templateObjects;
        this.templates = templates;
        Objects = objects;
        Textures = textures;
        UnregisteredAxes = unregisteredAxes;
        Differences = differences;
    }
    /// <summary>Every object of the plan, scene and template, in plan order.</summary>
    public IReadOnlyList<GameObject> Objects { get; }
    internal IReadOnlySet<GameObject> TemplateObjects { get; }
    public IReadOnlyList<SceneTexture> Textures { get; }
    /// <summary>Input axes not registered because the engine cannot deliver one of their inputs;
    /// reading one fails as an unregistered axis does.</summary>
    public IReadOnlyList<string> UnregisteredAxes { get; }
    /// <summary>Authored presentation settings the engine does not reproduce, one line each.</summary>
    public IReadOnlyList<string> Differences { get; }
    public void Dispose() => templates.Dispose();
}

/// <summary>A plan the loader cannot build, naming the object, component or field.</summary>
public sealed class SceneLoadException(string message, Exception? inner = null) : Exception(message, inner);

public static partial class DisunityHost
{
    /// <summary>
    /// Builds the scene a <c>unity-import plan</c> describes: objects, engine components,
    /// scripts with their serialized fields, assets, sprites and input axes. Scene objects wake
    /// together when everything is bound, as a Unity scene load does. On failure nothing stays
    /// in the world.
    /// </summary>
    public static LoadedScene LoadScene(string plan, SceneLoadOptions options)
    {
        ArgumentNullException.ThrowIfNull(plan);
        ArgumentNullException.ThrowIfNull(options);
        _sceneOptions = options with { Startup = false };
        return LoadPlan(plan, options, null, LoadSceneMode.Single);
    }

    /// <summary>Loads a plan as a scene. <paramref name="buildIndex"/> names the build scene it is; without one, a plan
    /// named <c>level{i}</c> is build scene <c>i</c> of the player's list, and any other plan is a scene of its own. A
    /// single load, or the first scene, becomes the active scene and raises <c>sceneLoaded</c> then
    /// <c>activeSceneChanged</c> from <paramref name="replaced"/>, the scene a single load unloaded, or the active one; an additive load owns the roots its load created and raises only <c>sceneLoaded</c>.</summary>
    private static LoadedScene LoadPlan(string plan, SceneLoadOptions options, int? buildIndex, LoadSceneMode mode, Scene? replaced = null)
    {
        EnsureWorld();
        using var document = JsonDocument.Parse(plan);
        var before = ChildrenOf(0).ToHashSet();
        var loaded = new SceneLoader(document.RootElement, options).Load();
        var name = document.RootElement.Str("scene");
        var listed = buildIndex ?? ListedLevel(name);
        var entry = listed is { } index ? BuildScenes[index] : new BuildScene(name, "", () => plan);
        var info = new LoadedSceneInfo(entry.Name, loaded.TemplateObjects, entry) { Handle = ++_sceneHandles, ListIndex = listed, Loaded = loaded };
        var additive = mode == LoadSceneMode.Additive && CurrentScene is not null;
        if (additive) info.Roots = ChildrenOf(0).Where(root => !before.Contains(root) && !loaded.TemplateObjects.Contains(root)).ToHashSet();
        LoadedScenes.Add(info);
        var scene = new Scene { Handle = info.Handle };
        if (additive)
        {
            SceneManager.RaiseLoaded(scene, LoadSceneMode.Additive);
            return loaded;
        }
        var previous = replaced ?? ActiveScene;
        CurrentScene = info;
        SceneManager.RaiseLoaded(scene, LoadSceneMode.Single);
        SceneManager.RaiseActiveSceneChanged(previous, ActiveScene);
        return loaded;
    }

    /// <summary>The place in the player's build list of a plan named like its level file, or null.</summary>
    private static int? ListedLevel(string name) =>
        _buildScenes is { } list && name.StartsWith("level", StringComparison.Ordinal)
            && int.TryParse(name.AsSpan("level".Length), out var index) && index >= 0 && index < list.Count ? index : null;
}

/// <summary>Reads the plan's JSON values.</summary>
internal static class PlanJson
{
    public static string Str(this JsonElement value, string name) => value.GetProperty(name).GetString() ?? "";
    /// <summary>A number the plan stores as a JSON number, or as text (<c>NaN</c>, <c>Infinity</c>, <c>-Infinity</c>) when it is not finite.</summary>
    public static float Number(this JsonElement value) => value.ValueKind == JsonValueKind.String
        ? float.Parse(value.GetString()!, System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture)
        : value.GetSingle();
    public static float Float(this JsonElement value, string name) => value.GetProperty(name).GetSingle();
    public static int Int(this JsonElement value, string name) => value.GetProperty(name).GetInt32();
    public static bool Bool(this JsonElement value, string name) => value.GetProperty(name).GetBoolean();
    /// <summary>A layer mask the plan stores as an unsigned number; the engine's masks are signed.</summary>
    public static int Mask(this JsonElement value, string name) => unchecked((int)value.GetProperty(name).GetUInt32());
    public static int? Index(this JsonElement value, string name) =>
        value.GetProperty(name).ValueKind == JsonValueKind.Null ? null : value.GetProperty(name).GetInt32();
    public static float[] Floats(this JsonElement value, string name) =>
        value.GetProperty(name).EnumerateArray().Select(item => item.Number()).ToArray();
    public static Vector2 Vec2(this JsonElement value, string name)
    {
        var v = value.Floats(name);
        return new Vector2(v[0], v[1]);
    }
    public static Color Rgba(this JsonElement value, string name)
    {
        var v = value.Floats(name);
        return new Color(v[0], v[1], v[2], v[3]);
    }
    public static T Variant<T>(this JsonElement value, string name) where T : struct, Enum =>
        Enum.Parse<T>(value.Str(name));
}
