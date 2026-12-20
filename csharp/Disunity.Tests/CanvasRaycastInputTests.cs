using System.Reflection;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

internal static class CanvasRaycastInputTests
{
    [ManagedTest("canvas-raycast-inputs", Library = LibraryUse.Before, InFullRun = true, Members = new string[] {"CanvasRaycastInputTests.Run"}, Order = 182)]
    public static void Run(string library)
    {
        var failures = new List<Exception>();
        foreach (var test in new Action[]
        {
            OrderedDepth, ManagedSiblingOrderKeepsNativeDepth, NestedEventCamera, CameraCanvasGraphicScale,
            CameraCanvasPlane, CameraCanvasSingularPlane, CanvasRenderOrder, RootCameraDepthLifecycle, UngroupedHitSorting
        })
        {
            DisunityHost.LoadWorld();
            try { test(); Console.WriteLine($"PASS: canvas raycast input {test.Method.Name}"); }
            catch (Exception error) { failures.Add(error); Console.Error.WriteLine($"FAIL: {test.Method.Name}: {error.Message}"); }
            finally { DisunityHost.UnloadWorld(); }
        }
        if (failures.Count > 0) throw new AggregateException(failures);
    }

    private static RectTransform RectUnder(Transform? parent = null)
    {
        var rect = new GameObject().AddComponent<RectTransform>();
        rect.SetParent(parent, false);
        return rect;
    }

    private static void OrderedDepth()
    {
        var root = RectUnder();
        var canvas = root.gameObject.AddComponent<Canvas>();
        var first = RectUnder(root).gameObject.AddComponent<CanvasRenderer>();
        var nested = RectUnder(root);
        nested.gameObject.AddComponent<Canvas>();
        var next = RectUnder(nested).gameObject.AddComponent<CanvasRenderer>();
        var last = RectUnder(root).gameObject.AddComponent<CanvasRenderer>();
        var orphan = RectUnder().gameObject.AddComponent<CanvasRenderer>();
        Expect.That(first.absoluteDepth >= 0 && first.absoluteDepth < next.absoluteDepth && next.absoluteDepth < last.absoluteDepth,
            $"active renderers have increasing painter depths across nested canvases: {first.absoluteDepth}, {next.absoluteDepth}, {last.absoluteDepth}");
        Expect.That(next.relativeDepth >= 0 && next.relativeDepth < next.absoluteDepth, "nested depth is relative to its own canvas");
        Expect.Equal(-1, orphan.absoluteDepth, "canvasless renderer has no depth");
        canvas.enabled = false;
        Expect.Equal(-1, next.absoluteDepth, "disabled root removes nested renderers from the order");
        canvas.enabled = true;
        last.transform.SetParent(first.transform, false);
        Expect.That(first.absoluteDepth < last.absoluteDepth && last.absoluteDepth < next.absoluteDepth, "reparenting updates painter depth immediately");
    }
    private static void ManagedSiblingOrderKeepsNativeDepth()
    {
        var root = RectUnder();
        root.gameObject.AddComponent<Canvas>();
        var first = RectUnder(root).gameObject.AddComponent<CanvasRenderer>();
        var second = RectUnder(root).gameObject.AddComponent<CanvasRenderer>();
        var firstDepth = first.absoluteDepth;
        var secondDepth = second.absoluteDepth;

        second.transform.SetSiblingIndex(0);

        Expect.Equal(firstDepth, first.absoluteDepth, "managed sibling order does not rewrite native painter depth");
        Expect.Equal(secondDepth, second.absoluteDepth, "managed sibling order preserves native painter depth");
    }


    private static Camera UiCamera()
    {
        var camera = new GameObject().AddComponent<Camera>();
        camera.orthographic = true;
        camera.orthographicSize = 3;
        camera.transform.position = new Vector3(17, 23, -10);
        return camera;
    }

    private static void NestedEventCamera()
    {
        var root = RectUnder();
        var canvas = root.gameObject.AddComponent<Canvas>();
        var camera = UiCamera();
        DisunityHost.RenderThroughCamera(canvas, camera, 30);
        var nested = RectUnder(root).gameObject.AddComponent<Canvas>();
        Expect.That(nested.renderMode == RenderMode.ScreenSpaceCamera && nested.worldCamera == camera,
            $"nested canvas reports the render mode and camera used by layout: {nested.renderMode}, {nested.worldCamera}");
        var replacement = UiCamera();
        canvas.worldCamera = replacement;
        Expect.That(nested.worldCamera == replacement, "nested canvas follows camera reassignment");
        nested.transform.SetParent(null, false);
        Expect.That(nested.renderMode == RenderMode.WorldSpace && nested.worldCamera == null, "detaching exposes the child's own settings");
    }

