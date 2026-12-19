using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

public sealed partial class Canvas
{
    /// <summary>Updates the script-visible pose of each screen-space root before UI callbacks, so world
    /// queries under the canvas agree with the camera and layout that draw it.</summary>
    /// <summary>How many times the canvas update searched every canvas for screen roots; tests use it to see an
    /// unchanged hierarchy is searched once.</summary>
    internal static long ScreenRootScans;

    // The active, enabled root canvases in update order, and the world counts they were found under. Whether a canvas
    // is one depends only on the hierarchy, activation, enabled states and which canvases exist.
    private static (Canvas Canvas, RectTransform Rect)[] _screenRoots = [];
    private static (ulong World, ulong Hierarchy, ulong Activity, ulong Enabled, int Canvases) _screenRootsKey = (0, 0, 0, 0, -1);

    private static (Canvas Canvas, RectTransform Rect)[] ScreenRoots()
    {
        var (hierarchy, activity, enabled) = PresentationReadCache.Membership;
        var key = (DisunityHost.WorldHandle, hierarchy, activity, enabled, DisunityHost.NativeComponentVersion<Canvas>());
        if (key == _screenRootsKey) return _screenRoots;
        ScreenRootScans++;
        var roots = new List<(Canvas, RectTransform)>();
        foreach (var canvas in DisunityHost.NativeComponentsOf<Canvas>())
            if (canvas.isActiveAndEnabled && canvas.isRootCanvas && canvas.transform is RectTransform rect) roots.Add((canvas, rect));
        (_screenRoots, _screenRootsKey) = (roots.ToArray(), key);
        return _screenRoots;
    }

    internal static void DriveScreenRoots()
    {
        foreach (var (canvas, rect) in ScreenRoots())
        {
            if (canvas.Life >= ComponentLife.Hidden || canvas.gameObject.IsDestroyed) continue;
            var mode = (RenderMode)canvas.Read().mode;
            if (mode == RenderMode.ScreenSpaceCamera)
            {
                canvas.DriveCameraRoot(rect);
            }
            else if (mode == RenderMode.ScreenSpaceOverlay)
            {
                var pivot = rect.pivot;
                var factor = canvas.scaleFactor;
                Drive(rect, new Vector3(pivot.x * DisunityHost.ViewportWidth, pivot.y * DisunityHost.ViewportHeight, 0f),
                    Quaternion.identity, new Vector3(factor, factor, factor));
            }
        }
    }

    private unsafe void DriveCameraRoot(RectTransform rect)
    {
        DisunityTransform pose;
        DisunityHost.ThrowIfError(NativeBindings.disunity_ui_camera_canvas_pose(DisunityHost.WorldHandle, gameObject.NativeHandle,
            DisunityHost.ViewportWidth, DisunityHost.ViewportHeight, &pose));
        if (pose.sx != 0f)
            Drive(rect, new Vector3(pose.x, pose.y, pose.z), new Quaternion(pose.qx, pose.qy, pose.qz, pose.qw), new Vector3(pose.sx, pose.sy, pose.sz));
    }

    private static void Drive(RectTransform rect, Vector3 position, Quaternion rotation, Vector3 scale)
    {
        Place(rect, position, rotation);
        if (rect.localScale != scale) rect.localScale = scale;
    }

    private static void Place(RectTransform rect, Vector3 position, Quaternion rotation)
    {
        if (rect.localPosition != position) rect.localPosition = position;
        if (rect.localRotation != rotation) rect.localRotation = rotation;
    }
}
