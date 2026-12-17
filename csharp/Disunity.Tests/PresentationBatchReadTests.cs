using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;

internal static class PresentationBatchReadTests
{
    [ManagedTest("presentation-batch-reads", Library = LibraryUse.Before, InFullRun = true, Order = 260)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        var failures = new List<string>();
        try
        {
            Check(failures, Positions);
            Check(failures, CanvasReads);
            Check(failures, Depths);
        }
        finally { DisunityHost.UnloadWorld(); }
        if (failures.Count != 0) throw new InvalidOperationException(string.Join(Environment.NewLine, failures));
    }

    private static void Check(List<string> failures, Action test)
    {
        try { test(); }
        catch (Exception error) { failures.Add(error.ToString()); }
    }

    private static void Positions()
    {
        var parent = new GameObject().transform;
        var child = new GameObject().transform;
        child.SetParent(parent, false);
        child.localPosition = new Vector3(2, 3, 4);
        var expected = NativePosition(child);
        var reads = Count(PresentationReadKind.ObjectState, () =>
        {
            for (var i = 0; i < 8; i++) Expect.Equal(expected, child.position, "native world position");
        });
        DisunityHost.ThrowIfError(NativeBindings.disunity_transform_set_position(DisunityHost.WorldHandle,
            parent.gameObject.RawHandle, 5, 6, 7));
        Expect.Equal(NativePosition(child), child.position, "native ancestor move is visible in the same frame");
        child.SetParent(null, false);
        Expect.Equal(NativePosition(child), child.position, "same-frame reparent is visible");
        Expect.Equal(1, reads, "eight unchanged positions make one native object state read");
    }

    private static unsafe Vector3 NativePosition(Transform node)
    {
        DisunityObjectState state;
        DisunityHost.ThrowIfError(NativeBindings.disunity_gameobject_read(DisunityHost.WorldHandle,
            node.gameObject.RawHandle, &state));
        return new Vector3(state.x, state.y, state.z);
    }

    private static unsafe void CanvasReads()
    {
        var canvas = new GameObject().AddComponent<Canvas>();
        var camera = new GameObject().AddComponent<Camera>();
        var value = new DisunityCanvas { enabled = 1, sorting_order = 13, reference_pixels_per_unit = 100 };
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_write(DisunityHost.WorldHandle, canvas.Handle, &value));
        var reads = Count(PresentationReadKind.Canvas, () => ReadCanvasWhileCameraMoves(canvas, camera));
        value.sorting_order = 29;
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_write(DisunityHost.WorldHandle, canvas.Handle, &value));
        Expect.Equal(29, canvas.sortingOrder, "native canvas write is visible in the same frame");
        Expect.Equal(1, reads, "eight overlay canvas reads around unrelated camera motion make one native read");
    }

    private static void ReadCanvasWhileCameraMoves(Canvas canvas, Camera camera)
    {
        for (var i = 1; i <= 8; i++)
        {
            camera.transform.localPosition = Vector3.right * i;
            Expect.Equal(13, canvas.sortingOrder, "camera motion doesn't change overlay canvas fields");
        }
    }

    private static void Depths()
    {
        var root = new GameObject().AddComponent<Canvas>();
        var child = new GameObject().AddComponent<RectTransform>();
        child.SetParent(root.transform, false);
        var renderer = child.gameObject.AddComponent<CanvasRenderer>();
        var reads = Count(PresentationReadKind.CanvasDepths, () =>
        {
            for (var i = 0; i < 4; i++)
            {
                Expect.Equal(1, renderer.absoluteDepth, "root painter depth");
                Expect.Equal(1, renderer.relativeDepth, "nearest canvas painter depth");
            }
        });
        child.SetParent(null, false);
        Expect.Equal(-1, renderer.absoluteDepth, "native hierarchy change is immediately visible");
        child.SetParent(root.transform, false);
        Expect.Equal(1, renderer.absoluteDepth, "reattached renderer has painter depth again");
        root.enabled = false;
        Expect.Equal(-1, renderer.relativeDepth, "canvas disable is immediately visible");
        Expect.Equal(1, reads, "eight unchanged depths make one native depth read");

        var cameraCanvas = new GameObject().AddComponent<Canvas>();
        var camera = new GameObject().AddComponent<Camera>();
        DisunityHost.RenderThroughCamera(cameraCanvas, camera, 30);
        var cameraChild = new GameObject().AddComponent<RectTransform>();
        cameraChild.SetParent(cameraCanvas.transform, false);
        var cameraRenderer = cameraChild.gameObject.AddComponent<CanvasRenderer>();
        var unrelated = new GameObject().transform;
        var cameraDepthReads = Count(PresentationReadKind.CanvasDepths, () =>
        {
            Expect.That(cameraRenderer.absoluteDepth >= 0, "camera canvas starts with renderer depth");
            unrelated.localPosition = Vector3.right;
            Expect.That(cameraRenderer.absoluteDepth >= 0, "unrelated transform mutation preserves renderer depth");
        });
        Expect.Equal(1, cameraDepthReads, "unrelated transform changes do not invalidate cached renderer depth");
        camera.enabled = false;
        Expect.Equal(-1, cameraRenderer.absoluteDepth, "camera visibility change invalidates cached renderer depth");
        camera.enabled = true;
        Expect.That(cameraRenderer.absoluteDepth >= 0, "camera reactivation invalidates cached hidden depth");
    }

    private static int Count(PresentationReadKind expected, Action action)
    {
        var calls = 0;
        PresentationReadInstrumentation.OnRead = kind => { if (kind == expected) calls++; };
        try { action(); }
        finally { PresentationReadInstrumentation.OnRead = null; }
        return calls;
    }
}
