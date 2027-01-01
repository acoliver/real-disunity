using Disunity.Native;
using UnityEngine;

namespace Disunity.Hosting;

public static partial class DisunityHost
{
    // The original world scan visited owners in creation order and cameras on an owner in attachment order.
    private static readonly ComponentTable<Component> NativeComponents = new(
        value => value is Camera,
        (a, b) => b.gameObject.GetInstanceID().CompareTo(a.gameObject.GetInstanceID()));

    internal static IReadOnlyList<Component> Cameras => NativeComponents.Roster;

    internal static IReadOnlyList<Component> ComponentsOf(GameObject owner) => NativeComponents.Of(owner);

    /// <summary>The live native components that are a <typeparamref name="TKind"/>, in the order they were built, found without
    /// visiting the world's other objects. Scripts are not native components, so a script class is not a kind.</summary>
    internal static IEnumerable<TKind> NativeComponentsOf<TKind>() where TKind : Component =>
        NativeComponents.OfKind<TKind>().Where(value => !value.gameObject.IsDestroyed && value.Life < ComponentLife.Hidden);

    internal const string RenderObjectMessage = "OnRenderObject";
    internal static IReadOnlyList<MonoBehaviour> RenderObjectReceivers => Scripts.Roster;

    /// <summary>A number that changes whenever a <typeparamref name="TKind"/> joins or leaves the native components.</summary>
    internal static int NativeComponentVersion<TKind>() where TKind : Component => NativeComponents.VersionOfKind<TKind>();

    // A turn creates and destroys many renderers, and each change rebuilds this list, so it is built with one pass and a
    // direct MeshFilter lookup (profile 001573: about 300 of 538 shadow gather samples in RomeTurn42's END YEAR turn).
    internal static DisunityShadowSource[] ShadowSources()
    {
        var renderers = NativeComponents.OfKind<Renderer>();
        var sources = new DisunityShadowSource[renderers.Length];
        var count = 0;
        foreach (var renderer in renderers)
        {
            if (renderer.gameObject.IsMarkedDestroyed || renderer.Life >= ComponentLife.Hidden) continue;
            sources[count++] = ShadowSource(renderer);
        }
        if (count < sources.Length) Array.Resize(ref sources, count);
        return sources;
    }

    // The MeshFilter GetComponent returns: MeshFilter is a sealed native component, so it is the owner's first live
    // native MeshFilter.
    private static ulong MeshFilterOf(GameObject owner)
    {
        var native = ComponentsOf(owner);
        for (var i = 0; i < native.Count; i++)
        {
            if (native[i] is MeshFilter filter && filter.Life < ComponentLife.Hidden) return filter.Handle;
        }
        return 0;
    }

    private static DisunityShadowSource ShadowSource(Renderer renderer)
    {
        var source = new DisunityShadowSource { renderer = renderer.Handle };
        switch (renderer)
        {
            case MeshRenderer:
                source.filter = MeshFilterOf(renderer.gameObject);
                break;
            case SkinnedMeshRenderer skin:
                source.skin_mesh = skin.sharedMesh?.ShadowMeshId ?? 0;
                if (skin.ShadowBoundsOverride is { } bounds)
                {
                    source.has_skin_bounds = 1;
                    (source.center_x, source.center_y, source.center_z) = (bounds.center.x, bounds.center.y, bounds.center.z);
                    (source.extent_x, source.extent_y, source.extent_z) = (bounds.extents.x, bounds.extents.y, bounds.extents.z);
                }
                break;
            case ParticleSystemRenderer particles:
                source.skin_mesh = particles.DrawnMesh?.ShadowMeshId ?? 0;
                break;
            case SpriteRenderer sprite:
                source.sprite_mode = sprite.ShadowMode;
                break;
        }
        return source;
    }

