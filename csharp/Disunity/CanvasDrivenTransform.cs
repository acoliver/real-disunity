using Disunity.Hosting;

namespace UnityEngine;

public sealed partial class Canvas
{
    /// <summary>
    /// Gives the transform of each enabled root overlay canvas the pose layout draws it at: its pivot at
    /// <c>pivot * screen</c>, no rotation and the canvas's scale factor on every axis. A scene stores
    /// such a root with whatever transform the editor last saw, often a zero scale, because the
    /// canvas drives it. Layout places the canvas itself, so this changes nothing on screen; it makes
    /// the transform that scripts read (<c>lossyScale</c>, <c>TransformPoint</c>) agree with it. Text
    /// that sizes its glyph outlines from its <c>lossyScale</c> draws nothing while the root is zero.
    /// </summary>
    internal static void DriveOverlayRoots()
    {
        var screen = new Vector2(DisunityHost.ViewportWidth, DisunityHost.ViewportHeight);
        foreach (var canvas in DisunityHost.NativeComponentsOf<Canvas>())
        {
            if (!canvas.isActiveAndEnabled || !canvas.isRootCanvas || canvas.renderMode != RenderMode.ScreenSpaceOverlay) continue;
            if (canvas.transform is not RectTransform rect) continue;
            var factor = canvas.scaleFactor;
            var pivot = rect.pivot;
            var position = new Vector3(pivot.x * screen.x, pivot.y * screen.y, 0f);
            var scale = new Vector3(factor, factor, factor);
            if (rect.localPosition != position) rect.localPosition = position;
            if (rect.localRotation != Quaternion.identity) rect.localRotation = Quaternion.identity;
            if (rect.localScale != scale) rect.localScale = scale;
        }
    }
}
