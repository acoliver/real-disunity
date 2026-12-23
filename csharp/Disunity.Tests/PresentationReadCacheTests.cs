using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;

internal static partial class PresentationReadCacheTests
{
    private sealed class Probe : MonoBehaviour { }
    private static readonly Dictionary<PresentationReadKind, int> Reads = new();

    [ManagedTest("PresentationReadCacheTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 259)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        PresentationReadInstrumentation.OnRead = Count;
        var failures = new List<string>();
        try
        {
            Capture(failures, () => ParentIsRevisionCached(failures));
            Capture(failures, () => ObjectFlagsAreRevisionCached(failures));
            Capture(failures, () => ScriptEnabledIsRevisionCached(failures));
            Capture(failures, () => UiRectIncludesViewportDependency(failures));
            Capture(failures, () => UiRectTracksRectTransform(failures));
            Capture(failures, () => RectIsRevisionCached(failures));
            Capture(failures, () => TransformIsRevisionCached(failures));
            Capture(failures, () => RectChildTracksParentRect(failures));
            Capture(failures, () => CameraRectMatrixIsRevisionCached(failures));
            NextTier(failures);
            Capture(failures, () => WorldResetClearsEntries(failures));
        }
        finally
        {
            PresentationReadInstrumentation.OnRead = null;
            DisunityHost.UnloadWorld();
        }
        if (failures.Count != 0) throw new InvalidOperationException(string.Join(Environment.NewLine, failures));
    }

    private static void ParentIsRevisionCached(List<string> failures)
    {
        var parent = DisunityHost.CreateGameObject().transform;
        var child = DisunityHost.CreateGameObject().transform;
        Check(failures, PresentationReadKind.Parent, () => _ = child.parent,
            () => child.localPosition = Vector3.one, () => SetNativeParent(child, parent));
        Expect.That(ReferenceEquals(parent, child.parent), "native reparent is visible immediately");
        var reads = Get(PresentationReadKind.Parent);
        Expect.Equal(parent.gameObject.RawHandle, DisunityHost.ParentHandle(child.gameObject), "shared parent handle");
        Expect.Equal(reads, Get(PresentationReadKind.Parent), "Transform.parent and ParentHandle share a read");
        child.SetParent(null, false);
        Expect.That(child.parent is null, "managed reparent is visible immediately");
    }

    private static unsafe void SetNativeParent(Transform child, Transform parent)
    {
        DisunityAdvance work;
        DisunityHost.ThrowIfError(NativeBindings.disunity_transform_parent(DisunityHost.WorldHandle,
            child.gameObject.RawHandle, parent.gameObject.RawHandle, 0, &work));
        DisunityHost.Drain(work);
    }

    private static void ObjectFlagsAreRevisionCached(List<string> failures)
    {
        var parent = DisunityHost.CreateGameObject();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(parent.transform, false);
        Check(failures, PresentationReadKind.ObjectFlags, () => _ = child.activeInHierarchy,
            () => child.transform.localPosition = Vector3.one, () => SetNativeInactive(parent));
        var reads = Get(PresentationReadKind.ObjectFlags);
        Expect.That(child.activeSelf && !child.activeInHierarchy, "native ancestor activity affects only activeInHierarchy");
        Expect.Equal(reads, Get(PresentationReadKind.ObjectFlags), "activeSelf and activeInHierarchy share a read");
        child.SetActive(false);
        Expect.That(!child.activeSelf, "managed SetActive is visible immediately");
    }

    private static unsafe void SetNativeInactive(GameObject value)
    {
        DisunityAdvance work;
        DisunityHost.ThrowIfError(NativeBindings.disunity_gameobject_set_active(DisunityHost.WorldHandle,
            value.RawHandle, 0, &work));
        DisunityHost.Drain(work);
    }

    private static void ScriptEnabledIsRevisionCached(List<string> failures)
    {
        var value = DisunityHost.AddComponent(new Probe());
        Check(failures, PresentationReadKind.ScriptEnabled, () => _ = value.enabled,
            () => value.transform.localPosition = Vector3.one, () => SetNativeDisabled(value));
        Expect.That(!value.enabled, "native enabled write is visible immediately");
        value.enabled = true;
        Expect.That(value.enabled, "managed enabled write is visible immediately");
    }

    private static unsafe void SetNativeDisabled(Probe value)
    {
        DisunityAdvance work;
        DisunityHost.ThrowIfError(NativeBindings.disunity_script_set_enabled(DisunityHost.WorldHandle,
            DisunityHost.ScriptIdentity(value), 0, &work));
        DisunityHost.Drain(work);
    }

    private static void UiRectIncludesViewportDependency(List<string> failures)
    {
        var value = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        var script = DisunityHost.AddComponent(new Probe());
        Check(failures, PresentationReadKind.UiRect, () => _ = value.rect,
            () => script.enabled = false, () => DisunityHost.SetViewport(900, 600));
    }

    private static void RectIsRevisionCached(List<string> failures)
    {
        var value = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        Check(failures, PresentationReadKind.Rect, () => _ = value.sizeDelta,
            () => value.localScale = Vector3.one * 2, () => NativeResize(value));
        Expect.Near(220, value.sizeDelta.x, "native raw rect write is visible immediately");
        value.sizeDelta = new Vector2(300, 100);
        Expect.Near(300, value.sizeDelta.x, "managed raw rect write is visible immediately");
    }

    private static unsafe void NativeResize(RectTransform value)
    {
        var layout = new DisunityRect { size_x = 220, size_y = 120 };
        DisunityHost.ThrowIfError(NativeBindings.disunity_rect_write(DisunityHost.WorldHandle, value.Handle, &layout));
    }

    private static void TransformIsRevisionCached(List<string> failures)
    {
        var value = DisunityHost.CreateGameObject().transform;
        Check(failures, PresentationReadKind.Transform, () => _ = value.localPosition,
            () => value.gameObject.SetActive(false), () => NativeMove(value));
        Expect.Near(12, value.localPosition.x, "native TRS write is visible immediately");
        value.localPosition = Vector3.one;
        Expect.Near(1, value.localPosition.x, "managed TRS write is visible immediately");
    }

    private static unsafe void NativeMove(Transform value)
    {
        var transform = new DisunityTransform { x = 12, qw = 1, sx = 1, sy = 1, sz = 1 };
        DisunityHost.ThrowIfError(NativeBindings.disunity_transform_write(DisunityHost.WorldHandle,
            value.gameObject.RawHandle, &transform));
    }

    private static void UiRectTracksRectTransform(List<string> failures)
    {
        var value = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        _ = value.rect;
        var reads = Get(PresentationReadKind.UiRect);
        value.sizeDelta = new Vector2(220, 120);
        Expect.Near(220, value.rect.width, "managed extent is current");
        Capture(failures, () => Expect.Equal(reads + 1, Get(PresentationReadKind.UiRect),
            "a RectTransform edit invalidates its resolved rectangle"));
        value.sizeDelta = new Vector2(300, 100);
        _ = value.rect;
        NativeResize(value);
        Expect.Near(220, value.rect.width, "native extent is current");
    }

    private static void RectChildTracksParentRect(List<string> failures)
    {
        var parent = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        parent.sizeDelta = new Vector2(100, 100);
        var child = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        child.SetParent(parent, false);
        child.anchorMin = child.anchorMax = Vector2.one;
        var reads = Get(PresentationReadKind.Transform);
        var before = child.localPosition;
        parent.sizeDelta = new Vector2(200, 100);
        var after = child.localPosition;
        Capture(failures, () => Expect.Equal(reads + 1, Get(PresentationReadKind.Transform),
            "parent resize recomputes layout without a native TRS re-read"));
        Capture(failures, () => Expect.Near(50, after.x - before.x, "parent resizing moves the right-anchored child"));
    }

    private static void WorldResetClearsEntries(List<string> failures)
    {
        var value = DisunityHost.CreateGameObject();
        _ = value.activeSelf;
        var reads = Get(PresentationReadKind.ObjectFlags);
        DisunityHost.UnloadWorld();
        DisunityHost.LoadWorld();
        _ = DisunityHost.CreateGameObject().activeSelf;
        Capture(failures, () => Expect.Equal(reads + 1, Get(PresentationReadKind.ObjectFlags),
            "a new world does not reuse object reads from the old world"));
    }

    private static void Check(List<string> failures, PresentationReadKind kind, Action read, Action unrelated, Action relevant)
    {
        var start = Get(kind);
        read();
        Capture(failures, () => Expect.Equal(start + 1, Get(kind), $"{kind} first access reads native"));
        read();
        Capture(failures, () => Expect.Equal(start + 1, Get(kind), $"{kind} repeated access is cached"));
        unrelated();
        read();
        Capture(failures, () => Expect.Equal(start + 1, Get(kind), $"{kind} unrelated change keeps cache"));
        relevant();
        read();
        Capture(failures, () => Expect.Equal(start + 2, Get(kind), $"{kind} relevant change refreshes once"));
    }

    private static void Capture(List<string> failures, Action test)
    {
        try { test(); }
        catch (Exception error) { failures.Add(error.Message); }
    }

    private static int Get(PresentationReadKind kind) => Reads.GetValueOrDefault(kind);
    private static void Count(PresentationReadKind kind) => Reads[kind] = Get(kind) + 1;
}
