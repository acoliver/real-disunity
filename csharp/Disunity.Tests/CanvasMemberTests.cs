using Disunity.Hosting;
using UnityEngine;

/// <summary>Canvas sorting, display and shader settings, root canvases, pixelRect, worldCamera and the
/// events raised before a frame is drawn.</summary>
internal static class CanvasMemberTests
{
    [ManagedTest("CanvasMemberTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 28)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            Settings();
            Console.WriteLine("PASS: Canvas stores overrideSorting, sortingLayerID, targetDisplay, additionalShaderChannels and referencePixelsPerUnit");
            SortingLayerName();
            Console.WriteLine("PASS: Canvas.sortingLayerName maps the Default layer and keeps the layer for an unregistered name");
            RootCanvas();
            Console.WriteLine("PASS: isRootCanvas and rootCanvas follow the enabled canvases above");
            NestedReferencePixels();
            Console.WriteLine("PASS: a nested canvas reads referencePixelsPerUnit from its root and keeps its own value for when it is a root");
            PixelRect();
            Console.WriteLine("PASS: Canvas.pixelRect is the screen, or the world camera's pixels in world space");
            RenderingDisplaySize();
            Console.WriteLine("PASS: Canvas.renderingDisplaySize is the screen in every render mode and follows a resize");
            WorldCamera();
            WorldCameraOnSharedObject();
            Console.WriteLine("PASS: Canvas.worldCamera can be set for camera and world space canvases");
            DefaultMode();
            Console.WriteLine("PASS: a canvas added at run time starts in world space and a canvas loaded from a scene keeps its serialized mode");
            DrivenOverlayRoot();
            Console.WriteLine("PASS: the canvas update drives a root overlay canvas's transform to its pivot on the screen and its scale factor");
        }
        finally { DisunityHost.UnloadWorld(); }
        FrameEvents();
        Console.WriteLine("PASS: willRenderCanvases follow preWillRenderCanvases once per frame, after LateUpdate");
        ForcedUpdate();
        Console.WriteLine("PASS: ForceUpdateCanvases raises both events and a throwing handler does not stop the next");
    }

    private static void DrivenOverlayRoot()
    {
        var restore = (Screen.width, Screen.height);
        try
        {
            DisunityHost.SetScreen(1280, 720, 96f, 60f);
            var root = NewCanvas(null, RenderMode.ScreenSpaceOverlay);
            root.scaleFactor = 0.5f;
            var rect = (RectTransform)root.transform;
            rect.pivot = new Vector2(0.25f, 0.5f);
            rect.localScale = Vector3.zero;
            var label = DisunityHost.CreateGameObject();
            label.AddComponent<RectTransform>().SetParent(root.transform, false);
            var nested = NewCanvas(root.gameObject, RenderMode.ScreenSpaceOverlay);
            nested.transform.localScale = new Vector3(2f, 2f, 2f);
            var world = NewCanvas(null, RenderMode.WorldSpace);
            world.transform.localScale = Vector3.zero;
            Expect.That(label.transform.lossyScale == Vector3.zero, "a zero root scales its descendants to nothing until the canvas update");

            Canvas.ForceUpdateCanvases();
            Expect.That(rect.localScale == new Vector3(0.5f, 0.5f, 0.5f), "the root takes the scale factor");
            Expect.That(rect.localPosition == new Vector3(320f, 360f, 0f), "the root's pivot sits at pivot * screen");
            Expect.That(rect.localRotation == Quaternion.identity, "the root is not rotated");
            Expect.That(label.transform.lossyScale == new Vector3(0.5f, 0.5f, 0.5f), "a descendant's lossy scale is the scale factor");
            Expect.That(nested.transform.localScale == new Vector3(2f, 2f, 2f), "a nested canvas keeps its own transform");
            Expect.That(world.transform.localScale == Vector3.zero, "a world-space canvas keeps its own transform");

            DisunityHost.SetScreen(640, 480, 96f, 60f);
            Canvas.ForceUpdateCanvases();
            Expect.That(rect.localPosition == new Vector3(160f, 240f, 0f), "a resize moves the root with the screen");
        }
        finally { DisunityHost.SetScreen(restore.width, restore.height, 96f, 60f); }
    }

