using System.Text;
using Disunity.Native;
using UnityEngine;

namespace Disunity.Hosting;

public static partial class DisunityHost
{
    private const int ObjectTextLimit = 1024;

    internal static string ObjectText(GameObject owner, uint field)
    {
        Span<byte> bytes = stackalloc byte[ObjectTextLimit];
        return Encoding.UTF8.GetString(ReadObjectText(owner, field, bytes));
    }

    /// <summary>Whether an object's text equals <paramref name="value"/>, compared as UTF-8 without building a string.
    /// Camera.main and CompareTag ask this for every candidate on every call.</summary>
    internal static bool ObjectTextEquals(GameObject owner, uint field, string value)
    {
        ArgumentNullException.ThrowIfNull(value);
        Span<byte> stored = stackalloc byte[ObjectTextLimit];
        var text = ReadObjectText(owner, field, stored);
        // A string longer than the limit in characters encodes to more bytes than any stored text.
        if (value.Length > ObjectTextLimit) return false;
        Span<byte> wanted = stackalloc byte[value.Length * 3];
        return text.SequenceEqual(wanted[..Encoding.UTF8.GetBytes(value, wanted)]);
    }

    private static unsafe ReadOnlySpan<byte> ReadObjectText(GameObject owner, uint field, Span<byte> bytes)
    {
        uint written;
        fixed (byte* target = bytes)
            ThrowIfError(NativeBindings.disunity_object_text_read(WorldHandle, owner.NativeHandle, field, target, (uint)bytes.Length, &written));
        return bytes[..checked((int)written)];
    }
    internal static unsafe void ObjectText(GameObject owner, uint field, string text)
    {
        ArgumentNullException.ThrowIfNull(text);
        var bytes = Encoding.UTF8.GetBytes(text);
        fixed (byte* source = bytes)
            ThrowIfError(NativeBindings.disunity_object_text_write(WorldHandle, owner.NativeHandle, field, source, (uint)bytes.Length));
    }
    internal static unsafe uint ObjectFlags(GameObject owner)
    {
        var objectHandle = owner.NativeHandle;
        var stamp = PresentationReadCache.Current(owner, PresentationReadRevision.Flags);
        if (owner.FlagsObservation.TryRead(stamp, out var flags)) return flags;
        PresentationReadInstrumentation.Record(PresentationReadKind.ObjectFlags);
        ThrowIfError(NativeBindings.disunity_object_flags(WorldHandle, objectHandle, &flags));
        return owner.FlagsObservation.Store(stamp, flags);
    }

    internal static IEnumerable<GameObject> ActiveObjects() => Tracked.Where(value => !value.IsDestroyed && value.activeInHierarchy);
    /// <summary>Active objects of <paramref name="type"/>: GameObjects, and the components of each active GameObject.</summary>
    internal static UnityEngine.Object[] FindObjects(Type type) => ActiveObjects()
        .SelectMany(value => (type.IsInstanceOfType(value) ? new UnityEngine.Object[] { value } : [])
            .Concat(Components(value).Where(type.IsInstanceOfType))).ToArray();
    internal static T[] FindObjects<T>() where T : UnityEngine.Object => Array.ConvertAll(FindObjects(typeof(T)), value => (T)value);

    /// <summary>Every live GameObject and component of the world that is a <paramref name="type"/>, active or not.</summary>
    internal static UnityEngine.Object[] AllObjects(Type type) => Tracked.Where(value => !value.IsDestroyed)
        .SelectMany(value => (type.IsInstanceOfType(value) ? new UnityEngine.Object[] { value } : [])
            .Concat(Components(value).Distinct().Where(type.IsInstanceOfType))).ToArray();
}