    private static void CameraCanvasGraphicScale()
    {
        DisunityHost.SetViewport(800, 600);
        var root = RectUnder();
        var canvas = root.gameObject.AddComponent<Canvas>();
        DisunityHost.RenderThroughCamera(canvas, UiCamera(), 30);
        var nested = RectUnder(root);
        nested.gameObject.AddComponent<Canvas>();
        var graphic = RectUnder(nested);
        graphic.localScale = new Vector3(2, 3, 1);
        graphic.sizeDelta = new Vector2(80, 40);
        graphic.gameObject.AddComponent<CanvasRenderer>();
        var size = graphic.rect.size;
        Canvas.ForceUpdateCanvases();
        Expect.Equal(size, graphic.rect.size, "projecting the camera canvas preserves the graphic's local rectangle");
        Expect.Equal(new Vector3(2, 3, 1), graphic.localScale, "canvas rendering does not rewrite the graphic's own scale");
        Expect.Near(3 * root.lossyScale.y, graphic.lossyScale.y, "the graphic's world scale is its own scale on the drawn canvas plane");
    }

    private static void CameraCanvasSingularPlane()
    {
        DisunityHost.SetViewport(800, 600);
        var root = RectUnder();
        var canvas = root.gameObject.AddComponent<Canvas>();
        var camera = UiCamera();
        DisunityHost.RenderThroughCamera(canvas, camera, 30);
        var button = RectUnder(root);
        button.sizeDelta = new Vector2(80, 40);
        button.localScale = new Vector3(2, 3, 0);
        Canvas.ForceUpdateCanvases();
        var screen = new Vector2(420, 315);
        Expect.That(RectTransformUtility.ScreenPointToLocalPointInRectangle(button, screen, camera, out var local),
            "camera canvas rectangle with flat Z scale converts a point on its transformed plane");
        Expect.That((local - new Vector2(10, 5)).magnitude < 1e-3f,
            $"camera canvas local point: expected (10, 5), got {local}");
        Expect.That(RectTransformUtility.RectangleContainsScreenPoint(button, screen, camera),
            "camera canvas rectangle contains an interior point with flat Z scale");
        Expect.That(!RectTransformUtility.RectangleContainsScreenPoint(button, new Vector2(520, 315), camera),
            "camera canvas rectangle rejects an outside point with flat Z scale");
        button.localScale = new Vector3(0, 3, 1);
        Expect.That(!RectTransformUtility.RectangleContainsScreenPoint(button, new Vector2(400, 300), camera),
            "a collapsed camera canvas button misses even at its center");
        button.localScale = new Vector3(-2, 3, 1);
        Expect.That(RectTransformUtility.RectangleContainsScreenPoint(button, screen, camera), "restored camera button is hittable");
    }

    private static void CameraCanvasPlane()
    {
        DisunityHost.SetViewport(800, 600);
        var parent = new GameObject().transform;
        parent.position = new Vector3(5, 2, 1);
        var root = RectUnder(parent);
        var canvas = root.gameObject.AddComponent<Canvas>();
        var camera = UiCamera();
        DisunityHost.RenderThroughCamera(canvas, camera, 30);
        var button = RectUnder(root);
        button.anchoredPosition = new Vector2(-300, -250);
        button.sizeDelta = new Vector2(80, 40);
        Canvas.ForceUpdateCanvases();
        Expect.That(RectTransformUtility.RectangleContainsScreenPoint(button, new Vector2(100, 50), camera), "camera ray hits the rectangle where canvas layout draws it");
        Expect.That(!RectTransformUtility.RectangleContainsScreenPoint(button, new Vector2(160, 50), camera), "camera ray outside drawn rectangle misses");
        Expect.Near(20, button.position.z, "the transform places the raycast result on the drawn plane");
    }

