using System.Collections;
using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;

internal static partial class PresentationReadCacheTests
{
    private static void NextTier(List<string> failures)
    {
        foreach (var test in new Action<List<string>>[] { Children, CameraValues, CameraMatrices, CanvasValues,
            RendererValues, RotationValues, Cancellation, LocalizedReads, LocalizedLayout, SizeOnlyLayout })
            Capture(failures, () => test(failures));
    }

    private static void Children(List<string> failures)
    {
        var parent = DisunityHost.CreateGameObject().transform;
        var other = DisunityHost.CreateGameObject().transform;
        var first = DisunityHost.CreateGameObject().transform;
        var second = DisunityHost.CreateGameObject().transform;
        first.SetParent(parent, false);
        second.SetParent(parent, false);
        Check(failures, PresentationReadKind.Children, () => _ = parent.childCount,
            () => parent.localPosition = Vector3.one, () => SetNativeParent(second, other));
        Expect.Equal(1, parent.childCount, "native reparent updates old parent's children");
        Expect.Equal(1, other.childCount, "native reparent updates new parent's children");
        second.SetParent(parent, false);
        Expect.Equal(2, parent.childCount, "managed reparent updates children");
        var beforeReorder = Get(PresentationReadKind.Children);
        second.SetAsFirstSibling();
        Expect.Equal(second, parent.GetChild(0), "sibling order changes within the same frame");
        Capture(failures, () => Expect.Equal(beforeReorder + 1, Get(PresentationReadKind.Children), "sibling reorder refreshes the parent once"));
    }