    private static Canvas NewCanvas(GameObject? parent = null, RenderMode mode = RenderMode.WorldSpace)
    {
        var owner = DisunityHost.CreateGameObject();
        owner.AddComponent<RectTransform>();
        var canvas = owner.AddComponent<Canvas>();
        canvas.renderMode = mode;
        if (parent != null) owner.transform.SetParent(parent.transform, false);
        return canvas;
    }

    private static void DefaultMode()
    {
        var added = new GameObject("added").AddComponent<Canvas>();
        Expect.Equal(RenderMode.WorldSpace, added.renderMode, "AddComponent<Canvas> without a mode");
        var plan = """
            {"scene":"level0","assets":[],"sprites":[],"textures":[],"fonts":[],"axes":[],"differences":[],"sorting_layers":[{"name":"Default","id":0}],"objects":[
            {"name":"Overlay","tag":"Untagged","layer":5,"active":true,"parent":null,"template":false,"position":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1],
             "rect":{"anchor_min":[0,0],"anchor_max":[1,1],"pivot":[0.5,0.5],"size_delta":[0,0],"anchored_position":[0,0]},"components":[
            {"type":"Canvas","render_mode":"ScreenSpaceOverlay","camera":null,"plane_distance":100,"pixel_perfect":false,"sorting_layer_id":0,"sorting_order":0,"override_sorting":false,"target_display":0}]},
            {"name":"World","tag":"Untagged","layer":5,"active":true,"parent":null,"template":false,"position":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1],
             "rect":{"anchor_min":[0,0],"anchor_max":[1,1],"pivot":[0.5,0.5],"size_delta":[0,0],"anchored_position":[0,0]},"components":[
            {"type":"Canvas","render_mode":"WorldSpace","camera":null,"plane_distance":100,"pixel_perfect":false,"sorting_layer_id":0,"sorting_order":0,"override_sorting":false,"target_display":0}]}]}
            """;
        using var loaded = DisunityHost.LoadScene(plan, new SceneLoadOptions(typeof(CanvasMemberTests).Assembly, _ => []));
        Expect.Equal(RenderMode.ScreenSpaceOverlay, loaded.Objects[0].GetComponent<Canvas>()!.renderMode, "a serialized overlay canvas stays an overlay");
        Expect.Equal(RenderMode.WorldSpace, loaded.Objects[1].GetComponent<Canvas>()!.renderMode, "a serialized world canvas stays in the world");
    }

    private static Camera NewCamera() => DisunityHost.CreateGameObject().AddComponent<Camera>();

    private static void Settings()
    {
        var canvas = NewCanvas();
        Expect.That(!canvas.overrideSorting && canvas.sortingLayerID == 0 && canvas.targetDisplay == 0, "defaults");
        Expect.That(canvas.additionalShaderChannels == AdditionalCanvasShaderChannels.None && canvas.referencePixelsPerUnit == 100f, "channel and pixel defaults");
        canvas.overrideSorting = true;
        canvas.sortingLayerID = 9;
        canvas.targetDisplay = 2;
        canvas.additionalShaderChannels = AdditionalCanvasShaderChannels.TexCoord1 | AdditionalCanvasShaderChannels.Tangent;
        canvas.referencePixelsPerUnit = 32f;
        Expect.That(canvas.overrideSorting && canvas.sortingLayerID == 9 && canvas.targetDisplay == 2, "stored settings");
        Expect.Equal(17, (int)canvas.additionalShaderChannels, "channel flags");
        Expect.Near(32f, canvas.referencePixelsPerUnit, "reference pixels");
        canvas.sortingOrder = 4;
        Expect.That(canvas.overrideSorting && canvas.sortingLayerID == 9, "an unrelated write keeps the settings");
        Expect.Throws<DisunityException>(() => canvas.referencePixelsPerUnit = 0f, "zero reference pixels");
        Expect.Throws<DisunityException>(() => canvas.additionalShaderChannels = (AdditionalCanvasShaderChannels)64, "unknown channel");
        Expect.Near(32f, canvas.referencePixelsPerUnit, "rejected write leaves the value");
    }

