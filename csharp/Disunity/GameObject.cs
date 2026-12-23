using System.Collections;
using System.Diagnostics.CodeAnalysis;
using System.Reflection;
using System.Runtime.InteropServices;
using Disunity.Hosting;
using Disunity.Native;
using UnityEngine.SceneManagement;

namespace UnityEngine;

/// <summary>
/// A scene object owned by the native store. The C# object is a handle plus a
/// cache; the native side is authoritative and a destroyed handle makes every
/// member access throw <see cref="ObjectDisposedException"/>.
/// </summary>
public sealed class GameObject : Object, IDisposable
{
    internal PresentationCache<ulong> ParentObservation;
    // The Canvas on this object and the Canvas kind version it was found under (see Canvas.rootCanvas).
    internal Canvas? OwnCanvas;
    internal long CanvasStamp = -1;
    internal PresentationCache<ulong[]> ChildrenObservation;
    internal PresentationCache<uint> FlagsObservation;
    internal PresentationCache<DisunityTransform> LocalObservation;
    private nint _retirementStripe;
    private readonly ulong _handle;
    private ulong _aliveAtEpoch;
    private bool _destroyed;
    private readonly ulong _world = DisunityHost.WorldHandle;

    internal GameObject(ulong handle)
    {
        _handle = handle;
        Transform = new Transform(this);
    }

    /// <summary>Orders this object among its siblings; larger keys come later.</summary>
    internal long SiblingKey { get; set; } = DisunityHost.NextSiblingKey();

    internal ulong RawHandle => _handle;

    internal nint RetirementStripe
    {
        get { ThrowIfDestroyed(); return Volatile.Read(ref _retirementStripe); }
    }

    internal ulong NativeHandle
    {
        get
        {
            ThrowIfDestroyed();
            return _handle;
        }
    }

    internal override GameObject Owner => this;
    internal override bool Destroyed => IsDestroyed;
    internal override string ReadName() => DisunityHost.ObjectText(this, 0);
    internal override void WriteName(string value) => DisunityHost.ObjectText(this, 0, value);

    /// <summary>Set by DontDestroyOnLoad. The engine runs one scene, so nothing reads it yet.</summary>
    internal bool PersistsAcrossLoads { get; set; }
    public Transform Transform { get; internal set; }
    public Transform transform => Transform;
    public T? GetComponent<T>() where T : class => (T?)(object?)ComponentQueries.First(this, typeof(T));
    /// <summary>Adds a <typeparamref name="T"/>, which may have a non-public constructor as UI components do.</summary>
    public T AddComponent<T>() where T : Component => (T)AddComponent(typeof(T));

    public string tag { get => DisunityHost.ObjectText(this, 1); set => DisunityHost.ObjectText(this, 1, value); }
    public unsafe int layer
    {
        get
        {
            uint value;
            DisunityHost.ThrowIfError(NativeBindings.disunity_object_layer_read(DisunityHost.WorldHandle, NativeHandle, &value));
            return (int)value;
        }
        set
        {
            if (value is < 0 or > 31) throw new ArgumentException("A layer is 0 to 31", nameof(value));
            DisunityHost.ThrowIfError(NativeBindings.disunity_object_layer_write(DisunityHost.WorldHandle, NativeHandle, (uint)value));
            UnityEngine.Rendering.ShadowCasterCache.InvalidateForRendererSubtree(this);
        }
    }
    public bool activeSelf => (DisunityHost.ObjectFlags(this) & 1) != 0;
    public bool activeInHierarchy => (DisunityHost.ObjectFlags(this) & 2) != 0;
    public bool CompareTag(string value) => DisunityHost.ObjectTextEquals(this, 1, value);
    public static GameObject? FindGameObjectWithTag(string tag) => DisunityHost.ActiveObjects().FirstOrDefault(value => value.tag == tag);

#if DEBUG
    [ThreadStatic] internal static Action? OnNativeAliveQuery;
#endif

    internal unsafe bool IsDestroyed
    {
        get
        {
            if (_destroyed) return true;
            if (_world != DisunityHost.WorldHandle) return _destroyed = true;
            var stripe = (ulong*)Volatile.Read(ref _retirementStripe);
            if (stripe != null && Volatile.Read(ref _aliveAtEpoch) == Volatile.Read(ref *stripe)) return false;
            ulong* address;
            ulong epoch;
#if DEBUG
            OnNativeAliveQuery?.Invoke();
#endif
            DisunityHost.ThrowIfError(NativeBindings.disunity_object_alive(_world, _handle, &address, &epoch));
            if (address == null) return _destroyed = true;
            Volatile.Write(ref _aliveAtEpoch, epoch);
            Volatile.Write(ref _retirementStripe, (nint)address);
            return false;
        }
    }

