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

    /// <summary>Intersects the screen ray with the plane spanned by the rectangle's transformed X and Y axes.</summary>
    public static bool ScreenPointToWorldPointInRectangle(RectTransform rect, Vector2 screenPoint, Camera? cam, out Vector3 worldPoint)
    {
        worldPoint = Vector3.zero;
        if (!IsUsable(rect)) { return false; }
        var matrix = CameraLayoutMatrix(rect) ?? rect.localToWorldMatrix;
        return IntersectRectangle(matrix, ScreenPointToRay(cam, screenPoint), out worldPoint, out _);
    }

    // Each component of right × up is the signed area in one coordinate plane. Use double
    // products so small scales survive and nearly parallel float axes retain their difference.
    private static double Area(Vector3 a, Vector3 b, int i, int j) =>
        (double)a[i] * b[j] - (double)a[j] * b[i];

    private static double MaxComponent(Vector3 axis) =>
        Math.Max(Math.Abs(axis.x), Math.Max(Math.Abs(axis.y), Math.Abs(axis.z)));

    private static bool IntersectRectangle(in Matrix4x4 matrix, Ray ray, out Vector3 worldPoint, out int dominantAxis)
    {
        worldPoint = Vector3.zero;
        Vector3 right = matrix.GetColumn(0);
        Vector3 up = matrix.GetColumn(1);
        var x = Area(right, up, 1, 2);
        var y = Area(right, up, 2, 0);
        var z = Area(right, up, 0, 1);
        var largest = Math.Max(Math.Abs(x), Math.Max(Math.Abs(y), Math.Abs(z)));
        dominantAxis = largest == Math.Abs(z) ? 2 : largest == Math.Abs(y) ? 1 : 0;
        // Composing rotations can round a collapsed line's two columns differently. Allow
        // two float spacings at unity, relative to both axes so a short axis can still span a plane.
        const double roundoff = 2.0 / (1 << 23);
        if (!double.IsFinite(largest) || largest <= roundoff * MaxComponent(right) * MaxComponent(up)) { return false; }

        // Plane normalizes its input with an absolute cutoff. Give it a direction independent of area.
        var normal = new Vector3((float)(x / largest), (float)(y / largest), (float)(z / largest));
        var plane = new Plane(normal, matrix.GetPosition());
        var enter = 0f;
        if (!plane.Raycast(ray, ref enter) || !float.IsFinite(enter)) { return false; }
        worldPoint = ray.GetPoint(enter);
        return true;
    }

    /// <summary>The hit point in the rectangle's own space; zero when the ray misses the plane.</summary>
    public static bool ScreenPointToLocalPointInRectangle(RectTransform rect, Vector2 screenPoint, Camera? cam, out Vector2 localPoint)
    {
        localPoint = Vector2.zero;
        if (!IsUsable(rect)) { return false; }
        var matrix = CameraLayoutMatrix(rect) ?? rect.localToWorldMatrix;
        if (!IntersectRectangle(matrix, ScreenPointToRay(cam, screenPoint), out var world, out var axis)) { return false; }

        // Solve in the projection with the largest area. The third column can vanish even
        // when the rectangle has two independent axes, so a full inverse need not exist.
        var i = (axis + 1) % 3;
        var j = (axis + 2) % 3;
        Vector3 right = matrix.GetColumn(0);
        Vector3 up = matrix.GetColumn(1);
        var delta = world - matrix.GetPosition();
        var area = Area(right, up, i, j);
        var x = (float)(Area(delta, up, i, j) / area);
        var y = (float)(Area(right, delta, i, j) / area);
        if (!float.IsFinite(x) || !float.IsFinite(y)) { return false; }
        localPoint = new Vector2(x, y);
        return true;
    }

    private static bool IsUsable(RectTransform? rect) =>
        rect is not null && rect.gameObject is not null && !rect.Destroyed;

    private static Matrix4x4? CameraLayoutMatrix(RectTransform rect) => rect.CameraLayoutMatrix();

    internal static Matrix4x4? CameraLayoutMatrixUncached(RectTransform rect) =>
        ToMatrix(ReadCameraMatrix(rect));

    internal static unsafe DisunityMatrix ReadCameraMatrix(RectTransform rect)
    {
        DisunityMatrix matrix;
        PresentationReadInstrumentation.Record(PresentationReadKind.CameraRectMatrix);
        DisunityHost.ThrowIfError(NativeBindings.disunity_ui_camera_rect_matrix(DisunityHost.WorldHandle,
            rect.gameObject.NativeHandle, DisunityHost.ViewportWidth, DisunityHost.ViewportHeight, &matrix));
        return matrix;
    }

    internal static Matrix4x4? ToMatrix(DisunityMatrix matrix)
    {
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
