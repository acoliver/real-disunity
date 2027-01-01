using Disunity.Hosting;
using Disunity.Native;
using UnityEngine.Rendering;

namespace UnityEngine;

/// <summary>
/// The <see cref="Renderer"/> of a <see cref="ParticleSystem"/>. The native component holds the common renderer
/// settings; the particle settings are stored on the managed component and read back as written. Live particles are
/// drawn as billboards facing the selected camera. Defaults are billboards facing the view, a maximum particle size
/// of 0.5 and no minimum.
/// </summary>
public sealed class ParticleSystemRenderer : Renderer
{
    private readonly ParticleSettings _settings = new();
    private Mesh? _drawnMesh;
    private Mesh? _mesh;

    internal Mesh? DrawnMesh => _drawnMesh is { } mesh && mesh ? mesh : null;

    internal Mesh? ReusableMesh => _mesh is { } mesh && mesh ? mesh : null;

    internal Mesh GetOrCreateMesh(ParticleSystem owner)
    {
        if (ReusableMesh is { } mesh) return mesh;
        mesh = new Mesh { name = "Particle billboards", indexFormat = IndexFormat.UInt32 };
        mesh.SetLifetimeOwner(owner);
        _mesh = mesh;
        return mesh;
    }

    internal override Mesh? BoundsMesh => DrawnMesh;

    private ModuleStore Store => new(_settings, "renderer");

    private unsafe DisunityMeshRenderer Read()
    {
        DisunityMeshRenderer value;
        DisunityHost.ThrowIfError(NativeBindings.disunity_mesh_renderer_read(DisunityHost.WorldHandle, Handle, &value));
        return value;
    }

    internal override DisunityMeshRenderer ReadSettings() => Read();

    internal override unsafe void WriteSettings(DisunityMeshRenderer value) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_mesh_renderer_write(DisunityHost.WorldHandle, Handle, &value));

    public ParticleSystemRenderMode renderMode { get => Store.Get(ParticleSystemRenderMode.Billboard); set => Store.Set(value); }
    public Mesh? mesh { get => Store.Get<Mesh?>(null); set => Store.Set(value); }
    public float minParticleSize { get => Store.Get(0f); set => Store.Set(value); }
    public float maxParticleSize { get => Store.Get(0.5f); set => Store.Set(value); }
    public float sortingFudge
    {
        get => Read().sorting_fudge;
        set
        {
            var settings = Read();
            settings.sorting_fudge = value;
            WriteSettings(settings);
        }
    }
    public ParticleSystemRenderSpace alignment { get => Store.Get(ParticleSystemRenderSpace.View); set => Store.Set(value); }
    public ParticleSystemSortMode sortMode { get => Store.Get(ParticleSystemSortMode.None); set => Store.Set(value); }
    public Material? trailMaterial { get => Store.Get<Material?>(null); set => Store.Set(value); }
    public float velocityScale { get => Store.Get(0f); set => Store.Set(value); }
    public float lengthScale { get => Store.Get(2f); set => Store.Set(value); }
    public float cameraVelocityScale { get => Store.Get(0f); set => Store.Set(value); }
    public Vector3 pivot { get => Store.Get(Vector3.zero); set => Store.Set(value); }
    public bool allowRoll { get => Store.Get(true); set => Store.Set(value); }
    /// <summary>The mesh slots of mesh render mode, empty slots included, in the order of <see cref="meshWeights"/>.
    /// The first is <see cref="mesh"/> on load.</summary>
    internal Mesh?[] meshes { get => Store.Get<Mesh?[]>([]); set => Store.Set(value ?? []); }

    internal float[] meshWeights { get => Store.Get<float[]>([]); set => Store.Set(value ?? []); }

    /// <summary>Authored stream codes, kept in order; their meanings are not established here.</summary>
    internal byte[] vertexStreams { get => Store.Get<byte[]>([]); set => Store.Set(value ?? []); }

    internal static void BuildFrame()
    {
        var cameras = Camera.RenderOrder();
        foreach (var system in DisunityHost.NativeComponentsOf<ParticleSystem>())
        {
            var renderer = system.GetComponent<ParticleSystemRenderer>();
            if (renderer is null) continue;
            var camera = Camera.main;
            var layer = 1 << system.gameObject.layer;
            if (camera is null || (camera.cullingMask & layer) == 0)
                camera = cameras.FirstOrDefault(candidate => (candidate.cullingMask & layer) != 0);
            renderer.BuildSystemFrame(system, camera);
            if (renderer.DrawnMesh is null || camera is null) continue;
            if (cameras.Any(candidate => candidate != camera && (candidate.cullingMask & layer) != 0
                && (candidate.transform.position != camera.transform.position || candidate.transform.rotation != camera.transform.rotation)))
                system.WarnSecondCamera();
        }
    }

    private void BuildSystemFrame(ParticleSystem system, Camera? camera)
    {
        if (!enabled || forceRenderingOff || !gameObject.activeInHierarchy || renderMode == ParticleSystemRenderMode.None)
        {
            SetDrawnMesh(null);
            return;
        }
        ParticleBillboards.Build(system, this, camera);
    }

    internal unsafe void SetDrawnMesh(Mesh? mesh)
    {
        if (ReferenceEquals(_drawnMesh, mesh)) return;
        _drawnMesh = mesh;
        var drawn = mesh is { } value && value ? value.RendererIdentity : 0UL;
        DisunityHost.ThrowIfError(NativeBindings.disunity_skinned_renderer_write(DisunityHost.WorldHandle, Handle, drawn, 0, null));
        ShadowCasterCache.InvalidateSources();
    }

    internal override void CopyManagedState(NativeComponent source, Func<Object, Object> remap)
    {
        base.CopyManagedState(source, remap);
        _settings.CopyFrom(((ParticleSystemRenderer)source)._settings, remap);
        _drawnMesh = null;
    }
}
