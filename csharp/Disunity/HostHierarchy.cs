using Disunity.Native;
using UnityEngine;

namespace Disunity.Hosting;

public static partial class DisunityHost
{
    private static long _lastSiblingKey;

    /// <summary>A key larger than every earlier one; siblings are ordered by it.</summary>
    internal static long NextSiblingKey() => Interlocked.Increment(ref _lastSiblingKey);

    internal static unsafe ulong ParentHandle(GameObject value)
    {
        var objectHandle = value.NativeHandle;
        var stamp = PresentationReadCache.Current(value, PresentationReadRevision.Parent);
        if (value.ParentObservation.TryRead(stamp, out var handle)) return handle;
#if DEBUG
        Transform.OnNativeParentQuery?.Invoke();
#endif
        PresentationReadInstrumentation.Record(PresentationReadKind.Parent);
        ThrowIfError(NativeBindings.disunity_transform_get_parent(WorldHandle, objectHandle, &handle));
        return value.ParentObservation.Store(stamp, handle);
    }


    internal static GameObject? TrackedObject(ulong handle) => TrackedByHandle.GetValueOrDefault(handle);

    /// <summary>The live objects whose parent is <paramref name="parent"/> (0 for the roots), in sibling order.</summary>
    internal static List<GameObject> ChildrenOf(ulong parent) => parent == 0 ? Roots() : ChildrenBelow(parent);

    /// <summary>The roots are the objects with no parent, found by one pass over the world.</summary>
    private static List<GameObject> Roots() => Tracked
        .Where(value => !value.IsDestroyed && ParentHandle(value) == 0)
        .OrderBy(value => value.SiblingKey).ToList();

    /// <summary>The native world lists the children of one object; their order among siblings is kept here.</summary>
    private static List<GameObject> ChildrenBelow(ulong parent)
    {
        var children = new List<GameObject>();
        if (!TrackedByHandle.TryGetValue(parent, out var owner) || owner.IsDestroyed) return children;
        children.AddRange(UnorderedChildren(owner));
        children.Sort((first, second) => first.SiblingKey.CompareTo(second.SiblingKey));
        return children;
    }

    internal static IEnumerable<GameObject> UnorderedChildren(GameObject owner)
    {
        PresentationReadInstrumentation.Record(PresentationReadKind.ChildEnumeration);
        foreach (var handle in NativeChildren(owner))
            if (TrackedByHandle.TryGetValue(handle, out var child) && !child.IsDestroyed) yield return child;
    }

    private static unsafe ulong[] NativeChildren(GameObject parent)
    {
        var stamp = PresentationReadCache.Current(parent, PresentationReadRevision.Children);
        if (parent.ChildrenObservation.TryRead(stamp, out var previous)) return previous;
        Span<ulong> handles = stackalloc ulong[16];
        if (previous is { Length: > 16 }) handles = new ulong[previous.Length];
        while (true)
        {
            uint count;
            DisunityResult result;
            PresentationReadInstrumentation.Record(PresentationReadKind.Children);
            fixed (ulong* buffer = handles) result = NativeBindings.disunity_transform_children(WorldHandle, parent.RawHandle, buffer, (uint)handles.Length, &count);
            if (result.code == 0) return parent.ChildrenObservation.Store(stamp, handles[..(int)count].ToArray());
            if (result.code != BufferTooSmall) ThrowIfError(result);
            handles = new ulong[count];
        }
    }

    private const int BufferTooSmall = 2;
}
