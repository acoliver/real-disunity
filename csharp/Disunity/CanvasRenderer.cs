using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

/// <summary>
/// A native component that holds what a UI element submits to be drawn: a color, an alpha, a mesh, a main and
/// an alpha texture, materials, pop materials and a clip rectangle. Every setting is read from and written to
/// the component in the native world, so a clone from <c>Instantiate</c> has its own. A mesh, texture or
/// material is stored by instance id and found again while the object is alive, so a getter returns the object
/// that was set and returns null once it is destroyed or collected. The quads of a mesh are drawn: <see cref="SetMesh"/> sends the first sub-mesh to the native world. Depth follows the canvas hierarchy used for UI drawing.
/// The material count is 0 through <see cref="MaxMaterials"/>; a larger count throws. The native side rejects a
/// NaN alpha with a <see cref="DisunityException"/> and keeps any other alpha as given. The engine does not
/// raise <see cref="onRequestRebuild"/>. A <c>RequireComponent</c> attribute naming this type makes
/// <c>AddComponent</c> add the renderer first; scene loading adds it only when the plan lists it.
/// </summary>
public sealed partial class CanvasRenderer : NativeComponent
{
    /// <summary>How many materials, and how many pop materials, one renderer holds.</summary>
    public const int MaxMaterials = 8;

    public delegate void OnRequestRebuild();

    private static OnRequestRebuild? s_requestRebuild;

    /// <summary>Subscribers are kept and never called: the engine has no canvas that asks for a rebuild.</summary>
    public static event OnRequestRebuild onRequestRebuild
    {
        add => s_requestRebuild = (OnRequestRebuild?)Delegate.Combine(s_requestRebuild, value);
        remove => s_requestRebuild = (OnRequestRebuild?)Delegate.Remove(s_requestRebuild, value);
    }

    private PresentationCache<DisunityCanvasRenderer> _readObservation;

    private unsafe DisunityCanvasRenderer Read()
    {
        var stamp = PresentationReadCache.Current(gameObject, PresentationReadRevision.CanvasRenderer, hierarchyActivity: true);
        if (_readObservation.TryRead(stamp, out var value, Handle)) return value;
        PresentationReadInstrumentation.Record(PresentationReadKind.CanvasRenderer);
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_read(DisunityHost.WorldHandle, Handle, &value));
        return _readObservation.Store(stamp, value, Handle);
    }
    private unsafe void Write(DisunityCanvasRenderer value) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_write(DisunityHost.WorldHandle, Handle, &value));
    private void Update(Func<DisunityCanvasRenderer, DisunityCanvasRenderer> change) => Write(change(Read()));

    public void SetColor(Color color) => Update(r => { r.r = color.r; r.g = color.g; r.b = color.b; r.a = color.a; return r; });
    public Color GetColor() { var r = Read(); return new Color(r.r, r.g, r.b, r.a); }

    /// <summary>Kept apart from the color's alpha. A NaN alpha throws.</summary>
    public void SetAlpha(float alpha) => Update(r => { r.alpha = alpha; return r; });
    public float GetAlpha() => Read().alpha;

    /// <summary>The alpha this element is drawn with: its own alpha times the alpha of each enabled
    /// <see cref="CanvasGroup"/> on its object and above, stopping after a group that ignores its parents.</summary>
    public unsafe float GetInheritedAlpha()
    {
        float alpha;
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_inherited_alpha(DisunityHost.WorldHandle, Handle, &alpha));
        return alpha;
    }

    /// <summary>Whether this renderer's geometry is skipped.</summary>
    public bool cull { get => Read().cull == 1; set => Update(r => { r.cull = value ? 1u : 0u; return r; }); }
    public bool cullTransparentMesh { get => Read().cull_transparent_mesh == 1; set => Update(r => { r.cull_transparent_mesh = value ? 1u : 0u; return r; }); }
    public bool hasPopInstruction { get => Read().has_pop_instruction == 1; set => Update(r => { r.has_pop_instruction = value ? 1u : 0u; return r; }); }

    /// <summary>Always false: the engine does not track movement of UI elements.</summary>
    public bool hasMoved => false;

    /// <summary>Painter depth in the root canvas, or -1 without an active laid-out canvas.</summary>
    public int absoluteDepth => Depths().absolute;

    /// <summary>Painter depth relative to the nearest canvas, or -1 without an active laid-out canvas.</summary>
    public int relativeDepth => Depths().relative;

    private PresentationCache<(int absolute, int relative)> _depthObservation;

    private unsafe (int absolute, int relative) Depths()
    {
        var handle = Handle;
        var stamp = PresentationReadCache.CanvasDepths(gameObject);
        if (_depthObservation.TryRead(stamp, out var value, handle)) return value;
        int absolute, relative;
        PresentationReadInstrumentation.Record(PresentationReadKind.CanvasDepths);
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_depths(DisunityHost.WorldHandle, handle, &absolute, &relative));
        return _depthObservation.Store(stamp, (absolute, relative), handle);
    }

    public bool hasRectClipping => Read().has_rect_clipping == 1;
    public void EnableRectClipping(Rect rect) => Update(r =>
    {
        r.has_rect_clipping = 1; r.clip_x = rect.x; r.clip_y = rect.y; r.clip_width = rect.width; r.clip_height = rect.height;
        return r;
    });
    public void DisableRectClipping() => Update(r =>
    {
        r.has_rect_clipping = 0; r.clip_x = 0f; r.clip_y = 0f; r.clip_width = 0f; r.clip_height = 0f;
        return r;
    });
    public Vector2 clippingSoftness
    {
        get { var r = Read(); return new Vector2(r.softness_x, r.softness_y); }
        set => Update(r => { r.softness_x = value.x; r.softness_y = value.y; return r; });
    }

    /// <summary>Clears the mesh and the geometry drawn from it. The materials, both textures, the secondary textures
    /// and the color stay (the engine's choice): a graphic that clears its renderer and then sends a new mesh, as
    /// text does when its content changes, draws with the texture it set before.</summary>
    public void Clear() => SetMesh(null);

    /// <summary>Sets the mesh; null clears it. The mesh is found again by <see cref="GetMesh"/> while it is alive.</summary>
    public void SetMesh(Mesh? mesh)
    {
        var id = IdOf(mesh, nameof(mesh));
        Update(r => { r.mesh = id; return r; });
        SendGeometry(mesh);
    }
    public Mesh? GetMesh() => Find<Mesh>(Read().mesh);

    /// <summary>Sets the main texture. A <see cref="Texture2D"/> with pixels is also what the quads of the mesh are
    /// drawn with.</summary>
    public void SetTexture(Texture? texture)
    {
        var id = IdOf(texture, nameof(texture));
        Update(r => { r.texture = id; return r; });
        SendTexture(texture, texture);
    }
    public void SetAlphaTexture(Texture? texture)
    {
        var id = IdOf(texture, nameof(texture));
        Update(r => { r.alpha_texture = id; return r; });
    }
    internal Texture? MainTexture => Find<Texture>(Read().texture);
    internal Texture? AlphaTexture => Find<Texture>(Read().alpha_texture);

    internal static ulong IdOf(Object? value, string name)
    {
        if (value is null) return 0;
        if (!value) throw new ArgumentException($"the {name} was destroyed", name);
        return unchecked((ulong)(uint)value.GetInstanceID());
    }

    internal static T? Find<T>(ulong id) where T : Object =>
        id == 0 ? null : ObjectRegistry.Find(unchecked((int)(uint)id)) as T;
}
