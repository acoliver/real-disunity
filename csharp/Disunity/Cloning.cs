using System.Collections;
using System.Collections.Concurrent;
using System.Reflection;
using Disunity.Native;
using UnityEngine;
using EngineObject = UnityEngine.Object;

namespace Disunity.Hosting;

public static partial class DisunityHost
{
    private static readonly ConcurrentDictionary<Type, Lazy<FieldInfo[]>> SerializedFieldCache = new();

    internal static unsafe T Instantiate<T>(T original, Transform? parent, Vector3? position = null, Quaternion? rotation = null) where T : EngineObject
    {
        EnsureWorld();
        ulong root;
        uint count;
        ThrowIfError(NativeBindings.disunity_clone_create(WorldHandle, original.Owner!.NativeHandle,
            parent?.gameObject.NativeHandle ?? 0, &root, &count));
        var rows = new DisunityCloneRow[count];
        uint written;
        fixed (DisunityCloneRow* pointer = rows)
            ThrowIfError(NativeBindings.disunity_clone_copy(WorldHandle, root, pointer, count, &written));
        if (written != count) throw new InvalidOperationException("clone binding count changed");
        var remap = new Dictionary<object, object>(ReferenceEqualityComparer.Instance);
        var objects = new Dictionary<ulong, GameObject>();
        foreach (var row in rows.Where(row => row.kind == 0))
        {
            var source = ResolveObject(row.source);
            var target = Track(new GameObject(row.target));
            if (source.transform is RectTransform) target.Transform = new RectTransform { gameObject = target };
            objects.Add(row.target, target);
            remap.Add(source, target);
            remap.Add(source.transform, target.transform);
        }
        try
        {
            foreach (var row in rows.Where(row => row.kind == 2))
            {
                var source = NativeComponents[row.source];
                var owner = objects[row.owner];
                var target = source is RectTransform ? owner.transform : (Component)(Activator.CreateInstance(source.GetType(), nonPublic: true)
                    ?? throw new NotSupportedException($"cannot construct {source.GetType()}"));
                target.Handle = row.target;
                target.gameObject = owner;
                NativeComponents.Add(row.target, target);
                remap[source] = target;
            }
            var natives = new List<(NativeComponent Source, NativeComponent Target)>();
            foreach (var row in rows.Where(row => row.kind == 2 && NativeComponents[row.source] is NativeComponent))
                natives.Add(((NativeComponent)NativeComponents[row.source], (NativeComponent)NativeComponents[row.target]));
            var scripts = new List<(MonoBehaviour Source, MonoBehaviour Target)>();
            foreach (var row in rows.Where(row => row.kind == 1))
            {
                var source = Scripts[row.source];
                var target = (MonoBehaviour)(Activator.CreateInstance(source.GetType(), nonPublic: true)
                    ?? throw new NotSupportedException($"cannot construct {source.GetType()}"));
                target.gameObject = objects[row.owner];
                var identity = checked(_nextScript++);
                ThrowIfError(NativeBindings.disunity_clone_bind(WorldHandle, root, row.target, identity));
                BindScript(identity, target);
                remap.Add(source, target);
                scripts.Add((source, target));
            }
            if (position is { } targetPosition) objects[root].transform.position = targetPosition;
            if (rotation is { } targetRotation) objects[root].transform.rotation = targetRotation;
            var copied = new Dictionary<object, object>(ReferenceEqualityComparer.Instance);
            EngineObject Remapped(EngineObject original) => (EngineObject)remap.GetValueOrDefault(original, original);
            foreach (var (source, target) in natives) target.CopyManagedState(source, Remapped);
            foreach (var row in rows.Where(row => row.kind == 2 && NativeComponents[row.source] is Animator))
                ((Animator)NativeComponents[row.target]).CopyManagedState((Animator)NativeComponents[row.source], Remapped);
            foreach (var (source, target) in scripts)
                foreach (var field in SerializedFields(source.GetType()))
                    field.SetValue(target, CopyField(field.GetValue(source), remap, copied));
        }
        catch (Exception failure)
        {
            try { ThrowIfError(NativeBindings.disunity_clone_abort(WorldHandle, root)); }
            catch (Exception rollback) { failure.Data["CloneRollbackFailure"] = rollback; }
            Release(objects.Values);
            throw;
        }
        DisunityAdvance work;
        ThrowIfError(NativeBindings.disunity_clone_activate(WorldHandle, root, &work));
        Drain(work);
        HierarchyMessages.Children(parent?.gameObject);
        return (T)remap[original];
    }

