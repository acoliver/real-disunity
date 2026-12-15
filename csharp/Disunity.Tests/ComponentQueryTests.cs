using Disunity.Hosting;
using UnityEngine;

internal static class ComponentQueryTests
{
    private interface IMarker { }
    private class BaseMarker : MonoBehaviour, IMarker { }
    private sealed class DerivedMarker : BaseMarker { }
    private sealed class OtherMarker : MonoBehaviour { }
    private sealed class HiddenMarker : MonoBehaviour, IMarker { }
    private sealed class MissingMarker : MonoBehaviour { }

    [ManagedTest("component-query", Library = LibraryUse.Before, InFullRun = true, Order = 264)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            QueryResultsMatchTheOriginalSequence();
            GetComponentCallsAllocateNothing();
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void QueryResultsMatchTheOriginalSequence()
    {
        var parent = new GameObject("parent");
        var owner = new GameObject("owner");
        var child = new GameObject("child");
        owner.transform.SetParent(parent.transform, false);
        child.transform.SetParent(owner.transform, false);
        var derived = owner.AddComponent<DerivedMarker>();
        var other = owner.AddComponent<OtherMarker>();
        var hidden = owner.AddComponent<HiddenMarker>();
        UnityEngine.Object.DestroyImmediate(hidden);
        var renderer = owner.AddComponent<MeshRenderer>();
        Check(owner, typeof(Component));
        Check(owner, typeof(Transform));
        Check(owner, typeof(BaseMarker));
        Check(owner, typeof(IMarker));
        Check(owner, typeof(Renderer));
        Check(owner, typeof(MissingMarker));
        Expect.That(ReferenceEquals(owner.GetComponent(typeof(BaseMarker)), derived), "Type query returns first assignable script");
        Expect.That(owner.TryGetComponent<BaseMarker>(out var typed) && ReferenceEquals(typed, derived), "generic TryGetComponent returns first script");
        Expect.That(owner.TryGetComponent(typeof(Renderer), out var untyped) && ReferenceEquals(untyped, renderer), "Type TryGetComponent returns native component");
        Expect.That(ReferenceEquals(owner.GetComponent<OtherMarker>(), other), "generic query returns attached script");
        Expect.Sequence(OriginalInChildren(owner, typeof(IMarker)), owner.GetComponentsInChildren(typeof(IMarker), true), "children results match the original component sequence");
        Expect.Sequence(OriginalInParents(child, typeof(IMarker)), child.GetComponentsInParent(typeof(IMarker), true), "parent results match the original component sequence");
        Expect.That(ReferenceEquals(owner.GetComponentInChildren<OtherMarker>(true), other), "children query includes root");
        Expect.That(ReferenceEquals(child.GetComponentInParent<BaseMarker>(true), derived), "parent query includes ancestors");
        owner.SetActive(false);
        Expect.That(owner.GetComponentsInChildren<OtherMarker>().Length == 1, "children counts the inactive caller's own components by default");
        Expect.That(owner.GetComponentsInChildren<OtherMarker>(true).Length == 1, "children includes inactive root when requested");
        Expect.That(child.GetComponentInParent<BaseMarker>() is null, "parents excludes inactive ancestor by default");
        Expect.That(ReferenceEquals(child.GetComponentInParent<BaseMarker>(true), derived), "parents includes inactive ancestor when requested");
    }

    private static void Check(GameObject owner, Type type)
    {
        var expected = Original(owner, type);
        var actual = owner.GetComponents(type);
        Expect.Sequence(expected, actual, $"GetComponents({type}) preserves the original order");
        var list = new List<Component> { owner.transform };
        owner.GetComponents(type, list);
        Expect.Sequence(expected, list, $"list GetComponents({type}) replaces contents");
        if (type == typeof(BaseMarker) || type == typeof(IMarker))
        {
            var generic = owner.GetComponents<IMarker>();
            var typed = new List<IMarker>();
            owner.GetComponents(typed);
            Expect.Sequence(expected.Cast<IMarker>(), generic, "generic GetComponents preserves the original order");
            Expect.Sequence(expected.Cast<IMarker>(), typed, "generic list GetComponents preserves the original order");
        }
    }

    private static Component[] Original(GameObject owner, Type type) =>
        DisunityHost.Components(owner).Distinct().Where(type.IsInstanceOfType).ToArray();

    private static Component[] OriginalInChildren(GameObject owner, Type type) =>
        ComponentQueries.Descendants(owner).SelectMany(value => Original(value, type)).ToArray();

    private static Component[] OriginalInParents(GameObject owner, Type type) =>
        ComponentQueries.Ancestors(owner).SelectMany(value => Original(value, type)).ToArray();

    private static void GetComponentCallsAllocateNothing()
    {
        var owner = new GameObject("allocation");
        owner.AddComponent<DerivedMarker>();
        for (var i = 0; i < 1_000; i++)
        {
            _ = owner.GetComponent<DerivedMarker>();
            _ = owner.GetComponent<MissingMarker>();
            _ = owner.TryGetComponent<DerivedMarker>(out _);
            _ = owner.TryGetComponent<MissingMarker>(out _);
        }
        var before = GC.GetAllocatedBytesForCurrentThread();
        for (var i = 0; i < 1_000; i++)
        {
            _ = owner.GetComponent<DerivedMarker>();
            _ = owner.GetComponent<MissingMarker>();
            _ = owner.TryGetComponent<DerivedMarker>(out _);
            _ = owner.TryGetComponent<MissingMarker>(out _);
        }
        var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        Console.WriteLine($"GetComponent/TryGetComponent: {allocated / 4_000d} bytes per call across found and missing lookups");
        Expect.Equal(0L, allocated, $"1,000 found and missing GetComponent and TryGetComponent calls allocated {allocated} bytes");
    }
}