    // Old World's toolbar and END YEAR button sit on nested canvases; their sliced borders are sized from this value.
    private static void NestedReferencePixels()
    {
        var root = NewCanvas();
        root.referencePixelsPerUnit = 187.5f;
        var middle = NewCanvas(root.gameObject);
        var leaf = NewCanvas(middle.gameObject);
        leaf.overrideSorting = true;
        Expect.Near(187.5f, middle.referencePixelsPerUnit, "a nested canvas reads the root's value");
        Expect.Near(187.5f, leaf.referencePixelsPerUnit, "a deeper canvas that overrides sorting reads the root's value");
        root.referencePixelsPerUnit = 50f;
        Expect.Near(50f, leaf.referencePixelsPerUnit, "a change on the root reaches nested canvases");
        middle.referencePixelsPerUnit = 32f;
        Expect.Near(50f, middle.referencePixelsPerUnit, "a value set on a nested canvas does not replace the root's");
        Expect.Near(50f, root.referencePixelsPerUnit, "a value set on a nested canvas leaves the root alone");
        root.enabled = false;
        Expect.Near(32f, leaf.referencePixelsPerUnit, "a disabled root is skipped");
        root.enabled = true;
        middle.transform.SetParent(null, false);
        Expect.Near(32f, middle.referencePixelsPerUnit, "a detached canvas uses its own value");
    }

    private static void SortingLayerName()
    {
        var canvas = NewCanvas();
        Expect.Equal("Default", canvas.sortingLayerName, "default layer name");
        canvas.sortingLayerID = 3;
        Expect.Equal("", canvas.sortingLayerName, "unregistered id has no name");
        canvas.sortingLayerName = "Default";
        Expect.Equal(0, canvas.sortingLayerID, "named Default");
        canvas.sortingLayerID = 3;
        canvas.sortingLayerName = "UI";
        Expect.Equal(3, canvas.sortingLayerID, "an unregistered name keeps the layer");
    }

    private static void RootCanvas()
    {
        var a = NewCanvas();
        var b = NewCanvas(a.gameObject);
        var plain = DisunityHost.CreateGameObject();
        plain.transform.SetParent(b.transform, false);
        var c = NewCanvas(plain);
        Expect.That(a.isRootCanvas && !b.isRootCanvas && !c.isRootCanvas, "root flags");
        Expect.That(ReferenceEquals(a.rootCanvas, a) && ReferenceEquals(b.rootCanvas, a) && ReferenceEquals(c.rootCanvas, a), "topmost canvas");
        b.enabled = false;
        Expect.That(ReferenceEquals(c.rootCanvas, a) && !c.isRootCanvas, "a disabled middle canvas is skipped");
        b.enabled = true;
        a.enabled = false;
        Expect.That(b.isRootCanvas && ReferenceEquals(c.rootCanvas, b), "a disabled top canvas is skipped");
        a.enabled = true;
        RepeatedRootReads(a, c);
        RootAfterHierarchyEdits(a, b, plain, c);
        RootAfterCanvasEdits(a, b, plain, c);
    }

    // Old World reads rootCanvas for every graphic it clips or hit-tests each frame; an unchanged hierarchy must
    // not look up the Canvas component of each ancestor again.
    private static void RepeatedRootReads(Canvas top, Canvas leaf)
    {
        Expect.That(ReferenceEquals(leaf.rootCanvas, top) && top.isRootCanvas, "roots before the repeated reads");
        var before = Canvas.CanvasLookups;
        var searches = Canvas.RootSearches;
        for (var i = 0; i < 1000; i++)
            Expect.That(ReferenceEquals(leaf.rootCanvas, top) && !leaf.isRootCanvas && top.isRootCanvas, "repeated root reads");
        Expect.That(Canvas.CanvasLookups == before, $"1000 unchanged root reads looked up {Canvas.CanvasLookups - before} canvases");
        Expect.That(Canvas.RootSearches == searches, $"1000 unchanged root reads walked the parents {Canvas.RootSearches - searches} times");
    }