    public void Destroy()
    {
        if (IsDestroyed)
        {
            return;
        }
        DisunityHost.EnsureLoaded();
        Disunity.Hosting.ChildDestroyMessages.Destroying(this);
        var result = NativeBindings.disunity_gameobject_destroy(DisunityHost.WorldHandle, _handle);
        DisunityHost.ThrowIfError(result);
    }

    public unsafe void SetActive(bool value)
    {
        DisunityAdvance work;
        DisunityHost.ThrowIfError(NativeBindings.disunity_gameobject_set_active(DisunityHost.WorldHandle, NativeHandle, value ? 1u : 0u, &work));
        UnityEngine.Rendering.ShadowCasterCache.InvalidateForRendererSubtree(this);
        ParticleSystem.ActivationChanged(this);
        DisunityHost.Drain(work);
    }

    public void Dispose() => Destroy();

    internal bool IsMarkedDestroyed => _destroyed;

    internal void MarkDestroyed() => _destroyed = true;

    internal void ThrowIfDestroyed()
    {
        if (IsDestroyed)
        {
            throw new ObjectDisposedException(nameof(GameObject));
        }
    }


    /// <summary>Creates an active GameObject named "New Game Object" in the loaded world.</summary>
    public GameObject() : this("New Game Object") { }

    public GameObject(string name) : this(DisunityHost.CreateNativeObject())
    {
        DisunityHost.Track(this);
        this.name = name;
    }

    public GameObject(string name, params Type[] components) : this(name)
    {
        ArgumentNullException.ThrowIfNull(components);
        foreach (var component in components) AddComponent(component);
    }

    public GameObject gameObject => this;

    /// <summary>Stored: the engine has no static batching or lightmaps.</summary>
    public bool isStatic { get; set; }

    /// <summary>
    /// Whether the object is a scene object of the loaded scene; a prefab template of the plan belongs to none.
    /// </summary>
    public Scene scene => DisunityHost.SceneOf(this);

    /// <summary>Bit 0, the mask Unity gives the default scene, for every object in the loaded scene.</summary>
    public ulong sceneCullingMask => scene.IsValid() ? 1UL : 0UL;

    /// <summary>
    /// The active object with <paramref name="name"/>, or null. A name with '/' is a path of names from a root object.
    /// When several match, the first one created wins.
    /// </summary>
    public static GameObject? Find(string name)
    {
        ArgumentNullException.ThrowIfNull(name);
        if (!name.Contains('/')) return DisunityHost.ActiveObjects().FirstOrDefault(value => value.name == name);
        var path = name.Split('/', 2);
        var root = DisunityHost.ChildrenOf(0).FirstOrDefault(value => value.name == path[0] && value.activeInHierarchy);
        var found = path[1] == "" ? root : root?.transform.Find(path[1])?.gameObject;
        return found is { activeInHierarchy: true } ? found : null;
    }

    public static GameObject? FindWithTag(string tag) => FindGameObjectWithTag(tag);

    public static GameObject[] FindGameObjectsWithTag(string tag) => DisunityHost.ActiveObjects().Where(value => value.tag == tag).ToArray();

    /// <summary>Makes an object named after the primitive with a <see cref="MeshFilter"/> naming the shared mesh of that shape and a
    /// <see cref="MeshRenderer"/> with no material, since the engine has no default one. The engine cannot attach 3D colliders yet
    /// (see <see cref="UnsupportedComponents"/>), so the object gets none.</summary>
    public static GameObject CreatePrimitive(PrimitiveType type)
    {
        var mesh = PrimitiveMeshes.Of(type);
        var primitive = new GameObject(type.ToString(), typeof(MeshFilter), typeof(MeshRenderer));
        primitive.GetComponent<MeshFilter>()!.sharedMesh = mesh;
        return primitive;
    }


    public Component? GetComponent(Type type) => ComponentQueries.First(this, type);

    public bool TryGetComponent<T>([MaybeNullWhen(false)] out T component)
    {
        component = (T?)(object?)ComponentQueries.First(this, typeof(T));
        return component is not null;
    }

    public bool TryGetComponent(Type type, [MaybeNullWhen(false)] out Component component)
    {
        component = ComponentQueries.First(this, type);
        return component is not null;
    }

