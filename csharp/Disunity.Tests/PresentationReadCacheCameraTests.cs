using Disunity.Hosting;
using UnityEngine;

internal static partial class PresentationReadCacheTests
{
    private static void CameraRectMatrixIsRevisionCached(List<string> failures)
    {
        DisunityHost.SetViewport(800, 600);
        var parent = new GameObject().transform;
        parent.position = new Vector3(5, 2, 1);
        var root = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        root.SetParent(parent, false);
        var canvas = root.gameObject.AddComponent<Canvas>();
        var camera = new GameObject().AddComponent<Camera>();
        camera.transform.position = new Vector3(17, 23, -10);
        DisunityHost.RenderThroughCamera(canvas, camera, 30);
        var button = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        button.SetParent(root, false);
        button.sizeDelta = new Vector2(80, 40);
        Canvas.ForceUpdateCanvases();

        var screen = new Vector2(420, 315);
        var start = Get(PresentationReadKind.CameraRectMatrix);
        _ = RectTransformUtility.ScreenPointToLocalPointInRectangle(button, screen, camera, out _);
        Capture(failures, () => Expect.Equal(start + 1, Get(PresentationReadKind.CameraRectMatrix), "the first conversion reads the camera matrix"));
        for (var i = 0; i < 3; i++) _ = RectTransformUtility.ScreenPointToLocalPointInRectangle(button, screen, camera, out _);
        Capture(failures, () => Expect.Equal(start + 1, Get(PresentationReadKind.CameraRectMatrix), "repeated conversions reuse the camera matrix"));

        void Step(string what, Action change, int reads = 1) => CameraMatrixStep(failures, what, change, button, camera, screen, reads);
        Step("a camera move", () => camera.transform.position = new Vector3(18, 22, -11));
        // A camera canvas lays out on the camera's stored plane size; a projection-only setting leaves the layout alone.
        Step("a field of view change", () => camera.fieldOfView = 40, reads: 0);
        Step("an orthographic size change", () => { camera.orthographic = true; camera.orthographicSize = 4; });
        Step("a plane distance change", () => canvas.planeDistance = 25);
        Step("a child move", () => button.anchoredPosition = new Vector2(-30, 12));
        Step("a child resize", () => button.sizeDelta = new Vector2(120, 60));
        Step("a canvas parent move", () => parent.position = new Vector3(6, 3, 2));
        Step("a viewport change", () => DisunityHost.SetViewport(1024, 768));
        Step("disabling the camera", () => camera.enabled = false);
        Step("enabling the camera", () => camera.enabled = true);
    }

    private static void CameraMatrixStep(List<string> failures, string what, Action change, RectTransform rect, Camera camera, Vector2 screen,
        int reads)
    {
        change();
        var before = Get(PresentationReadKind.CameraRectMatrix);
        Vector2 first;
        var hit = RectTransformUtility.ScreenPointToLocalPointInRectangle(rect, screen, camera, out first);
        Capture(failures, () => Expect.Equal(before + reads, Get(PresentationReadKind.CameraRectMatrix), $"{what} reads the camera matrix {reads} time(s)"));
        var cached = rect.CameraLayoutMatrix();
        Capture(failures, () => Expect.Equal(before + reads, Get(PresentationReadKind.CameraRectMatrix), $"{what}: the matrix is cached afterwards"));
        Capture(failures, () => Expect.Equal(RectTransformUtility.CameraLayoutMatrixUncached(rect), cached, $"{what}: the cached matrix equals a fresh native read"));
        var again = RectTransformUtility.ScreenPointToLocalPointInRectangle(rect, screen, camera, out var second);
        Capture(failures, () => Expect.That(hit == again && first == second, $"{what}: the converted point is stable ({first} then {second})"));
    }
}