    private static void RootAfterHierarchyEdits(Canvas a, Canvas b, GameObject plain, Canvas c)
    {
        var other = NewCanvas();
        b.transform.SetParent(other.transform, false);
        Expect.That(ReferenceEquals(c.rootCanvas, other) && ReferenceEquals(b.rootCanvas, other), "moving an ancestor under another canvas");
        b.transform.SetParent(null, false);
        Expect.That(ReferenceEquals(c.rootCanvas, b) && b.isRootCanvas, "moving an ancestor out of every canvas");
        b.transform.SetParent(a.transform, false);
        Expect.That(ReferenceEquals(c.rootCanvas, a), "moving the ancestor back");
        plain.transform.DetachChildren();
        Expect.That(c.isRootCanvas && ReferenceEquals(c.rootCanvas, c), "DetachChildren leaves the canvas its own root");
        c.transform.SetParent(plain.transform, false);
        var copy = UnityEngine.Object.Instantiate(b.gameObject, other.transform, false);
        var copiedLeaf = copy.GetComponentsInChildren<Canvas>(true).Single(value => !ReferenceEquals(value.gameObject, copy));
        Expect.That(ReferenceEquals(copiedLeaf.rootCanvas, other), "an instantiated nested canvas finds the canvas it was placed under");
        UnityEngine.Object.DestroyImmediate(other.gameObject);
        Expect.That(ReferenceEquals(c.rootCanvas, a), "destroying an unrelated root keeps the original root");
    }

    private static void RootAfterCanvasEdits(Canvas a, Canvas b, GameObject plain, Canvas c)
    {
        var added = plain.AddComponent<Canvas>();
        a.enabled = false;
        b.enabled = false;
        Expect.That(ReferenceEquals(c.rootCanvas, added), "a canvas added on an ancestor becomes the root above disabled ones");
        UnityEngine.Object.DestroyImmediate(added);
        Expect.That(c.isRootCanvas, "destroying that canvas component removes it from the chain");
        b.enabled = true;
        Expect.That(ReferenceEquals(c.rootCanvas, b), "re-enabling a canvas puts it back");
        a.enabled = true;
        Expect.That(ReferenceEquals(c.rootCanvas, a), "re-enabling the top canvas restores it as the root");
    }

    private static void PixelRect()
    {
        var overlay = NewCanvas(null, RenderMode.ScreenSpaceOverlay);
        Expect.That(overlay.pixelRect == new Rect(0, 0, Screen.width, Screen.height), "overlay is the screen");
        var world = NewCanvas();
        Expect.That(world.pixelRect == new Rect(0, 0, Screen.width, Screen.height), "world space without a camera is the screen");
        var camera = NewCamera();
        camera.rect = new Rect(0, 0, 0.5f, 1f);
        world.worldCamera = camera;
        Expect.That(world.pixelRect == camera.pixelRect && camera.pixelRect.width == Screen.width / 2f, "world space uses the camera's pixels");
    }

    private static void RenderingDisplaySize()
    {
        var restore = (Screen.width, Screen.height);
        try
        {
            DisunityHost.SetScreen(1280, 720, 96f, 60f);
            var expected = new Vector2(1280, 720);
            foreach (var mode in new[] { RenderMode.ScreenSpaceOverlay, RenderMode.WorldSpace })
                Expect.That(NewCanvas(null, mode).renderingDisplaySize == expected, $"{mode} is the screen");
            var camera = NewCamera();
            camera.rect = new Rect(0, 0, 0.5f, 1f);
            var through = NewCanvas(null, RenderMode.ScreenSpaceOverlay);
            DisunityHost.RenderThroughCamera(through, camera, 50f);
            Expect.That(through.renderingDisplaySize == expected, "a camera canvas reports the display, not the camera's rect");
            DisunityHost.SetScreen(640, 480, 96f, 60f);
            Expect.That(through.renderingDisplaySize == new Vector2(640, 480), "a resize shows at once");
        }
        finally { DisunityHost.SetScreen(restore.Item1, restore.Item2, 96f, 60f); }
    }

