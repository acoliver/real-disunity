using Disunity.Native;
using Disunity.Hosting;

namespace UnityEngine;

public sealed partial class Canvas
{
    private const float DefaultPlaneDistance = 100f;

    private Camera? _eventCamera;
    private bool _cameraModePending;

    // The native record holds a plane distance only in ScreenSpaceCamera mode; in the other modes the canvas keeps it
    // here and takes it into camera mode.
    private float _planeDistance = DefaultPlaneDistance;

    /// <summary>How far in front of its camera a ScreenSpaceCamera canvas is drawn. It can be set in any mode and is
    /// used once the canvas renders through a camera; it starts at 100.</summary>
    public float planeDistance
    {
        get
        {
            var c = Read();
            return c.mode == (uint)RenderMode.ScreenSpaceCamera ? c.plane_distance : _planeDistance;
        }
        set
        {
            _planeDistance = value;
            var c = Read();
            if (c.mode != (uint)RenderMode.ScreenSpaceCamera) return;
            c.plane_distance = value;
            Write(c);
        }
    }

    /// <summary>
    /// How the root canvas is drawn. A canvas set to ScreenSpaceCamera with no camera yet draws as an overlay and
    /// reports ScreenSpaceCamera; it renders through the camera as soon as <see cref="worldCamera"/> is set.
    /// </summary>
    public RenderMode renderMode
    {
        get
        {
            var root = rootCanvas;
            var mode = (RenderMode)root.Read().mode;
            return root._cameraModePending && mode == RenderMode.ScreenSpaceOverlay ? RenderMode.ScreenSpaceCamera : mode;
        }
        set
        {
            var c = Read();
            var inCameraMode = c.mode == (uint)RenderMode.ScreenSpaceCamera;
            _cameraModePending = false;
            if (value == RenderMode.ScreenSpaceCamera && inCameraMode) return;
            if (inCameraMode) _planeDistance = c.plane_distance;
            if (value == RenderMode.ScreenSpaceCamera) { EnterCameraMode(c); return; }
            c.mode = (uint)value;
            Write(c);
        }
    }

    private void EnterCameraMode(DisunityCanvas c)
    {
        if (_eventCamera != null)
        {
            DisunityHost.RenderThroughCamera(this, _eventCamera, _planeDistance);
            return;
        }
        c.mode = (uint)RenderMode.ScreenSpaceOverlay;
        Write(c);
        _cameraModePending = true;
    }

    /// <summary>Sorts this canvas by its own layer and order instead of its parent's. Stored; sorting does not read it yet.</summary>
    public bool overrideSorting { get => Read().override_sorting == 1; set { var c = Read(); c.override_sorting = value ? 1u : 0u; Write(c); } }

    public int sortingLayerID { get => Read().sorting_layer; set { var c = Read(); c.sorting_layer = value; Write(c); } }

    /// <summary>The name of the registered layer with <see cref="sortingLayerID"/>, or an empty string for an id no layer has.
    /// Setting a name no layer has keeps the current layer and logs a warning once per name.</summary>
    public string sortingLayerName
    {
        get => SortingLayer.IDToName(sortingLayerID);
        set { if (SortingLayer.TryResolve(value, out var id)) sortingLayerID = id; }
    }

    /// <summary>The display the canvas targets. Stored; the engine has one display.</summary>
    public int targetDisplay { get => (int)Read().target_display; set { var c = Read(); c.target_display = checked((uint)value); Write(c); } }

    public AdditionalCanvasShaderChannels additionalShaderChannels
    {
        get => (AdditionalCanvasShaderChannels)Read().additional_shader_channels;
        set { var c = Read(); c.additional_shader_channels = (uint)value; Write(c); }
    }

    /// <summary>
    /// The sprite pixels per unit that images on this canvas size their borders by. A nested canvas reads its root's
    /// value; a value set on it is stored and takes effect while the canvas is a root.
    /// </summary>
    public float referencePixelsPerUnit
    {
        get => rootCanvas.Read().reference_pixels_per_unit;
        set { var c = Read(); c.reference_pixels_per_unit = value; Write(c); }
    }

