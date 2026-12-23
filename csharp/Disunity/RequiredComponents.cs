using System.Collections.Concurrent;

namespace UnityEngine;

/// <summary>
/// Adds the components a type's <see cref="RequireComponent"/> attributes name before <see cref="GameObject.AddComponent(Type)"/>
/// creates it. The attribute is read on the type and on every base type, the most derived type first, so a derived
/// requirement satisfies a base requirement naming a type it derives from. A required type that is
/// <see cref="Transform"/> itself is skipped because every object has a transform. A required type that is abstract, an
/// interface or not a <see cref="Component"/> cannot be added, so the engine logs an error naming both types and carries on
/// with the requesting component. An attribute that names a type the engine lacks cannot be read: the engine logs one error
/// for that type level, skips its requirements and adds the other levels' requirements and the component. A cycle of requirements adds each type once.
/// </summary>
internal static class RequiredComponents
{
    private sealed record RequirementRead(RequireComponent[] Attributes, string? ErrorType, string? ErrorMessage);
    private static readonly ConcurrentDictionary<Type, Lazy<RequirementRead>> Cache = new();

    public static void Satisfy(GameObject owner, Type requester) => Satisfy(owner, requester, [requester]);

    private static void Satisfy(GameObject owner, Type requester, HashSet<Type> inProgress)
    {
        foreach (var required in Required(owner, requester))
        {
            if (required == typeof(Transform) || ComponentQueries.First(owner, required) is not null) continue;
            if (!typeof(Component).IsAssignableFrom(required) || required.IsAbstract)
            {
                Debug.LogError($"{requester} requires {required}, which cannot be added to a GameObject, so it was not added", owner);
                continue;
            }
            if (!inProgress.Add(required)) continue;
            Satisfy(owner, required, inProgress);
            owner.AttachNew(required);
            inProgress.Remove(required);
        }
    }

    private static IEnumerable<Type> Required(GameObject owner, Type type)
    {
        var chain = new List<Type>();
        for (var current = type; current is not null; current = current.BaseType) chain.Add(current);
        return chain
            .SelectMany(level => RequirementsOf(owner, type, level))
            .SelectMany(attribute => new[] { attribute.m_Type0, attribute.m_Type1, attribute.m_Type2 })
            .OfType<Type>();
    }

    /// <summary>
    /// The attributes of one type level. An attribute that names a type the engine does not have cannot be read; the
    /// error names the requesting type and the level, and that level's requirements are skipped.
    /// </summary>
    private static RequireComponent[] RequirementsOf(GameObject owner, Type requester, Type level)
    {
        var result = Cache.GetOrAdd(level, key => new Lazy<RequirementRead>(() => ReadRequirements(key))).Value;
        if (result.ErrorType is not null)
            Debug.LogError($"{requester} has a RequireComponent attribute on {level} ({result.ErrorType}: {result.ErrorMessage}) that cannot be read, so that level's requirements were not added", owner);
        return result.Attributes;
    }

    private static RequirementRead ReadRequirements(Type level)
    {
        try { return new([.. level.GetCustomAttributes(typeof(RequireComponent), inherit: false).Cast<RequireComponent>()], null, null); }
        catch (Exception error) when (error is TypeLoadException or IOException or BadImageFormatException or ArgumentException)
        {
            return new([], error.GetType().Name, error.Message);
        }
    }
}