    private static unsafe void CameraValues(List<string> failures)
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        var other = DisunityHost.CreateGameObject().AddComponent<Camera>();
        DisunityCamera value;
        DisunityHost.ThrowIfError(NativeBindings.disunity_camera_read(DisunityHost.WorldHandle, camera.Handle, &value));
        value.depth = 3;
        var changed = value;
        Check(failures, PresentationReadKind.Camera, () => _ = camera.depth,
            () => WriteCamera(other, changed), () => WriteCamera(camera, changed));
        Expect.Near(3, camera.depth, "native camera write");
        camera.depth = 4;
        Expect.Near(4, camera.depth, "managed camera write");
    }

    private static unsafe void WriteCamera(Camera camera, DisunityCamera value) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_camera_write(DisunityHost.WorldHandle, camera.Handle, &value));

    private static void CameraMatrices(List<string> failures)
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        var parent = DisunityHost.CreateGameObject().transform;
        camera.transform.SetParent(parent, false);
        var custom = Matrix4x4.Scale(Vector3.one * 2);
        Check(failures, PresentationReadKind.CameraMatrix, () => _ = camera.projectionMatrix,
            () => parent.localPosition = Vector3.one, () => NativeProjection(camera, custom));
        Expect.Equal(custom, camera.projectionMatrix, "native projection override");
        camera.ResetProjectionMatrix();
        DisunityHost.SetViewport(800, 600);
        var before = camera.projectionMatrix;
        DisunityHost.SetViewport(1000, 600);
        Expect.That(before.m00 != camera.projectionMatrix.m00, "viewport changes derived projection immediately");
        before = camera.worldToCameraMatrix;
        NativeMove(parent);
        Expect.That(before.m03 != camera.worldToCameraMatrix.m03, "native ancestor pose changes derived view");
        camera.worldToCameraMatrix = custom;
        Expect.Equal(custom, camera.worldToCameraMatrix, "managed view override");
    }

    private static unsafe void NativeProjection(Camera camera, Matrix4x4 matrix)
    {
        var data = stackalloc float[16];
        for (var i = 0; i < 16; i++) data[i] = matrix[i];
        DisunityHost.ThrowIfError(NativeBindings.disunity_camera_matrix_write(DisunityHost.WorldHandle, camera.Handle, 0, data));
    }

    private static void CanvasValues(List<string> failures)
    {
        var canvas = DisunityHost.CreateGameObject().AddComponent<Canvas>();
        var value = canvas.Read();
        value.sorting_order = 9;
        // Start with a new wrapper so production's initial cache population is observable.
        canvas = DisunityHost.CreateGameObject().AddComponent<Canvas>();
        Check(failures, PresentationReadKind.Canvas, () => _ = canvas.sortingOrder,
            () => canvas.transform.localPosition = Vector3.one, () => WriteCanvas(canvas, value));
        Expect.Equal(9, canvas.sortingOrder, "native canvas write");
        canvas.sortingOrder = 7;
        Expect.Equal(7, canvas.sortingOrder, "managed canvas write");
    }

    private static unsafe void WriteCanvas(Canvas canvas, DisunityCanvas value) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_write(DisunityHost.WorldHandle, canvas.Handle, &value));

    private static unsafe void RendererValues(List<string> failures)
    {
        var renderer = DisunityHost.CreateGameObject().AddComponent<CanvasRenderer>();
        DisunityCanvasRenderer value;
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_read(DisunityHost.WorldHandle, renderer.Handle, &value));
        value.alpha = 0.25f;
        var changed = value;
        Check(failures, PresentationReadKind.CanvasRenderer, () => _ = renderer.GetAlpha(),
            () => renderer.transform.localPosition = Vector3.one, () => WriteRenderer(renderer, changed));
        Expect.Near(0.25f, renderer.GetAlpha(), "native renderer write");
        renderer.SetAlpha(0.75f);
        Expect.Near(0.75f, renderer.GetAlpha(), "managed renderer write");
    }

    private static unsafe void WriteRenderer(CanvasRenderer renderer, DisunityCanvasRenderer value) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_write(DisunityHost.WorldHandle, renderer.Handle, &value));

    private static unsafe void RotationValues(List<string> failures)
    {
        var child = DisunityHost.CreateGameObject().transform;
        var parent = DisunityHost.CreateGameObject().transform;
        child.SetParent(parent, false);
        parent.localScale = new Vector3(-2, 3, 4);
        child.localRotation = Quaternion.Euler(15, 25, 35);
        _ = child.localRotation;
        _ = parent.localRotation;
        var start = Get(PresentationReadKind.Rotation);
        AssertRotation(child);
        AssertRotation(child);
        child.gameObject.SetActive(false);
        AssertRotation(child);
        DisunityHost.ThrowIfError(NativeBindings.disunity_rotation_write(DisunityHost.WorldHandle, parent.gameObject.RawHandle, 0, 1, 0, 0));
        AssertRotation(child);
        SetNativeParent(child, DisunityHost.CreateGameObject().transform);
        AssertRotation(child);
        Capture(failures, () => Expect.Equal(start, Get(PresentationReadKind.Rotation), "rotation uses cached local state instead of native rotation reads"));
    }

    private static unsafe void AssertRotation(Transform transform)
    {
        float x, y, z, w;
        DisunityHost.ThrowIfError(NativeBindings.disunity_rotation_read(DisunityHost.WorldHandle, transform.gameObject.RawHandle, &x, &y, &z, &w));
        Expect.Near(1, MathF.Abs(Quaternion.Dot(new Quaternion(x, y, z, w), transform.rotation)), "world rotation matches native");
    }

    private static void Cancellation(List<string> failures)
    {
        var probe = DisunityHost.AddComponent(new Probe());
        var disposed = 0;
        var routine = probe.StartCoroutine(Waiting(() => disposed++))!;
        var start = Get(PresentationReadKind.Cancellation);
        DisunityHost.DrainCancelled();
        NativeMove(probe.transform);
        DisunityHost.DrainCancelled();
        Capture(failures, () => Expect.Equal(start, Get(PresentationReadKind.Cancellation), "empty drains make no native calls"));
        start = Get(PresentationReadKind.Cancellation);
        SetNativeInactive(probe.gameObject);
        DisunityHost.DrainCancelled();
        Expect.Equal(1, disposed, "native deactivation disposes the coroutine in the same frame");
        Capture(failures, () => Expect.Equal(start + 1, Get(PresentationReadKind.Cancellation), "one cancellation needs one dequeue"));
        probe.gameObject.SetActive(true);
        routine = probe.StartCoroutine(Waiting(() => disposed++))!;
        probe.StopCoroutine(routine);
        Expect.Equal(2, disposed, "managed stop disposes the coroutine in the same frame");
    }

    private static IEnumerator Waiting(Action dispose)
    {
        try { while (true) yield return null; }
        finally { dispose(); }
    }

    private static void LocalizedReads(List<string> failures)
    {
        var child = DisunityHost.AddComponent(new Probe());
        var other = DisunityHost.AddComponent(new Probe());
        var parent = DisunityHost.CreateGameObject().transform;
        var destination = DisunityHost.CreateGameObject().transform;
        SetNativeParent(child.transform, parent);
        Check(failures, PresentationReadKind.Parent, () => _ = child.transform.parent,
            () => SetNativeParent(other.transform, parent), () => SetNativeParent(child.transform, destination));
        Check(failures, PresentationReadKind.ScriptEnabled, () => _ = child.enabled,
            () => SetNativeDisabled(other), () => SetNativeDisabled(child));
        Check(failures, PresentationReadKind.ObjectFlags, () => _ = child.gameObject.activeInHierarchy,
            () => SetNativeInactive(other.gameObject), () => SetNativeInactive(destination.gameObject));
        Check(failures, PresentationReadKind.Transform, () => _ = child.transform.localPosition,
            () => NativeMove(other.transform), () => NativeMove(child.transform));
    }

    private static void LocalizedLayout(List<string> failures)
    {
        var parent = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        var child = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        var other = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        SetNativeParent(child, parent);
        Check(failures, PresentationReadKind.Rect, () => _ = child.sizeDelta,
            () => NativeResize(other), () => NativeResize(child));
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        Check(failures, PresentationReadKind.UiRect, () => _ = child.rect,
            () => { NativeMove(other); NativeMove(camera.transform); }, () => NativeResize(parent));
    }

    // A rectangle's size and pivot do not depend on where it or its ancestors sit, so their moves keep it cached.
    // Its own pivot, which no size input counts, and its canvas mode still refresh it.
    private static void SizeOnlyLayout(List<string> failures)
    {
        var parent = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        var child = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        SetNativeParent(child, parent);
        Check(failures, PresentationReadKind.UiRect, () => _ = child.rect,
            () => { NativeMove(parent); parent.anchoredPosition = new Vector2(5, 7); },
            () => child.pivot = new Vector2(0.25f, 0.75f));
        Capture(failures, () => Expect.Near(-0.25f * child.rect.width, child.rect.x, "the refreshed rectangle uses the new pivot"));
        var canvas = parent.gameObject.AddComponent<Canvas>();
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        _ = child.rect;
        var reads = Get(PresentationReadKind.UiRect);
        canvas.renderMode = RenderMode.ScreenSpaceCamera;
        canvas.worldCamera = camera;
        _ = child.rect;
        _ = child.rect;
        Capture(failures, () => Expect.Equal(reads + 1, Get(PresentationReadKind.UiRect), "a canvas mode change refreshes a rectangle once"));
    }
}