    public Component AddComponent(Type componentType)
    {
        ArgumentNullException.ThrowIfNull(componentType);
        if (!typeof(Component).IsAssignableFrom(componentType) || componentType.IsAbstract)
            throw new ArgumentException($"{componentType} is not a Component class that can be added", nameof(componentType));
        RequiredComponents.Satisfy(this, componentType);
        return AttachNew(componentType);
    }

    /// <summary>Creates and attaches a <paramref name="componentType"/> without applying its requirements.</summary>
    internal Component AttachNew(Type componentType) =>
        DisunityHost.AttachComponent(this, (Component)Activator.CreateInstance(componentType, nonPublic: true)!);

    public Component[] GetComponents(Type type) => ComponentQueries.All<Component>(this, type);
    public T[] GetComponents<T>() => ComponentQueries.All<T>(this, typeof(T));
    public void GetComponents(Type type, List<Component> results) => ComponentQueries.Fill(this, type, results);
    public void GetComponents<T>(List<T> results) => ComponentQueries.Fill(this, typeof(T), results);

    public Component? GetComponentInChildren(Type type) => GetComponentInChildren(type, false);
    public Component? GetComponentInChildren(Type type, bool includeInactive) => FirstFound(type, includeInactive, children: true);
    public T? GetComponentInChildren<T>() => GetComponentInChildren<T>(false);
    public T? GetComponentInChildren<T>(bool includeInactive) => (T?)(object?)GetComponentInChildren(typeof(T), includeInactive);

    public Component? GetComponentInParent(Type type) => GetComponentInParent(type, false);
    public Component? GetComponentInParent(Type type, bool includeInactive) => FirstFound(type, includeInactive, children: false);

    // One reused list per thread for the single-result searches; nothing the walks call runs game code.
    [ThreadStatic] private static List<Component>? _firstFound;

    private Component? FirstFound(Type type, bool includeInactive, bool children)
    {
        var found = _firstFound ??= new List<Component>(1);
        if (children) ComponentQueries.FillInChildren(this, type, includeInactive, found, firstOnly: true);
        else ComponentQueries.FillInParents(this, type, includeInactive, found, firstOnly: true);
        var first = found.Count > 0 ? found[0] : null;
        found.Clear();
        return first;
    }
    public T? GetComponentInParent<T>() => GetComponentInParent<T>(false);
    public T? GetComponentInParent<T>(bool includeInactive) => (T?)(object?)GetComponentInParent(typeof(T), includeInactive);

    public Component[] GetComponentsInChildren(Type type) => GetComponentsInChildren(type, false);
    public Component[] GetComponentsInChildren(Type type, bool includeInactive) => ComponentQueries.InChildren(this, type, includeInactive).ToArray();
    public T[] GetComponentsInChildren<T>() => GetComponentsInChildren<T>(false);
    public T[] GetComponentsInChildren<T>(bool includeInactive) => ComponentQueries.InChildren(this, typeof(T), includeInactive).Cast<T>().ToArray();
    public void GetComponentsInChildren<T>(List<T> results) => GetComponentsInChildren(false, results);
    public void GetComponentsInChildren<T>(bool includeInactive, List<T> results) =>
        ComponentQueries.FillInChildren(this, typeof(T), includeInactive, results, firstOnly: false);

    public Component[] GetComponentsInParent(Type type) => GetComponentsInParent(type, false);
    public Component[] GetComponentsInParent(Type type, bool includeInactive) => ComponentQueries.InParents(this, type, includeInactive).ToArray();
    public T[] GetComponentsInParent<T>() => GetComponentsInParent<T>(false);
    public T[] GetComponentsInParent<T>(bool includeInactive) => ComponentQueries.InParents(this, typeof(T), includeInactive).Cast<T>().ToArray();
    public void GetComponentsInParent<T>(bool includeInactive, List<T> results) =>
        ComponentQueries.FillInParents(this, typeof(T), includeInactive, results, firstOnly: false);


    private const BindingFlags AnyInstance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

    public void SendMessage(string methodName) => SendMessage(methodName, null, SendMessageOptions.RequireReceiver);
    public void SendMessage(string methodName, object? value) => SendMessage(methodName, value, SendMessageOptions.RequireReceiver);
    public void SendMessage(string methodName, SendMessageOptions options) => SendMessage(methodName, null, options);

