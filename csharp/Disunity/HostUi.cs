using Disunity.Native;
using UnityEngine;
using UnityEngine.UI;

namespace Disunity.Hosting;

public static partial class DisunityHost
{
    internal static uint ViewportWidth { get; private set; } = 800;
    internal static uint ViewportHeight { get; private set; } = 600;
    public static void SetViewport(uint width, uint height)
    {
        if (width == 0 || height == 0 || width > 16384 || height > 16384) throw new ArgumentOutOfRangeException(nameof(width));
        if (ViewportWidth == width && ViewportHeight == height) return;
        ViewportWidth = width;
        ViewportHeight = height;
        RectDimensionMessages.MarkViewport();
    }
    /// <summary>
    /// Scales the canvas with the screen, as a <c>CanvasScaler</c> in ScaleWithScreenSize mode
    /// matching width or height does: the factor is <c>(width / reference.x)^(1 - match) *
    /// (height / reference.y)^match</c> on the current viewport.
    /// </summary>
    public static unsafe void ScaleWithScreenSize(Canvas canvas, Vector2 referenceResolution, float matchWidthOrHeight)
    {
        ArgumentNullException.ThrowIfNull(canvas);
        var scale = new DisunityCanvasScale
        {
            mode = 1,
            reference_x = referenceResolution.x,
            reference_y = referenceResolution.y,
            match_height = matchWidthOrHeight,
        };
        ThrowIfError(NativeBindings.disunity_canvas_scale_write(WorldHandle, canvas.Handle, &scale));
        RectDimensionMessages.MarkSubtree(canvas.gameObject);
    }
    /// <summary>
    /// Renders the canvas in ScreenSpaceCamera mode through <paramref name="camera"/>, at
    /// <paramref name="planeDistance"/> in front of it, as setting <c>worldCamera</c> on a
    /// ScreenSpaceCamera canvas does in Unity. The canvas takes the camera's orthographic size
    /// when this is called.
    /// </summary>
    public static void RenderThroughCamera(Canvas canvas, Camera camera, float planeDistance)
    {
        ArgumentNullException.ThrowIfNull(canvas);
        ArgumentNullException.ThrowIfNull(camera);
        var value = canvas.Read();
        value.mode = (uint)RenderMode.ScreenSpaceCamera;
        value.camera_component = camera.Handle;
        value.orthographic_size = camera.orthographicSize;
        value.plane_distance = planeDistance;
        canvas.Write(value);
    }

    public static unsafe Font RegisterFont(byte[] bytes)
    {
        ArgumentNullException.ThrowIfNull(bytes);
        ulong handle;
        fixed (byte* pointer = bytes)
            ThrowIfError(NativeBindings.disunity_font_register(WorldHandle, pointer, checked((uint)bytes.Length), &handle));
        var font = new Font(handle, WorldHandle) { FontData = (byte[])bytes.Clone() };
        Fonts.Add(handle, font);
        return font;
    }
    private static readonly Dictionary<ulong, Font> Fonts = new();
    internal static Font ResolveFont(ulong handle) => Fonts[handle];
    public static unsafe Text CreateText(GameObject owner, Font font)
    {
        ArgumentNullException.ThrowIfNull(font);
        if (font.World != WorldHandle) throw new ArgumentException("font belongs to another world");
        ulong handle;
        ThrowIfError(NativeBindings.disunity_ui_create(WorldHandle, owner.NativeHandle, 2, font.Handle, &handle));
        var text = new Text { Handle = handle, gameObject = owner };
        NativeComponents.Add(handle, text);
        return text;
    }
}
