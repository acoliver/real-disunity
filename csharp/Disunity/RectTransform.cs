using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

public sealed partial class RectTransform : Transform
{
    private PresentationCache<DisunityRect> _layout;
    private PresentationCache<DisunityRect> _extent;
    private PresentationCache<DisunityMatrix> _cameraMatrix;
    private bool _extentUsesCamera;

    public RectTransform() { }
    private unsafe DisunityRect Read()
    {
        var stamp = PresentationReadCache.Current(gameObject, PresentationReadRevision.Rect);
        if (_layout.TryRead(stamp, out var value, Handle)) return value;
        PresentationReadInstrumentation.Record(PresentationReadKind.Rect);
        DisunityHost.ThrowIfError(NativeBindings.disunity_rect_read(DisunityHost.WorldHandle, Handle, &value));
        return _layout.Store(stamp, value, Handle);
    }
    /// <summary>Sets the whole layout at once, so no intermediate state has min above max.</summary>
    internal void SetLayout(Vector2 anchorMin, Vector2 anchorMax, Vector2 pivot, Vector2 sizeDelta, Vector2 anchoredPosition)
    {
        var r = Read();
        (r.min_x, r.min_y, r.max_x, r.max_y) = (anchorMin.x, anchorMin.y, anchorMax.x, anchorMax.y);
        (r.pivot_x, r.pivot_y, r.size_x, r.size_y) = (pivot.x, pivot.y, sizeDelta.x, sizeDelta.y);
        (r.position_x, r.position_y) = (anchoredPosition.x, anchoredPosition.y);
        Write(r);
    }
    private unsafe void Write(DisunityRect value) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_rect_write(DisunityHost.WorldHandle, Handle, &value));
    public Vector2 anchorMin { get { var r = Read(); return new(r.min_x, r.min_y); } set { var r = Read(); r.min_x = value.x; r.min_y = value.y; Write(r); } }
    public Vector2 anchorMax { get { var r = Read(); return new(r.max_x, r.max_y); } set { var r = Read(); r.max_x = value.x; r.max_y = value.y; Write(r); } }
    public Vector2 pivot { get { var r = Read(); return new(r.pivot_x, r.pivot_y); } set { var r = Read(); r.pivot_x = value.x; r.pivot_y = value.y; Write(r); } }
    public Vector2 sizeDelta { get { var r = Read(); return new(r.size_x, r.size_y); } set { var r = Read(); r.size_x = value.x; r.size_y = value.y; Write(r); } }
    public Vector2 anchoredPosition { get { var r = Read(); return new(r.position_x, r.position_y); } set { var r = Read(); r.position_x = value.x; r.position_y = value.y; Write(r); } }
    /// <summary>Where the layout puts this rectangle's pivot in its parent's space, or null when its parent is no
    /// rectangle (a root canvas, placed by the screen).</summary>
    internal Vector2? LayoutPosition(Transform? ancestor)
    {
        if (ancestor is not RectTransform parent) return null;
        var r = Read();
        return new Vector2(r.position_x, r.position_y) + Offset(r, parent);
    }

    /// <summary>Sets the anchored position that puts the pivot at <paramref name="local"/> in the parent's space. A
    /// rectangle whose parent is no rectangle is left alone.</summary>
    internal void PlaceAt(Vector2 local)
    {
        if (transform.parent is not RectTransform parent) return;
        var r = Read();
        var position = local - Offset(r, parent);
        (r.position_x, r.position_y) = (position.x, position.y);
        Write(r);
    }

    /// <summary>The point of the parent's rectangle, measured from its pivot, that the anchors fix this pivot to.</summary>
    private static Vector2 Offset(DisunityRect r, RectTransform parent)
    {
        var size = parent.rect.size;
        var parentPivot = parent.pivot;
        var anchor = new Vector2(r.min_x + (r.max_x - r.min_x) * r.pivot_x, r.min_y + (r.max_y - r.min_y) * r.pivot_y);
        return new Vector2(size.x * (anchor.x - parentPivot.x), size.y * (anchor.y - parentPivot.y));
    }

    public Rect rect => ReadRect(default(NoRectFlushStats));

    internal unsafe Rect ReadRect<T>(T stats) where T : struct, IRectFlushStats
    {
        var objectHandle = gameObject.NativeHandle;
        var (width, height) = (DisunityHost.ViewportWidth, DisunityHost.ViewportHeight);
        var context = DisunityHost.ViewportKey;
        var stamp = PresentationReadCache.Current(gameObject, PresentationReadRevision.Extent, cameraLayout: true);
        if (!_extent.TryRead(ExtentStamp(stamp), out var value, context))
        {
            stats.Add(RectFlushWork.NativeMiss);
            PresentationReadInstrumentation.Record(PresentationReadKind.UiRect);
            var result = NativeBindings.disunity_ui_rect(DisunityHost.WorldHandle, objectHandle, width, height, &value);
            DisunityHost.ThrowIfError(result);
            _extentUsesCamera = result.detail != 0;
            _extent.Store(ExtentStamp(stamp), value, context);
        }
        return new(value.position_x, value.position_y, value.size_x, value.size_y);
    }
    /// <summary>The layout matrix a camera canvas gives this rectangle, or null when it has none.</summary>
    internal Matrix4x4? CameraLayoutMatrix()
    {
        var context = DisunityHost.ViewportKey;
        var stamp = PresentationReadCache.Current(gameObject, PresentationReadRevision.Extent, cameraLayout: true);
        if (!_cameraMatrix.TryRead(stamp, out var matrix, context))
        {
            matrix = _cameraMatrix.Store(stamp, RectTransformUtility.ReadCameraMatrix(this), context);
        }
        return RectTransformUtility.ToMatrix(matrix);
    }

    internal ulong ExtentCameraRevision(ulong revision) => _extentUsesCamera ? revision : 0;

    internal (PresentationStamp Stamp, ulong Viewport) ExtentInputs =>
        (new(PresentationReadCache.Local(gameObject, PresentationReadRevision.Extent),
            ExtentCameraRevision(PresentationReadCache.CameraLayoutRevision), 0), DisunityHost.ViewportKey);

    private PresentationStamp ExtentStamp(PresentationStamp stamp) =>
        _extentUsesCamera ? stamp : stamp with { Shared = 0 };
}
