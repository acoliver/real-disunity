using Disunity.Hosting;
using UnityEngine;

/// <summary>A canvas switched to ScreenSpaceCamera before it has a camera draws as an overlay until it gets one.</summary>
internal static class CanvasCameraModeTests
{
    [ManagedTest("CanvasCameraModeTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 30)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            ModeBeforeCamera();
            CameraBeforeMode();
            LeavingTheMode();
            AlreadyInCameraMode();
            CameraOwnerActivation();
            RetiredCameraPose();
        }
        finally { DisunityHost.UnloadWorld(); }
        Console.WriteLine("PASS: a ScreenSpaceCamera canvas without a camera draws as an overlay until worldCamera is set, and retirement preserves its last camera-driven root pose");
    }

    private static Canvas NewCanvas()
    {
        var owner = DisunityHost.CreateGameObject();
        owner.AddComponent<RectTransform>();
        var canvas = owner.AddComponent<Canvas>();
        canvas.renderMode = RenderMode.ScreenSpaceOverlay;
        return canvas;
    }

    private static Camera NewCamera() => DisunityHost.CreateGameObject().AddComponent<Camera>();

    private static void ModeBeforeCamera()
    {
        var canvas = NewCanvas();
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        Expect.Equal(RenderMode.ScreenSpaceCamera, canvas.renderMode, "the requested mode is reported");
        Expect.That(canvas.worldCamera == null, "no camera yet");
        var camera = NewCamera();
        canvas.worldCamera = camera;
        Expect.Equal(RenderMode.ScreenSpaceCamera, canvas.renderMode, "still camera mode");
        Expect.That(ReferenceEquals(canvas.worldCamera, camera), "the camera renders the canvas");
        Expect.Near(100f, canvas.planeDistance, "the default plane distance");
    }

    private static void CameraBeforeMode()
    {
        var canvas = NewCanvas();
        var camera = NewCamera();
        canvas.worldCamera = camera;
        Expect.Equal(RenderMode.ScreenSpaceOverlay, canvas.renderMode, "a stored camera does not change the mode");
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        Expect.That(ReferenceEquals(canvas.worldCamera, camera), "the stored camera now renders the canvas");
        Expect.Equal(RenderMode.ScreenSpaceCamera, canvas.renderMode, "camera mode");
        var placed = NewCanvas();
        placed.planeDistance = 40f;
        placed.worldCamera = NewCamera();
        placed.renderMode = RenderMode.ScreenSpaceCamera;
        Expect.Near(40f, placed.planeDistance, "a canvas keeps its own plane distance when it enters camera mode");
    }

    private static void LeavingTheMode()
    {
        var canvas = NewCanvas();
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        canvas.renderMode = RenderMode.WorldSpace;
        Expect.Equal(RenderMode.WorldSpace, canvas.renderMode, "the later mode wins");
        var camera = NewCamera();
        canvas.worldCamera = camera;
        Expect.Equal(RenderMode.WorldSpace, canvas.renderMode, "a camera set afterwards is only an event camera");
        canvas.renderMode = RenderMode.ScreenSpaceOverlay;
        Expect.Equal(RenderMode.ScreenSpaceOverlay, canvas.renderMode, "overlay");
    }

    private static void AlreadyInCameraMode()
    {
        var canvas = NewCanvas();
        var camera = NewCamera();
        DisunityHost.RenderThroughCamera(canvas, camera, 25f);
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        Expect.That(ReferenceEquals(canvas.worldCamera, camera), "setting the same mode keeps the camera");
        Expect.Near(25f, canvas.planeDistance, "and its plane distance");
        canvas.renderMode = RenderMode.ScreenSpaceOverlay;
        Expect.Near(25f, canvas.planeDistance, "leaving camera mode keeps the plane distance");
        canvas.planeDistance = 60f;
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        Expect.Near(60f, canvas.planeDistance, "a distance set outside camera mode is used when it returns");
    }

    private static void CameraOwnerActivation()
    {
        var canvas = NewCanvas();
        var cameraOwner = DisunityHost.CreateGameObject();
        var camera = cameraOwner.AddComponent<Camera>();
        camera.orthographic = true;
        camera.orthographicSize = 3f;
        canvas.worldCamera = camera;
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        var rendererObject = DisunityHost.CreateGameObject();
        rendererObject.AddComponent<RectTransform>();
        rendererObject.transform.SetParent(canvas.transform, false);
        var renderer = rendererObject.AddComponent<CanvasRenderer>();

        Expect.That(renderer.absoluteDepth >= 0, "an active camera owner makes the root visible");
        cameraOwner.SetActive(false);
        Expect.Equal(-1, renderer.absoluteDepth, "deactivating the camera owner hides the root");
        cameraOwner.SetActive(true);
        Expect.That(renderer.absoluteDepth >= 0, "reactivating the camera owner restores depth without changing the canvas hierarchy");

        var replacementOwner = DisunityHost.CreateGameObject();
        var replacement = replacementOwner.AddComponent<Camera>();
        replacement.orthographic = true;
        replacement.orthographicSize = 6f;
        replacementOwner.SetActive(false);
        canvas.worldCamera = replacement;
        Expect.Equal(-1, renderer.absoluteDepth, "rebinding to an inactive camera owner hides the root");
        replacementOwner.SetActive(true);
        Expect.That(renderer.absoluteDepth >= 0, "activating the rebound camera owner restores depth without a canvas hierarchy change");
    }

    private static void RetiredCameraPose()
    {
        DisunityHost.SetViewport(1280, 720);
        var pending = NewCanvas();
        pending.renderMode = RenderMode.ScreenSpaceCamera;
        Canvas.ForceUpdateCanvases();
        Expect.That(pending.transform.localPosition == new Vector3(640f, 360f, 0f), "a pending camera canvas still drives as a native overlay");

        var canvas = NewCanvas();
        var retired = NewCamera();
        retired.orthographic = true;
        retired.orthographicSize = 3f;
        retired.transform.position = new Vector3(17f, 23f, -10f);
        canvas.worldCamera = retired;
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        Canvas.ForceUpdateCanvases();
        var lastPosition = canvas.transform.localPosition;
        var lastRotation = canvas.transform.localRotation;
        var lastScale = canvas.transform.localScale;

        UnityEngine.Object.Destroy(retired);
        DisunityHost.Step(0f);
        Canvas.ForceUpdateCanvases();
        Expect.That(canvas.transform.localPosition == lastPosition, "retirement leaves the camera-driven local position unchanged");
        Expect.That(canvas.transform.localRotation == lastRotation, "retirement leaves the camera-driven local rotation unchanged");
        Expect.That(canvas.transform.localScale == lastScale, "retirement leaves the camera-driven local scale unchanged");

        var replacement = NewCamera();
        replacement.orthographic = true;
        replacement.orthographicSize = 6f;
        replacement.transform.position = new Vector3(-31f, 11f, -20f);
        canvas.worldCamera = replacement;
        Canvas.ForceUpdateCanvases();
        Expect.That(canvas.transform.localPosition != lastPosition || canvas.transform.localRotation != lastRotation || canvas.transform.localScale != lastScale,
            "explicit replacement resumes camera-driven root pose updates");
    }
}
