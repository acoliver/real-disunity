using Disunity.Hosting;

namespace UnityEngine;

/// <summary>The searches behind the GetComponent family of <see cref="GameObject"/> and <see cref="Component"/>.
/// Components come in attachment order, the transform first. A search below or above an object includes
/// inactive objects only when asked, as Unity's does. The single-object searches walk the component lists
/// directly: the game calls them hundreds of thousands of times while it loads, so they must not allocate.</summary>
internal static class ComponentQueries
{
    // Matches gathered before the result array is sized. Nothing a search calls runs game code, so one buffer per
    // thread cannot be reentered.
    [ThreadStatic] private static Component[]? _matches;

#if DEBUG
    /// <summary>How many single-component lookups ran on this thread; tests read it.</summary>
    [ThreadStatic] internal static int FirstLookups;
#endif

    public static Component? First(GameObject owner, Type type)
    {
#if DEBUG
        FirstLookups++;
#endif
        using var timing = UpdateTiming.Api("GetComponent");
        ArgumentNullException.ThrowIfNull(type);
        var scripts = DisunityHost.ScriptsOf(owner);
        var native = DisunityHost.ComponentsOf(owner);
        if (type.IsInstanceOfType(owner.transform)) return owner.transform;
        for (var i = 0; i < scripts.Count; i++)
        {
            var value = scripts[i];
            if (value.Life < ComponentLife.Hidden && type.IsInstanceOfType(value)) return value;
        }
        for (var i = 0; i < native.Count; i++)
        {
            var value = native[i];
            if (value.Life < ComponentLife.Hidden && type.IsInstanceOfType(value)) return value;
        }
        return null;
    }

    public static T[] All<T>(GameObject owner, Type type)
    {
        using var timing = UpdateTiming.Api("GetComponent");
        ArgumentNullException.ThrowIfNull(type);
        var scripts = DisunityHost.ScriptsOf(owner);
        var native = DisunityHost.ComponentsOf(owner);
        var capacity = 1 + scripts.Count + native.Count;
        var matches = _matches is { } buffer && buffer.Length >= capacity ? buffer : _matches = new Component[capacity];
        var count = 0;
        AddUnique(owner.transform, type, matches, ref count);
        for (var i = 0; i < scripts.Count; i++)
            if (scripts[i].Life < ComponentLife.Hidden) AddUnique(scripts[i], type, matches, ref count);
        for (var i = 0; i < native.Count; i++)
            if (native[i].Life < ComponentLife.Hidden) AddUnique(native[i], type, matches, ref count);
        var results = new T[count];
        for (var i = 0; i < count; i++) results[i] = (T)(object)matches[i];
        System.Array.Clear(matches, 0, count);
        return results;
    }

    public static void Fill<T>(GameObject owner, Type type, List<T> results)
    {
        using var timing = UpdateTiming.Api("GetComponent");
        ArgumentNullException.ThrowIfNull(type);
        ArgumentNullException.ThrowIfNull(results);
        results.Clear();
        var scripts = DisunityHost.ScriptsOf(owner);
        var native = DisunityHost.ComponentsOf(owner);
        if (type.IsInstanceOfType(owner.transform)) results.Add((T)(object)owner.transform);
        for (var i = 0; i < scripts.Count; i++) Add(scripts[i], type, results);
        for (var i = 0; i < native.Count; i++) Add(native[i], type, results);
    }

    public static IEnumerable<Component> On(GameObject owner, Type type)
    {
        ArgumentNullException.ThrowIfNull(type);
        var matches = All<Component>(owner, type);
        for (var i = 0; i < matches.Length; i++) yield return matches[i];
    }

    private static void Add<T>(Component value, Type type, List<T> results)
    {
        if (value.Life < ComponentLife.Hidden && type.IsInstanceOfType(value) && !Contains(results, value)) results.Add((T)(object)value);
    }

    private static void AddUnique(Component value, Type type, Component[] matches, ref int count)
    {
        if (!type.IsInstanceOfType(value)) return;
        for (var i = 0; i < count; i++)
            if (ReferenceEquals(matches[i], value)) return;
        matches[count++] = value;
    }

    public static void Fill<T>(List<T> results, IEnumerable<Component> found)
    {
        ArgumentNullException.ThrowIfNull(results);
        results.Clear();
        foreach (var value in found) results.Add((T)(object)value);
    }

    private static bool Contains<T>(List<T> results, Component value)
    {
        for (var i = 0; i < results.Count; i++)
            if (ReferenceEquals(results[i], value)) return true;
        return false;
    }

    /// <summary>The object and then its descendants, depth first in sibling order.</summary>
    public static IEnumerable<GameObject> Descendants(GameObject root)
    {
        var pending = new Stack<GameObject>();
        pending.Push(root);
        while (pending.Count > 0)
        {
            var next = pending.Pop();
            yield return next;
            var below = DisunityHost.ChildrenOf(next.RawHandle);
            for (var i = below.Count - 1; i >= 0; i--) pending.Push(below[i]);
        }
    }