    /// <summary>The root canvas camera. The setter configures this canvas for use as a root.</summary>
    /// <exception cref="NotSupportedException">Set to null on a ScreenSpaceCamera canvas, which cannot draw without a camera.</exception>
    public Camera? worldCamera
    {
        get
        {
            var root = rootCanvas;
            var c = root.Read();
            return c.mode == (uint)RenderMode.ScreenSpaceCamera ? DisunityHost.ResolveCanvasCamera(c.camera_component) : root._eventCamera;
        }
        set
        {
            var c = Read();
            if (c.mode == (uint)RenderMode.ScreenSpaceCamera)
            {
                if (value == null) throw new NotSupportedException("Canvas.worldCamera = null on a ScreenSpaceCamera canvas is not supported");
                DisunityHost.RenderThroughCamera(this, value, c.plane_distance);
                return;
            }
            _eventCamera = value;
            if (_cameraModePending && value != null)
            {
                _cameraModePending = false;
                DisunityHost.RenderThroughCamera(this, value, _planeDistance);
            }
        }
    }

    /// <summary>How many times a root search looked up the Canvas on an object; tests use it to see repeated
    /// searches reuse the answer.</summary>
    internal static long CanvasLookups;

    /// <summary>How many times a root read walked the parents; tests use it to see repeated reads reuse the root.</summary>
    internal static long RootSearches;

    /// <summary>True when no enabled canvas sits above this one.</summary>
    public bool isRootCanvas => ReferenceEquals(rootCanvas, this);

    /// <summary>The topmost enabled canvas on the chain of parents, or this canvas when none is above it.</summary>
    public Canvas rootCanvas
    {
        get
        {
            var key = RootKey();
            if (_rootKey == key && _root is { } known && known.Life < ComponentLife.Hidden) return known;
            RootSearches++;
            var root = this;
            for (var parent = transform.parent; parent != null; parent = parent.parent)
            {
                var above = CanvasOn(parent.gameObject);
                if (above != null && above.enabled) root = above;
            }
            (_root, _rootKey) = (root, key);
            return root;
        }
    }

    // The root depends only on the parent chain, which canvases exist and which are enabled. The world counts every
    // parent change and every enabled change, so the root is searched again only after one of them or after a
    // Canvas joins or leaves.
    private readonly record struct CanvasRootKey(ulong World, ulong Hierarchy, ulong Enabled, int Canvases);

    private Canvas? _root;
    private CanvasRootKey _rootKey = new(0, ulong.MaxValue, ulong.MaxValue, -1);

    private static CanvasRootKey RootKey()
    {
        var (hierarchy, _, enabled) = PresentationReadCache.Membership;
        return new(DisunityHost.WorldHandle, hierarchy, enabled, DisunityHost.NativeComponentVersion<Canvas>());
    }

    // The Canvas on an object, remembered until a Canvas joins or leaves the world. A remembered canvas that is
    // being destroyed (hidden, still listed until the frame ends) is looked up again, as GetComponent skips it.
    private static Canvas? CanvasOn(GameObject owner)
    {
        var version = DisunityHost.NativeComponentVersion<Canvas>();
        if (owner.CanvasStamp == version && (owner.OwnCanvas is not { } known || known.Life < ComponentLife.Hidden))
            return owner.OwnCanvas;
        CanvasLookups++;
        owner.OwnCanvas = owner.GetComponent<Canvas>();
        owner.CanvasStamp = version;
        return owner.OwnCanvas;
    }

    /// <summary>The size in pixels of the display the canvas draws to: the screen in every render mode, whatever
    /// rectangle its camera covers (the engine's choice, since a frame has one display).</summary>
    public Vector2 renderingDisplaySize => new(Screen.width, Screen.height);

    /// <summary>The screen for a screen-space canvas; in world space the world camera's pixels, or the screen without one.</summary>
    public Rect pixelRect
    {
        get
        {
            var camera = (RenderMode)Read().mode == RenderMode.WorldSpace ? worldCamera : null;
            return camera != null ? camera.pixelRect : new Rect(0, 0, Screen.width, Screen.height);
        }
    }
}