    /// <summary>A copy of a script asset: a new asset of the same class holding a copy of the serialized fields,
    /// enabled once they are set. Nested serializable data is copied; references to other objects are kept.</summary>
    internal static ScriptableObject CloneAsset(ScriptableObject original)
    {
        var clone = (ScriptableObject)Activator.CreateInstance(original.GetType(), nonPublic: true)!;
        var remap = new Dictionary<object, object>(ReferenceEqualityComparer.Instance);
        var copied = new Dictionary<object, object>(ReferenceEqualityComparer.Instance);
        foreach (var field in SerializedFields(original.GetType()))
            field.SetValue(clone, CopyField(field.GetValue(original), remap, copied));
        return RegisterAsset(original.Named(clone));
    }

    internal static FieldInfo[] SerializedFields(Type type) => SerializedFieldCache.GetOrAdd(type,
        key => new Lazy<FieldInfo[]>(() => BuildSerializedFields(key))).Value;

    private static FieldInfo[] BuildSerializedFields(Type type)
    {
        var fields = new List<FieldInfo>();
        for (var current = type; current != null && current != typeof(MonoBehaviour); current = current.BaseType)
            foreach (var field in current.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                if (!field.IsStatic && !field.IsInitOnly && !field.IsDefined(typeof(NonSerializedAttribute))
                    && (field.IsPublic || field.IsDefined(typeof(SerializeField)) || field.IsDefined(typeof(SerializeReference)))) fields.Add(field);
        return fields.ToArray();
    }

    // A curve and a gradient keep their keys in readonly lists, which the field walk skips, so they copy through their
    // public keys like any other value the game set.
    private static Gradient CopyGradient(Gradient gradient)
    {
        var copy = new Gradient { mode = gradient.mode, colorSpace = gradient.colorSpace };
        copy.SetKeys(gradient.colorKeys, gradient.alphaKeys);
        return copy;
    }

    private static object? CopyField(object? value, Dictionary<object, object> remap, Dictionary<object, object> copied)
    {
        if (value == null) return null;
        if (value is Sprite or Font or Material) return value;
        if (value is EngineObject) return remap.GetValueOrDefault(value, value);
        if (value is RectOffset offset) return new RectOffset(offset.left, offset.right, offset.top, offset.bottom);
        if (value is AnimationCurve curve) return new AnimationCurve(curve.keys) { preWrapMode = curve.preWrapMode, postWrapMode = curve.postWrapMode };
        if (value is Gradient gradient) return CopyGradient(gradient);
        var type = value.GetType();
        if (value is Vector3 or Vector2 or Vector4 or Vector2Int or Vector3Int or Quaternion or Rect or RectInt or Color or Color32 or Bounds or BoundsInt or Matrix4x4 or Plane or Ray || type.IsPrimitive || type.IsEnum || type == typeof(string) || type == typeof(decimal)) return value;
        if (copied.TryGetValue(value, out var known)) return known;
        if (value is Array array)
        {
            if (array.Rank != 1) throw new NotSupportedException("only one-dimensional serialized arrays are supported");
            var result = Array.CreateInstance(type.GetElementType()!, array.Length);
            copied.Add(value, result);
            for (var i = 0; i < array.Length; i++) result.SetValue(CopyField(array.GetValue(i), remap, copied), i);
            return result;
        }
        var fields = SerializedFields(type);
        // An engine struct whose state is all private, such as LayerMask, is plain data that boxing already copied.
        if (type.IsValueType && fields.Length == 0 && type.Assembly == typeof(EngineObject).Assembly) return value;
        var isList = type.IsGenericType && type.GetGenericTypeDefinition() == typeof(List<>);
        if (!isList && (fields.Length == 0 || value is Delegate))
            throw new NotSupportedException($"unsupported serialized field type {type}");
        object clone;
        try { clone = SerializableInstance.Create(type); }
        catch (MissingMethodException error) { throw new NotSupportedException($"cannot clone serialized field {type}", error); }
        copied.Add(value, clone);
        if (isList)
            foreach (var item in (IList)value) ((IList)clone).Add(CopyField(item, remap, copied));
        else
            CopyFields(value, clone, fields, remap, copied);
        return clone;
    }

    /// <summary>Copies the serialized fields as a serialize and deserialize would: the source prepares its
    /// fields first, and the copy completes itself once they are set.</summary>
    private static void CopyFields(object source, object clone, FieldInfo[] fields, Dictionary<object, object> remap, Dictionary<object, object> copied)
    {
        (source as ISerializationCallbackReceiver)?.OnBeforeSerialize();
        foreach (var field in fields) field.SetValue(clone, CopyField(field.GetValue(source), remap, copied));
        (clone as ISerializationCallbackReceiver)?.OnAfterDeserialize();
    }
}