    private static void WorldCamera()
    {
        var first = NewCamera();
        var second = NewCamera();
        var canvas = NewCanvas(null, RenderMode.ScreenSpaceOverlay);
        DisunityHost.RenderThroughCamera(canvas, first, 50f);
        canvas.worldCamera = second;
        Expect.That(ReferenceEquals(canvas.worldCamera, second) && canvas.renderMode == RenderMode.ScreenSpaceCamera, "rebound camera");
        Expect.Near(50f, canvas.planeDistance, "plane distance kept");
        Expect.Throws<NotSupportedException>(() => canvas.worldCamera = null, "no camera for a camera canvas");
        var world = NewCanvas();
        world.worldCamera = first;
        Expect.That(ReferenceEquals(world.worldCamera, first), "event camera of a world space canvas");
        world.worldCamera = null;
        Expect.That(world.worldCamera is null, "cleared event camera");
    }

    private static void WorldCameraOnSharedObject()
    {
        var first = NewCamera();
        var second = first.gameObject.AddComponent<Camera>();
        var canvas = NewCanvas();
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        canvas.worldCamera = second;
        Expect.That(ReferenceEquals(canvas.worldCamera, second), "worldCamera returns the assigned second Camera on the same GameObject");
    }

    private sealed class Probe : MonoBehaviour
    {
        public readonly List<string> Log = new();
        private void LateUpdate() => Log.Add("late");
        private System.Collections.IEnumerator End() { yield return new WaitForEndOfFrame(); Log.Add("end"); }
        private void Start() => StartCoroutine(End());
    }

    private static void FrameEvents()
    {
        DisunityHost.LoadWorld();
        var probe = DisunityHost.AddComponent(new Probe());
        Canvas.WillRenderCanvases will = () => probe.Log.Add("will");
        Canvas.WillRenderCanvases pre = () => probe.Log.Add("pre");
        try
        {
            Canvas.willRenderCanvases += will;
            Canvas.preWillRenderCanvases += pre;
            DisunityHost.Step(0.01f);
            Expect.Sequence(new[] { "late", "pre", "will", "end" }, probe.Log, "first frame");
            DisunityHost.Step(0.01f);
            Expect.Sequence(new[] { "late", "pre", "will", "end", "late", "pre", "will" }, probe.Log, "once per frame");
            Canvas.willRenderCanvases -= will;
            Canvas.preWillRenderCanvases -= pre;
            DisunityHost.Step(0.01f);
            Expect.Sequence(new[] { "late", "pre", "will", "end", "late", "pre", "will", "late" }, probe.Log, "removed handlers stop");
        }
        finally
        {
            Canvas.willRenderCanvases -= will;
            Canvas.preWillRenderCanvases -= pre;
            DisunityHost.UnloadWorld();
        }
    }

    private static void ForcedUpdate()
    {
        DisunityHost.LoadWorld();
        var log = new List<string>();
        Canvas.WillRenderCanvases pre = () => log.Add("pre");
        Canvas.WillRenderCanvases bad = () => throw new InvalidOperationException("handler failed");
        Canvas.WillRenderCanvases will = () => log.Add("will");
        try
        {
            Canvas.preWillRenderCanvases += pre;
            Canvas.willRenderCanvases += bad;
            Canvas.willRenderCanvases += will;
            var before = DisunityHost.ScriptExceptionCount;
            Canvas.ForceUpdateCanvases();
            Expect.Sequence(new[] { "pre", "will" }, log, "forced update");
            Expect.Equal(before + 1, DisunityHost.ScriptExceptionCount, "the handler failure is reported once");
        }
        finally
        {
            Canvas.preWillRenderCanvases -= pre;
            Canvas.willRenderCanvases -= bad;
            Canvas.willRenderCanvases -= will;
            DisunityHost.UnloadWorld();
        }
    }
}