    private static void CanvasRenderOrder()
    {
        var member = typeof(Canvas).GetProperty("renderOrder");
        Expect.That(member?.PropertyType == typeof(int) && !member.CanWrite, "Canvas exposes a read-only integer renderOrder");
        int Order(Canvas canvas) => (int)member!.GetValue(canvas)!;

        var back = RectUnder().gameObject.AddComponent<Canvas>();
        var front = RectUnder().gameObject.AddComponent<Canvas>();
        back.renderMode = front.renderMode = RenderMode.ScreenSpaceOverlay;
        back.sortingOrder = -10;
        front.sortingOrder = 20;
        var frontGraphic = RectUnder(front.transform).gameObject.AddComponent<CanvasRenderer>();
        var nested = RectUnder(front.transform).gameObject.AddComponent<Canvas>();
        var nestedGraphic = RectUnder(nested.transform).gameObject.AddComponent<CanvasRenderer>();
        Expect.That(Order(back) >= 0 && Order(back) < Order(front), "overlapping roots follow sortingOrder from back to front");
        Expect.Equal(Order(front), Order(nested), "depth orders graphics within the same root rank");
        Expect.That(frontGraphic.absoluteDepth < nestedGraphic.absoluteDepth, "nested graphic draws after the earlier sibling");
        back.sortingOrder = 21;
        Expect.That(Order(front) < Order(back), "rank follows live changes to sortingOrder");
        back.sortingOrder = front.sortingOrder;
        Expect.That(Order(back) < Order(front), "equal sorting keys follow hierarchy order");
        front.enabled = false;
        Expect.Equal(-1, Order(front), "disabled roots do not have a draw order");
        Expect.Equal(-1, Order(nested), "a disabled root does not draw its nested canvas");
    }

    private static void RootCameraDepthLifecycle()
    {
        var root = RectUnder();
        var canvas = root.gameObject.AddComponent<Canvas>();
        var camera = UiCamera();
        DisunityHost.RenderThroughCamera(canvas, camera, 30);
        var nested = RectUnder(root).gameObject.AddComponent<Canvas>();
        nested.renderMode = RenderMode.ScreenSpaceOverlay;
        nested.worldCamera = UiCamera();
        var nestedRenderer = RectUnder(nested.transform).gameObject.AddComponent<CanvasRenderer>();
        var rootRenderer = RectUnder(root).gameObject.AddComponent<CanvasRenderer>();
        var sibling = RectUnder().gameObject.AddComponent<Canvas>();
        var siblingRenderer = RectUnder(sibling.transform).gameObject.AddComponent<CanvasRenderer>();
        Expect.That(rootRenderer.absoluteDepth >= 0 && nestedRenderer.absoluteDepth >= 0 && siblingRenderer.absoluteDepth >= 0,
            "warm renderer depths for the camera root, nested canvas and live sibling");

        camera.enabled = false;
        Expect.Equal(-1, rootRenderer.absoluteDepth, "disabled root camera removes root renderers from painter depth");
        Expect.Equal(-1, nestedRenderer.absoluteDepth, "nested canvas depth follows root visibility despite its own mode and camera");
        Expect.That(siblingRenderer.absoluteDepth >= 0, "hiding one root preserves a live sibling canvas");
        camera.enabled = true;
        Expect.That(nestedRenderer.absoluteDepth >= 0, "reenabling the bound camera restores nested renderer depth");

        root.gameObject.SetActive(false);
        Expect.Equal(-1, nestedRenderer.relativeDepth, "inactive root owner removes nested renderer depth");
        root.gameObject.SetActive(true);
        Expect.That(nestedRenderer.relativeDepth >= 0, "reactivating the root owner restores nested depth");

        UnityEngine.Object.Destroy(camera);
        DisunityHost.Step(0);
        Expect.Equal(-1, rootRenderer.absoluteDepth, "retiring the bound camera hides root renderer depth");
        Expect.Equal(-1, nestedRenderer.absoluteDepth, "retiring the bound camera hides nested renderer depth");
        var replacement = UiCamera();
        canvas.worldCamera = replacement;
        Expect.That(rootRenderer.absoluteDepth >= 0 && nestedRenderer.absoluteDepth >= 0,
            "explicit camera rebind restores root and nested renderer depth");
    }

    private static void UngroupedHitSorting()
    {
        var member = typeof(SortingGroup).GetProperty("invalidSortingGroupID", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static);
        Expect.That(member?.PropertyType == typeof(int), "raycast callers can resolve the integer invalid sorting-group getter");
        Expect.That((int)member!.GetValue(null)! < 0, "an ungrouped hit uses a negative sentinel distinct from real groups");
    }
}
