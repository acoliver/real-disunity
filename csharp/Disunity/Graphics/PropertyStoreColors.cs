namespace UnityEngine;

/// <summary>
/// The one place where a material or property-block color meets the project's color space. Property blocks are converted to linear
/// in linear space and read back as set. Material colors retain their original value while the vector slot holds the shader-space
/// value; HDR colors pass through, and other colors follow the same conversion. Vectors are never converted, and gamma space converts
/// nothing. Shader globals preserve their values and do not use these conversions.
/// </summary>
internal sealed partial class PropertyStore
{
    private static bool InLinearSpace => QualitySettings.activeColorSpace == ColorSpace.Linear;

    /// <summary>The value the shader reads for <paramref name="color"/>.</summary>
    internal static Color ToShader(Color color) => InLinearSpace ? color.linear : color;

    /// <summary>The color a game set, from the value the shader reads.</summary>
    internal static Color FromShader(Color stored) => InLinearSpace ? stored.gamma : stored;

    internal void SetColor(int id, Color color) => Vectors[id] = ToShader(color);

    internal Color GetColor(int id) => FromShader(Vectors.GetValueOrDefault(id));

    internal void SetMaterialColor(int id, Color color, bool hdr)
    {
        MaterialColors[id] = color;
        Vectors[id] = hdr ? color : ToShader(color);
    }

    internal Color GetMaterialColor(int id, bool hdr) => MaterialColors.TryGetValue(id, out var color)
        ? color
        : hdr ? (Color)Vectors.GetValueOrDefault(id) : FromShader((Color)Vectors.GetValueOrDefault(id));

    internal void ChangeMaterialColorSpace(int id, bool hdr)
    {
        if (MaterialColors.TryGetValue(id, out var color)) Vectors[id] = hdr ? color : ToShader(color);
    }

    internal void SetLerpedMaterialColor(int id, Vector4 value, bool hdr)
    {
        MaterialColors[id] = hdr ? (Color)value : FromShader((Color)value);
        Vectors[id] = value;
    }

    internal void SetColorArray(int id, Color[]? values, string member) => ColorArrays[id] = MapColors(PropertyStore.Copy(values, member), ToShader);

    internal void SetColorArray(int id, List<Color>? values, string member) => ColorArrays[id] = MapColors(PropertyStore.Copy(values, member), ToShader);

    internal Color[]? GetColorArray(int id) => ColorArrays.TryGetValue(id, out var held) ? MapColors((Color[])held.Clone(), FromShader) : null;

    internal void GetColorArray(int id, List<Color> destination) => Fill(GetColorArray(id), destination);

    private static Color[] MapColors(Color[] colors, Func<Color, Color> convert)
    {
        for (var index = 0; index < colors.Length; index++) colors[index] = convert(colors[index]);
        return colors;
    }
}