    internal static Camera? ResolveCanvasCamera(ulong handle) => handle == 0 ? null : (Camera)NativeComponents[handle];
    internal static Collider2D ResolveCollider(ulong handle) => (Collider2D)NativeComponents[handle];
    internal static unsafe T AttachComponent<T>(GameObject owner, T value) where T : Component
    {
        UnsupportedComponents.Reject(value);
        if (value is MonoBehaviour script && !NativeBehaviourState.IsNative(value)) return (T)(Component)Attach(owner, script);
        if (value is not (NativeComponent or Light or CanvasGroup or RectTransform or Camera or Canvas or Collider2D or UnityEngine.Tilemaps.Tilemap) && !NativeBehaviourState.IsNative(value)) throw new NotSupportedException($"component {typeof(T)}");
        ulong handle;
        if (NativeBehaviourState.IsNative(value))
        {
            uint kind = value switch { UnityEngine.Rendering.Universal.Light2D => 114, UnityEngine.Rendering.Universal.UniversalAdditionalCameraData => 115, AudioListener => 81, GUILayer => 92, FlareLayer => 124, Animator => 95, Skybox => 45, UnityEngine.Rendering.SortingGroup => 210, _ => throw new NotSupportedException($"component {typeof(T)}") };
            ThrowIfError(NativeBindings.disunity_camera_layer_create(WorldHandle, owner.NativeHandle, kind, &handle));
        }
        else if (value is Camera)
            ThrowIfError(NativeBindings.disunity_camera_create(WorldHandle, owner.NativeHandle, &handle));
        else if (value is Light)
            ThrowIfError(NativeBindings.disunity_light_create(WorldHandle, owner.NativeHandle, &handle));
        else if (value is CanvasGroup)
            ThrowIfError(NativeBindings.disunity_canvas_group_create(WorldHandle, owner.NativeHandle, &handle));
        else if (value is CanvasRenderer)
            ThrowIfError(NativeBindings.disunity_canvas_renderer_create(WorldHandle, owner.NativeHandle, &handle));
        else if (value is ParticleSystem)
            ThrowIfError(NativeBindings.disunity_camera_layer_create(WorldHandle, owner.NativeHandle, 198, &handle));
        else if (value is MeshRenderer or SkinnedMeshRenderer or ParticleSystemRenderer)
            ThrowIfError(NativeBindings.disunity_mesh_renderer_create(WorldHandle, owner.NativeHandle, value switch { SkinnedMeshRenderer => 1u, ParticleSystemRenderer => 2u, _ => 0u }, &handle));
        else if (value is MeshFilter)
            ThrowIfError(NativeBindings.disunity_mesh_filter_create(WorldHandle, owner.NativeHandle, &handle));
        else if (value is SpriteRenderer)
        {
            ThrowIfError(NativeBindings.disunity_sprite_create(WorldHandle, owner.NativeHandle, &handle));
        }
        else if (value is UnityEngine.Tilemaps.Tilemap)
            ThrowIfError(NativeBindings.disunity_tilemap_create(WorldHandle, owner.NativeHandle, &handle));
        else if (value is Canvas || value is RectTransform)
        {
            if (value is RectTransform && owner.transform is RectTransform) throw new InvalidOperationException("object already has a RectTransform");
            ThrowIfError(NativeBindings.disunity_ui_create(WorldHandle, owner.NativeHandle, value is Canvas ? 1u : 0u, 0, &handle));
        }
        else
        {
            uint kind = value switch { Rigidbody2D => 0, BoxCollider2D => 1, CircleCollider2D => 2, UnityEngine.Tilemaps.TilemapCollider2D => 3, _ => throw new NotSupportedException($"component {typeof(T)}") };
            ThrowIfError(NativeBindings.disunity_physics_create(WorldHandle, owner.NativeHandle, kind, &handle));
        }
        value.Handle = handle;
        value.gameObject = owner;
        if (value is ParticleSystem system) system.ObserveAttachment();
        NativeComponents.Add(handle, value);
        if (value is RectTransform rect) owner.Transform = rect;
        AnnounceAttachment(value);
        return value;
    }

    // A Canvas and a CanvasGroup change the canvas state the scripts below an object see, so adding one
    // (including one a RequireComponent adds) sends the message; scripts are attached by Attach instead.
    private static void AnnounceAttachment(Component value)
    {
        switch (value)
        {
            case Canvas canvas: CanvasMessages.Hierarchy(canvas.gameObject); break;
            case CanvasGroup group: CanvasMessages.Group(group); break;
        }
    }

    private static void DispatchContact(MonoBehaviour script, DisunityCallback payload)
    {
        string[] phases = ["Enter2D", "Stay2D", "Exit2D"];
        var self = ResolveCollider(payload.collider);
        var other = ResolveCollider(payload.other);
        object argument = payload.trigger == 1 ? other : new Collision2D(other, self,
            new(payload.point_x, payload.point_y), new(payload.normal_x, payload.normal_y));
        ScriptMessages.Invoke(script, (payload.trigger == 1 ? "OnTrigger" : "OnCollision") + phases[payload.phase], argument);
    }
}
