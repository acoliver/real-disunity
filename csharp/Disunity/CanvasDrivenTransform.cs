using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

public sealed partial class Canvas
{
    /// <summary>Updates the script-visible pose of each screen-space root before UI callbacks.
    /// Layout already draws at this pose even when the scene stores a different transform.</summary>
    internal static void DriveScreenRoots()
    {
        foreach (var canvas in DisunityHost.NativeComponentsOf<Canvas>())
        {
            if (!canvas.isActiveAndEnabled || !canvas.isRootCanvas || canvas.transform is not RectTransform rect) continue;
            if (canvas.worldCamera != null && canvas.renderMode == RenderMode.ScreenSpaceCamera)
            {
                canvas.DriveCameraRoot(rect);
            }
            else if (canvas.renderMode != RenderMode.WorldSpace)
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
        if (rect.localPosition != position) rect.localPosition = position;
        if (rect.localRotation != rotation) rect.localRotation = rotation;
        if (rect.localScale != scale) rect.localScale = scale;
    }
}