    /// <summary>The object, its parent, and so on up to the root.</summary>
    public static IEnumerable<GameObject> Ancestors(GameObject start)
    {
        for (Transform? current = start.transform; current is not null; current = current.parent) yield return current.gameObject;
    }

    // A search starts at its caller whether or not the caller is active: the caller's own components and those of
    // each descendant reached through objects that are active themselves count, and an inactive descendant and its
    // subtree are skipped, whatever the objects above the caller are. An Old World run (gpujob 001513) shows the
    // game assigning menu button labels from a clone that is still inactive, and the original labels those buttons,
    // so the search on an inactive caller finds the caller's active-self descendants.
    public static IEnumerable<Component> InChildren(GameObject root, Type type, bool includeInactive)
    {
        var found = new List<Component>();
        FillInChildren(root, type, includeInactive, found, firstOnly: false);
        return found;
    }

    public static IEnumerable<Component> InParents(GameObject start, Type type, bool includeInactive)
    {
        var found = new List<Component>();
        FillInParents(start, type, includeInactive, found, firstOnly: false);
        return found;
    }

    // Old World's tooltip manager searches a panel's children every frame. These walks reuse one stack and one ancestor
    // list per thread and add matches straight to the caller's list, so a repeated search allocates nothing. Nothing
    // they call runs game code, so the buffers cannot be reentered.
    [ThreadStatic] private static Stack<GameObject>? _walk;
    [ThreadStatic] private static List<GameObject>? _chain;
    [ThreadStatic] private static List<GameObject>? _children;

    /// <summary>Clears <paramref name="results"/> and adds the matches on the caller and the descendants the search
    /// reaches, in the order <see cref="InChildren"/> lists them; with <paramref name="firstOnly"/>, only the first.</summary>
    public static void FillInChildren<T>(GameObject root, Type type, bool includeInactive, List<T> results, bool firstOnly)
    {
        ArgumentNullException.ThrowIfNull(type);
        ArgumentNullException.ThrowIfNull(results);
        results.Clear();
        var pending = _walk ??= new Stack<GameObject>();
        var children = _children ??= new List<GameObject>();
        pending.Clear();
        pending.Push(root);
        while (pending.TryPop(out var next))
        {
            if (AddOwn(next, type, results, firstOnly)) break;
            children.Clear();
            if (next.RawHandle != 0) DisunityHost.AddChildren(next.RawHandle, children);
            for (var i = children.Count - 1; i >= 0; i--)
                if (includeInactive || children[i].activeSelf) pending.Push(children[i]);
        }
        pending.Clear();
        children.Clear();
    }

    /// <summary>Clears <paramref name="results"/> and adds the matches on the caller and its parents, in the order
    /// <see cref="InParents"/> lists them; with <paramref name="firstOnly"/>, only the first.</summary>
    public static void FillInParents<T>(GameObject start, Type type, bool includeInactive, List<T> results, bool firstOnly)
    {
        ArgumentNullException.ThrowIfNull(type);
        ArgumentNullException.ThrowIfNull(results);
        results.Clear();
        var chain = _chain ??= new List<GameObject>();
        chain.Clear();
        var firstActive = 0;
        for (Transform? current = start.transform; current is not null; current = current.parent)
        {
            if (!includeInactive && !current.gameObject.activeSelf) firstActive = chain.Count + 1;
            chain.Add(current.gameObject);
        }
        for (var i = firstActive; i < chain.Count; i++)
            if (AddOwn(chain[i], type, results, firstOnly)) break;
        chain.Clear();
    }

    // Adds the owner's matches in GetComponents order; true when only the first was wanted and it was found.
    private static bool AddOwn<T>(GameObject owner, Type type, List<T> results, bool firstOnly)
    {
        if (firstOnly)
        {
            if (First(owner, type) is not { } match) return false;
            results.Add((T)(object)match);
            return true;
        }
        var start = results.Count;
        if (type.IsInstanceOfType(owner.transform)) results.Add((T)(object)owner.transform);
        var scripts = DisunityHost.ScriptsOf(owner);
        for (var i = 0; i < scripts.Count; i++) AddFrom(scripts[i], type, results, start);
        var native = DisunityHost.ComponentsOf(owner);
        for (var i = 0; i < native.Count; i++) AddFrom(native[i], type, results, start);
        return false;
    }

    private static void AddFrom<T>(Component value, Type type, List<T> results, int start)
    {
        if (value.Life >= ComponentLife.Hidden || !type.IsInstanceOfType(value)) return;
        for (var i = start; i < results.Count; i++)
            if (ReferenceEquals(results[i], value)) return;
        results.Add((T)(object)value);
    }

}