    /// <summary>
    /// Calls <paramref name="methodName"/> on each MonoBehaviour of this object, public or not and inherited or not,
    /// that has a method of that name taking nothing or one parameter <paramref name="value"/> fits. An inactive object receives
    /// nothing. With RequireReceiver and no receiver an error is logged. An exception a receiver throws is logged and does not stop the others.
    /// </summary>
    public void SendMessage(string methodName, object? value, SendMessageOptions options)
    {
        ArgumentNullException.ThrowIfNull(methodName);
        var received = false;
        if (activeInHierarchy)
            foreach (var script in DisunityHost.Components(this).OfType<MonoBehaviour>().ToArray())
                received |= Deliver(script, methodName, value);
        if (!received && options == SendMessageOptions.RequireReceiver)
            Debug.LogError($"SendMessage {methodName} has no receiver!", this);
    }

    private static bool Deliver(MonoBehaviour script, string methodName, object? value)
    {
        var method = Receiver(script.GetType(), methodName, value);
        if (method is null) return false;
        try
        {
            var result = method.Invoke(script, method.GetParameters().Length == 0 ? null : [value]);
            if (result is IEnumerator routine) script.StartCoroutine(routine);
        }
        catch (TargetInvocationException error) when (error.InnerException is not null)
        {
            Debug.LogException(error.InnerException, script);
        }
        return true;
    }

    private static MethodInfo? Receiver(Type type, string methodName, object? value)
    {
        for (var current = type; current is not null; current = current.BaseType)
            foreach (var method in current.GetMethods(AnyInstance | BindingFlags.DeclaredOnly).Where(m => m.Name == methodName && !m.IsGenericMethodDefinition))
            {
                var parameters = method.GetParameters();
                if (parameters.Length == 0) return method;
                if (parameters.Length == 1 && Accepts(parameters[0].ParameterType, value)) return method;
            }
        return null;
    }

    private static bool Accepts(Type parameter, object? value) =>
        value is null ? !parameter.IsValueType || Nullable.GetUnderlyingType(parameter) is not null : parameter.IsInstanceOfType(value);
}

/// <summary>Position and Y rotation, applied through the native command buffer.</summary>
public partial class Transform : Component, System.Collections.IEnumerable
{

    internal Transform(GameObject owner) { gameObject = owner; }
    protected Transform() { }

    private PresentationCache<Vector3> _positionObservation;

    private unsafe DisunityObjectState Read()
    {
        DisunityObjectState state;
        PresentationReadInstrumentation.Record(PresentationReadKind.ObjectState);
        DisunityHost.ThrowIfError(NativeBindings.disunity_gameobject_read(DisunityHost.WorldHandle, gameObject.NativeHandle, &state));
        return state;
    }

#if DEBUG
    [ThreadStatic] internal static Action? OnNativeParentQuery;
#endif

    public unsafe Transform? parent
    {
        get
        {
            var handle = DisunityHost.ParentHandle(gameObject);
            return handle == 0 ? null : DisunityHost.ResolveObject(handle).transform;
        }
        set => SetParent(value);
    }

    public Vector3 position
    {
        get
        {
            gameObject.ThrowIfDestroyed();
            if (this is RectTransform { parent: RectTransform }) return localToWorldMatrix.MultiplyPoint3x4(Vector3.zero);
            var stamp = PresentationReadCache.Current(gameObject, PresentationReadRevision.Extent);
            if (_positionObservation.TryRead(stamp, out var position)) return position;
            var state = Read();
            return _positionObservation.Store(stamp, new Vector3(state.x, state.y, state.z));
        }
        set
        {
            gameObject.ThrowIfDestroyed();
            if (this is RectTransform { parent: RectTransform parent })
            {
                localPosition = parent.worldToLocalMatrix.MultiplyPoint3x4(value);
                return;
            }
            unsafe { DisunityHost.ThrowIfError(NativeBindings.disunity_transform_set_position(DisunityHost.WorldHandle, gameObject.NativeHandle, value.x, value.y, value.z)); }
            MarkChanged();
        }
    }

    public float rotationY
    {
        get
        {
            gameObject.ThrowIfDestroyed();
            return Read().rotation_y_radians;
        }
        set
        {
            gameObject.ThrowIfDestroyed();
            unsafe { DisunityHost.ThrowIfError(NativeBindings.disunity_transform_set_rotation_y(DisunityHost.WorldHandle, gameObject.NativeHandle, value)); }
            MarkChanged();
        }
    }

    /// <summary>Material slot index used by the terrain-palette renderer.</summary>
    public int materialSlot
    {
        get
        {
            gameObject.ThrowIfDestroyed();
            return checked((int)Read().material_slot);
        }
        set
        {
            gameObject.ThrowIfDestroyed();
            DisunityHost.Enqueue(new NativeCommand(
                gameObject.NativeHandle,
                NativeCommandKind.SetMaterialSlot,
                value,
                0.0f,
                0.0f));
        }
    }
}
