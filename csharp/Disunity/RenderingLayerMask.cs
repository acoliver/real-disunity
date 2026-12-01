namespace UnityEngine;

/// <summary>A 32-bit mask of rendering-layer slots, named by the player scene's TagManager.</summary>
public struct RenderingLayerMask
{
    private const int Count = 32;
    private static readonly string[] Names = BuiltInNames();

    public uint value { get; set; }

    public static RenderingLayerMask defaultRenderingLayerMask => 1u;

    public static implicit operator uint(RenderingLayerMask mask) => mask.value;
    public static implicit operator RenderingLayerMask(uint intVal) => new() { value = intVal };
    public static implicit operator int(RenderingLayerMask mask) => unchecked((int)mask.value);
    public static implicit operator RenderingLayerMask(int intVal) => new() { value = unchecked((uint)intVal) };

    private static string[] BuiltInNames()
    {
        var names = new string[Count];
        names[0] = "Default";
        return names;
    }

    internal static void SetNames(IReadOnlyList<string> names)
    {
        ArgumentNullException.ThrowIfNull(names);
        if (names.Count > Count) throw new ArgumentException($"there are {Count} rendering layers, not {names.Count}", nameof(names));
        for (var layer = 0; layer < Count; layer++) Names[layer] = layer < names.Count ? names[layer] ?? "" : "";
    }

    internal static void ClearNames() => BuiltInNames().CopyTo(Names, 0);

    public static string RenderingLayerToName(int layer) => layer is >= 0 and < Count ? Names[layer] ?? "" : "";

    public static int NameToRenderingLayer(string layerName)
    {
        ArgumentNullException.ThrowIfNull(layerName);
        return layerName.Length == 0 ? -1 : Array.IndexOf(Names, layerName);
    }

    public static uint GetMask(params string[] renderingLayerNames) => GetMask((ReadOnlySpan<string>)renderingLayerNames);

    public static uint GetMask(ReadOnlySpan<string> renderingLayerNames)
    {
        var mask = 0u;
        foreach (var name in renderingLayerNames)
            if (NameToRenderingLayer(name) is var layer and >= 0) mask |= 1u << layer;
        return mask;
    }

    public static int GetDefinedRenderingLayerCount() => Names.Count(name => !string.IsNullOrEmpty(name));
    public static int GetLastDefinedRenderingLayerIndex() => Array.FindLastIndex(Names, name => !string.IsNullOrEmpty(name));

    public static uint GetDefinedRenderingLayersCombinedMaskValue()
    {
        var mask = 0u;
        for (var layer = 0; layer < Count; layer++)
            if (!string.IsNullOrEmpty(Names[layer])) mask |= 1u << layer;
        return mask;
    }

    public static string[] GetDefinedRenderingLayerNames() => Names.Where(name => !string.IsNullOrEmpty(name)).ToArray();
    public static int[] GetDefinedRenderingLayerValues() => Enumerable.Range(0, Count).Where(layer => !string.IsNullOrEmpty(Names[layer])).ToArray();
    public static int GetRenderingLayerCount() => Count;
}
