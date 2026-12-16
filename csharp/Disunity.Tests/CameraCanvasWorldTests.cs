using Disunity.Hosting;
using UnityEngine;

/// <summary>World queries on a screen-space camera canvas agree with the camera that draws it: projecting a
/// rectangle's world corners through that camera gives the pixels where the rectangle is drawn and hit.</summary>
internal static class CameraCanvasWorldTests
{
    private const int Width = 1280;
    private const int Height = 720;
    private const float PlaneDistance = 30f;

    [ManagedTest("CameraCanvasWorldTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 274)]
    public static void Run()
    {
        var failures = new List<string>();
        foreach (var factor in new[] { 1f, 0.5f })
        {
            Check($"camera canvas at scale factor {factor}", failures, () => CameraCorners(factor));
        }
        Check("camera canvas follows its live camera", failures, LiveCameraZoom);
        Check("nested rectangle on a camera canvas", failures, NestedCorners);
        Check("screen point round trip on a camera canvas", failures, RoundTrip);
        Check("tooltip-style centre from projected corners", failures, TooltipCentre);
        Check("overlay canvas world corners stay in pixels", failures, OverlayCorners);
        Check("retired canvas camera can be explicitly replaced", failures, RetiredCameraReplacement);
        if (failures.Count > 0) throw new InvalidOperationException(string.Join("\n", failures));
        Console.WriteLine("PASS: camera canvas world queries agree with the drawing camera");
    }

    private static void Check(string name, List<string> failures, Action scenario)
    {
        DisunityHost.LoadWorld();
        try
        {
            DisunityHost.SetViewport(Width, Height);
            scenario();
            Console.WriteLine($"CASE PASS: {name}");
        }
        catch (Exception error)
        {
            failures.Add($"{name}: {error.Message}");
            Console.WriteLine($"CASE FAIL: {name}: {error.Message}");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static RectTransform RectUnder(Transform? parent)
    {
        var rect = new GameObject().AddComponent<RectTransform>();
        rect.SetParent(parent, false);
        return rect;
    }

    private static Camera UiCamera()
    {
        var camera = new GameObject("UICamera").AddComponent<Camera>();
        camera.orthographic = true;
        camera.orthographicSize = 3;
        camera.transform.position = new Vector3(17, 23, -10);
        return camera;
    }

    private static (Canvas Canvas, RectTransform Root, Camera Camera) CameraCanvas(float factor)
    {
        var root = RectUnder(null);
        var canvas = root.gameObject.AddComponent<Canvas>();
        var camera = UiCamera();
        DisunityHost.RenderThroughCamera(canvas, camera, PlaneDistance);
        if (factor != 1f) canvas.scaleFactor = factor;
        return (canvas, root, camera);
    }

    /// <summary>A 24 by 21 unit rectangle pinned to the top left, 8 units in and 6 units down.</summary>
    private static RectTransform TopLeftButton(Transform parent)
    {
        var button = RectUnder(parent);
        button.anchorMin = button.anchorMax = new Vector2(0, 1);
        button.pivot = new Vector2(0, 1);
        button.anchoredPosition = new Vector2(8, -6);
        button.sizeDelta = new Vector2(24, 21);
        return button;
    }

    /// <summary>The pixel corners of <see cref="TopLeftButton"/> in GetWorldCorners order.</summary>
    private static Vector2[] ButtonPixels(float factor)
    {
        float left = 8 * factor, right = 32 * factor, top = Height - 6 * factor, bottom = Height - 27 * factor;
        return [new(left, bottom), new(left, top), new(right, top), new(right, bottom)];
    }

    private static Vector2 Screen(Camera camera, Vector3 world)
    {
        var point = camera.WorldToScreenPoint(world);
        return new Vector2(point.x, point.y);
    }

    private static void NearPixel(Vector2 expected, Vector2 actual, string what)
    {
        Expect.That(Vector2.Distance(expected, actual) <= 0.5f, $"{what}: expected {expected}, got {actual}");
    }

    private static void ExpectCorners(Camera camera, RectTransform rect, Vector2[] pixels, string what)
    {
        var corners = new Vector3[4];
        rect.GetWorldCorners(corners);
        for (var i = 0; i < 4; i++)
        {
            NearPixel(pixels[i], Screen(camera, corners[i]), $"{what} corner {i} (world {corners[i]})");
            var utility = RectTransformUtility.WorldToScreenPoint(camera, corners[i]);
            NearPixel(pixels[i], utility, $"{what} corner {i} through RectTransformUtility");
        }
    }

    private static void CameraCorners(float factor)
    {
        var (_, root, camera) = CameraCanvas(factor);
        var button = TopLeftButton(root);
        Canvas.ForceUpdateCanvases();
        var pixels = ButtonPixels(factor);
        ExpectCorners(camera, button, pixels, "button");
        NearPixel(pixels[1], Screen(camera, button.position), "button position at its top-left pivot");
        NearPixel(pixels[1], Screen(camera, button.TransformPoint(Vector3.zero)), "TransformPoint of the pivot");
        var unit = 2f * camera.orthographicSize / Height;
        Expect.Near(unit * factor, button.lossyScale.y, "lossyScale is the drawn world size of one canvas unit", 1e-6f);
    }

    private static void LiveCameraZoom()
    {
        var root = RectUnder(null);
        var canvas = root.gameObject.AddComponent<Canvas>();
        var camera = UiCamera();
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        canvas.worldCamera = camera;
        var button = TopLeftButton(root);
        var (unrelatedCanvas, unrelatedRoot, unrelatedCamera) = CameraCanvas(1f);
        var unrelatedButton = TopLeftButton(unrelatedRoot);
        Canvas.ForceUpdateCanvases();
        var pixels = ButtonPixels(1f);
        ExpectCorners(camera, button, pixels, "initial camera-bound button");
        Expect.Near(2f * 3 / Height, button.lossyScale.y, "initial camera-bound scale", 1e-6f);
        ExpectCorners(unrelatedCamera, unrelatedButton, pixels, "unrelated initial button");

        camera.orthographicSize = 6;
        Canvas.ForceUpdateCanvases();
        ExpectCorners(camera, button, pixels, "zoomed camera-bound button");
        Expect.Near(2f * 6 / Height, button.lossyScale.y, "zoomed camera-bound scale", 1e-6f);
        ExpectCorners(unrelatedCamera, unrelatedButton, pixels, "unrelated camera remains unchanged");
        Expect.Near(2f * 3 / Height, unrelatedButton.lossyScale.y, "unrelated camera-bound scale remains unchanged", 1e-6f);

        var replacement = UiCamera();
        replacement.orthographicSize = 4;
        canvas.worldCamera = replacement;
        Canvas.ForceUpdateCanvases();
        ExpectCorners(replacement, button, pixels, "rebound camera button");
        Expect.Near(2f * 4 / Height, button.lossyScale.y, "rebound camera scale", 1e-6f);

        camera.orthographicSize = 9;
        Canvas.ForceUpdateCanvases();
        ExpectCorners(replacement, button, pixels, "old camera no longer affects rebound canvas");
        Expect.Near(2f * 4 / Height, button.lossyScale.y, "old camera leaves rebound scale unchanged", 1e-6f);

        replacement.orthographicSize = 8;
        Canvas.ForceUpdateCanvases();
        ExpectCorners(replacement, button, pixels, "new camera updates rebound canvas");
        Expect.Near(2f * 8 / Height, button.lossyScale.y, "new camera updates rebound scale", 1e-6f);
        Expect.That(ReferenceEquals(unrelatedCanvas.worldCamera, unrelatedCamera), "unrelated canvas keeps its own camera");
    }

    private static void NestedCorners()
    {
        var (_, root, camera) = CameraCanvas(1f);
        var button = TopLeftButton(root);
        var label = RectUnder(button);
        label.anchorMin = Vector2.zero;
        label.anchorMax = Vector2.one;
        label.offsetMin = new Vector2(2, 3);
        label.offsetMax = new Vector2(-4, -5);
        Canvas.ForceUpdateCanvases();
        ExpectCorners(camera, label, [new(10, 696), new(10, 709), new(28, 709), new(28, 696)], "nested label");
    }

    private static void RoundTrip()
    {
        var (_, root, camera) = CameraCanvas(1f);
        var button = TopLeftButton(root);
        Canvas.ForceUpdateCanvases();
        var centrePixel = new Vector2(20, 703.5f);
        Expect.That(RectTransformUtility.ScreenPointToLocalPointInRectangle(button, centrePixel, camera, out var local), "the centre pixel hits the plane");
        NearPixel(button.rect.center, local, "local point at the centre pixel");
        Expect.That(RectTransformUtility.ScreenPointToWorldPointInRectangle(button, centrePixel, camera, out var world), "the centre pixel has a world point");
        var back = button.InverseTransformPoint(world);
        NearPixel(button.rect.center, new Vector2(back.x, back.y), "InverseTransformPoint of the world point at the centre pixel");
        NearPixel(centrePixel, Screen(camera, world), "the world point projects back to its pixel");
    }

    private static void TooltipCentre()
    {
        var (_, root, camera) = CameraCanvas(1f);
        var button = TopLeftButton(root);
        Canvas.ForceUpdateCanvases();
        var corners = new Vector3[4];
        button.GetWorldCorners(corners);
        var centre = 0.5f * (Screen(camera, corners[0]) + Screen(camera, corners[2]));
        Expect.That(centre.x >= 8 && centre.x <= 32 && centre.y >= 693 && centre.y <= 714, $"projected centre {centre} lies inside the drawn button");
    }

    private static void OverlayCorners()
    {
        var root = RectUnder(null);
        var canvas = root.gameObject.AddComponent<Canvas>();
        canvas.renderMode = RenderMode.ScreenSpaceOverlay;
        var button = TopLeftButton(root);
        Canvas.ForceUpdateCanvases();
        var corners = new Vector3[4];
        button.GetWorldCorners(corners);
        var pixels = ButtonPixels(1f);
        for (var i = 0; i < 4; i++) NearPixel(pixels[i], new Vector2(corners[i].x, corners[i].y), $"overlay corner {i}");
    }

    private static void RetiredCameraReplacement()
    {
        var owner = new GameObject("camera pair");
        var retired = owner.AddComponent<Camera>();
        retired.orthographic = true;
        retired.orthographicSize = 3;
        retired.transform.position = new Vector3(17, 23, -10);
        var surviving = owner.AddComponent<Camera>();
        surviving.orthographic = true;
        surviving.orthographicSize = 6;
        surviving.transform.position = retired.transform.position;
        Expect.That(ReferenceEquals(retired.gameObject, surviving.gameObject), "the distinct-size cameras share one GameObject");
        Expect.That(retired.orthographicSize != surviving.orthographicSize, "the replacement camera has a distinct projection size");

        var root = RectUnder(null);
        var canvas = root.gameObject.AddComponent<Canvas>();
        DisunityHost.RenderThroughCamera(canvas, retired, PlaneDistance);
        canvas.planeDistance = PlaneDistance;
        var button = TopLeftButton(root);
        var siblingRoot = RectUnder(null);
        var siblingCanvas = siblingRoot.gameObject.AddComponent<Canvas>();
        DisunityHost.RenderThroughCamera(siblingCanvas, surviving, 61f);
        var siblingButton = TopLeftButton(siblingRoot);
        Canvas.ForceUpdateCanvases();
        var siblingBefore = Corners(siblingButton);

        UnityEngine.Object.Destroy(retired);
        DisunityHost.Step(0);

        Expect.That(!retired && surviving, "retiring one camera preserves its sibling component");
        Expect.That(ReferenceEquals(siblingCanvas.worldCamera, surviving), "the sibling canvas retains its camera identity");
        Expect.Equal(RenderMode.ScreenSpaceCamera, canvas.renderMode, "retirement preserves the requested canvas mode");
        Expect.Near(PlaneDistance, canvas.planeDistance, "retirement preserves the canvas plane distance");
        Expect.That(canvas.worldCamera == null, "a retired binding resolves as unavailable");

        canvas.sortingOrder += 7;
        canvas.planeDistance = 45f;
        canvas.scaleFactor = 0.5f;
        Expect.Equal(7, canvas.sortingOrder, "ordinary sorting writes survive an unavailable camera binding");
        Expect.Near(45f, canvas.planeDistance, "ordinary plane-distance writes survive retirement");
        Expect.Near(0.5f, canvas.scaleFactor, "scale writes use the same canvas after retirement");
        Expect.Equal(RenderMode.ScreenSpaceCamera, canvas.renderMode, "ordinary writes keep camera mode hidden");
        Expect.That(canvas.worldCamera == null, "ordinary writes do not expose a replacement camera");
        Expect.Throws<NotSupportedException>(() => canvas.worldCamera = null,
            "a missing explicit binding remains rejected while the retired canvas is hidden");
        Expect.That(ReferenceEquals(siblingCanvas.worldCamera, surviving), "ordinary writes keep the live sibling binding");

        canvas.worldCamera = surviving;
        Canvas.ForceUpdateCanvases();

        Expect.That(ReferenceEquals(canvas.worldCamera, surviving), "the surviving same-object camera is explicitly rebound");
        Expect.Equal(RenderMode.ScreenSpaceCamera, canvas.renderMode, "replacement preserves camera mode");
        Expect.Near(45f, canvas.planeDistance, "replacement preserves the edited canvas plane distance");
        Expect.Equal(7, canvas.sortingOrder, "replacement preserves the edited sorting order");
        Expect.Near(0.5f, canvas.scaleFactor, "replacement preserves the edited scale factor");
        ExpectCorners(surviving, button, ButtonPixels(0.5f), "button after camera replacement");
        ExpectCorners(surviving, siblingButton, ButtonPixels(1f), "sibling button after camera replacement");
        Expect.That(Corners(siblingButton).SequenceEqual(siblingBefore), "replacement leaves sibling canvas geometry unchanged");

        Expect.Throws<NotSupportedException>(() => siblingCanvas.worldCamera = null,
            "an explicit null camera assignment is rejected on the live sibling camera canvas");
    }

    private static Vector3[] Corners(RectTransform rect)
    {
        var result = new Vector3[4];
        rect.GetWorldCorners(result);
        return result;
    }
}
