using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

/// <summary>Conversions between screen points and rectangles. Camera canvases use the native
/// layout matrix; other rectangles use the managed transform.</summary>
public static class RectTransformUtility
{
    /// <summary>The ray through a screen point. With no camera (a screen-space overlay) it starts at (x, y, -100)
    /// and runs along +z; the starting depth is the engine's choice. With a camera it is the camera's own ray.</summary>
    public static Ray ScreenPointToRay(Camera? cam, Vector2 screenPos) =>
        cam == null ? new Ray(new Vector3(screenPos.x, screenPos.y, -100f), Vector3.forward) : cam.ScreenPointToRay(screenPos);

    /// <summary>Intersects the screen ray with the plane of the rectangle (through its position, facing against its forward axis).</summary>
    public static bool ScreenPointToWorldPointInRectangle(RectTransform rect, Vector2 screenPoint, Camera? cam, out Vector3 worldPoint)
    {
        worldPoint = Vector3.zero;
        if (!IsUsable(rect)) { return false; }
        return ScreenPointToWorld(rect, screenPoint, cam, CameraLayoutMatrix(rect), out worldPoint);
    }

    private static bool ScreenPointToWorld(RectTransform rect, Vector2 point, Camera? cam, Matrix4x4? layout, out Vector3 worldPoint)
    {
        worldPoint = Vector3.zero;
        var ray = ScreenPointToRay(cam, point);
        var plane = layout is { } matrix
            ? new Plane(Vector3.Cross(matrix.MultiplyVector(Vector3.up).normalized,
                matrix.MultiplyVector(Vector3.right).normalized), matrix.GetPosition())
            : new Plane(rect.rotation * Vector3.back, rect.position);
        var enter = 0f;
        if (!plane.Raycast(ray, ref enter)) { return false; }
        worldPoint = ray.GetPoint(enter);
        return true;
    }

    /// <summary>The hit point in the rectangle's own space; zero when the ray misses the plane.</summary>
    public static bool ScreenPointToLocalPointInRectangle(RectTransform rect, Vector2 screenPoint, Camera? cam, out Vector2 localPoint)
    {
        localPoint = Vector2.zero;
        if (!IsUsable(rect)) { return false; }
        var layout = CameraLayoutMatrix(rect);
        if (!ScreenPointToWorld(rect, screenPoint, cam, layout, out var world)) { return false; }
        var local = (layout?.inverse ?? rect.worldToLocalMatrix).MultiplyPoint3x4(world);
        localPoint = new Vector2(local.x, local.y);
        return true;
    }

    private static bool IsUsable(RectTransform? rect) =>
        rect is not null && rect.gameObject is not null && !rect.Destroyed;

    private static unsafe Matrix4x4? CameraLayoutMatrix(RectTransform rect)
    {
        DisunityMatrix matrix;
        DisunityHost.ThrowIfError(NativeBindings.disunity_ui_camera_rect_matrix(DisunityHost.WorldHandle,
            rect.gameObject.NativeHandle, DisunityHost.ViewportWidth, DisunityHost.ViewportHeight, &matrix));
        if (matrix.m15 == 0) return null;
        return new Matrix4x4(new Vector4(matrix.m0, matrix.m1, matrix.m2, matrix.m3),
            new Vector4(matrix.m4, matrix.m5, matrix.m6, matrix.m7), new Vector4(matrix.m8, matrix.m9, matrix.m10, matrix.m11),
            new Vector4(matrix.m12, matrix.m13, matrix.m14, matrix.m15));
    }

    public static bool RectangleContainsScreenPoint(RectTransform rect, Vector2 screenPoint, Camera? cam) =>
        RectangleContainsScreenPoint(rect, screenPoint, cam, Vector4.zero);

    /// <summary>The offset (left, bottom, right, top) shrinks the tested rectangle from each side, which is the engine's choice of sign.</summary>
    public static bool RectangleContainsScreenPoint(RectTransform rect, Vector2 screenPoint, Camera? cam, Vector4 offset)
    {
        if (!ScreenPointToLocalPointInRectangle(rect, screenPoint, cam, out var local)) { return false; }
        var r = rect.rect;
        var inner = Rect.MinMaxRect(r.xMin + offset.x, r.yMin + offset.y, r.xMax - offset.z, r.yMax - offset.w);
        return inner.Contains(local);
    }

    /// <summary>The screen point of a world point: the point itself with no camera, else the camera's projection.</summary>
    public static Vector2 WorldToScreenPoint(Camera? cam, Vector3 worldPoint)
    {
        if (cam == null) { return new Vector2(worldPoint.x, worldPoint.y); }
        var screen = cam.WorldToScreenPoint(worldPoint);
        return new Vector2(screen.x, screen.y);
    }

    /// <summary>Returns the point unchanged: the engine does not snap UI to whole pixels here.</summary>
    public static Vector2 PixelAdjustPoint(Vector2 point, Transform elementTransform, Canvas canvas) => point;

    /// <summary>Returns the rectangle unchanged, for the same reason as <see cref="PixelAdjustPoint"/>.</summary>
    public static Rect PixelAdjustRect(RectTransform rectTransform, Canvas canvas) => rectTransform.rect;

    public static void FlipLayoutAxes(RectTransform rect, bool keepPositioning, bool recursive)
    {
        FlipLayoutOnAxis(rect, 0, keepPositioning, recursive);
        FlipLayoutOnAxis(rect, 1, keepPositioning, recursive);
    }

    /// <summary>Mirrors the pivot on an axis (0 for x, 1 for y). Unless <paramref name="keepPositioning"/>, it also
    /// mirrors the anchors and the anchored position. Children are always mirrored with their positioning.</summary>
    public static void FlipLayoutOnAxis(RectTransform rect, int axis, bool keepPositioning, bool recursive)
    {
        if (axis is not (0 or 1)) { throw new ArgumentOutOfRangeException(nameof(axis), "axis must be 0 or 1"); }
        if (recursive)
        {
            for (var i = 0; i < rect.childCount; i++)
            {
                if (rect.GetChild(i) is RectTransform child) { FlipLayoutOnAxis(child, axis, false, true); }
            }
        }
        var pivot = rect.pivot;
        if (axis == 0) { pivot.x = 1f - pivot.x; } else { pivot.y = 1f - pivot.y; }
        rect.pivot = pivot;
        if (keepPositioning) { return; }
        FlipPlacement(rect, axis);
    }

    private static void FlipPlacement(RectTransform rect, int axis)
    {
        var (min, max, position) = (rect.anchorMin, rect.anchorMax, rect.anchoredPosition);
        if (axis == 0) { (min.x, max.x, position.x) = (1f - rect.anchorMax.x, 1f - rect.anchorMin.x, -position.x); }
        else { (min.y, max.y, position.y) = (1f - rect.anchorMax.y, 1f - rect.anchorMin.y, -position.y); }
        rect.SetLayout(min, max, rect.pivot, rect.sizeDelta, position);
    }
}
