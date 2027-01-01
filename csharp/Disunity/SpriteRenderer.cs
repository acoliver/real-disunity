using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

/// <summary>A renderer with one sprite and one material. Authored camera lists use the live material
/// and the sprite's texture, with an unlit Sprites/Default pass when the slot is unassigned.
/// Stock 2D presentation uses the built-in lit or unlit identity.</summary>
public sealed class SpriteRenderer : Renderer
{
    private DisunityMeshRenderer _other = Defaults();
    private Material? _material;
    private Vector2 _size;

    /// <summary>A sprite casts no shadow, receives none and uses no probes.</summary>
    private static DisunityMeshRenderer Defaults() => new()
    {
        enabled = 1,
        allow_occlusion_when_dynamic = 1,
        motion_vector_mode = (uint)MotionVectorGenerationMode.Object,
        rendering_layer_mask = 1,
    };

    private unsafe DisunitySprite Read()
    {
        DisunitySprite value;
        DisunityHost.ThrowIfError(NativeBindings.disunity_sprite_read(DisunityHost.WorldHandle, Handle, &value));
        return value;
    }
    private unsafe void Write(DisunitySprite value) => DisunityHost.ThrowIfError(
        NativeBindings.disunity_sprite_write(DisunityHost.WorldHandle, Handle, &value));

    internal override DisunityMeshRenderer ReadSettings()
    {
        var sprite = Read();
        var settings = _other;
        settings.enabled = sprite.enabled;
        settings.rendering_layer_mask = sprite.rendering_layer_mask;
        settings.force_rendering_off = sprite.force_rendering_off;
        settings.sorting_layer = sprite.sorting_layer;
        settings.sorting_order = sprite.sorting_order;
        return settings;
    }

    internal override void WriteSettings(DisunityMeshRenderer value)
    {
        var sprite = Read();
        sprite.enabled = value.enabled;
        sprite.rendering_layer_mask = value.rendering_layer_mask;
        sprite.force_rendering_off = value.force_rendering_off;
        sprite.sorting_layer = value.sorting_layer;
        sprite.sorting_order = value.sorting_order;
        Write(sprite);
        if (ShadowMode != value.shadow_casting_mode) Rendering.ShadowCasterCache.InvalidateSources();
        _other = value;
    }

    internal uint ShadowMode => _other.shadow_casting_mode;

    internal override bool HoldsWorldMaterials => false;

    internal override IReadOnlyList<Material?> ReadShared() => [_material ?? Material.FromNative(Read().lighting)];

    /// <summary>The built-in sprite material the native sprite draws with.</summary>
    internal BuiltinSpriteMaterial NativeMaterial => (BuiltinSpriteMaterial)Read().lighting;

    internal override void WriteShared(IReadOnlyList<Material?> materials)
    {
        if (materials.Count != 1) throw new NotSupportedException("a SpriteRenderer has exactly one material");
        ArgumentNullException.ThrowIfNull(materials[0]);
        var sprite = Read();
        sprite.lighting = (uint)materials[0]!.NativeSpriteIdentity;
        sprite.material = materials[0]!.WorldLink.Id;
        Write(sprite);
        _material = materials[0];
    }

    internal override void CopyManagedState(NativeComponent source, Func<Object, Object> remap)
    {
        base.CopyManagedState(source, remap);
        var sprite = (SpriteRenderer)source;
        _other = sprite._other;
        _material = sprite._material;
        _size = sprite._size;
    }

    public Sprite? sprite
    {
        get { var value = Read(); return value.present == 0 ? null : DisunityHost.ResolveSprite(value); }
        set
        {
            var current = Read();
            var content = value?.DescriptionForRenderer() ?? default;
            current.present = value == null ? 0u : 1u;
            current.identity = content.identity;
            current.texture = content.texture; current.width = content.width; current.height = content.height;
            current.x = content.x; current.y = content.y; current.w = content.w; current.h = content.h;
            current.pivot_x = content.pivot_x; current.pivot_y = content.pivot_y; current.pixels_per_unit = content.pixels_per_unit;
            current.placement = content.placement;
            current.original_width = content.original_width; current.original_height = content.original_height;
            current.trim_x = content.trim_x; current.trim_y = content.trim_y;
            Write(current);
            Rendering.ShadowCasterCache.Invalidate();
        }
    }
    public Color color { get { var v = Read(); return new(v.r, v.g, v.b, v.a); } set { var v = Read(); v.r = value.r; v.g = value.g; v.b = value.b; v.a = value.a; Write(v); } }
    public bool flipX { get => Read().flip_x == 1; set { var v = Read(); v.flip_x = value ? 1u : 0u; Write(v); Rendering.ShadowCasterCache.Invalidate(); } }
    public bool flipY { get => Read().flip_y == 1; set { var v = Read(); v.flip_y = value ? 1u : 0u; Write(v); Rendering.ShadowCasterCache.Invalidate(); } }
    /// <summary>Authored camera lists draw Simple sprites. Stock 2D draws every mode as Simple.</summary>
    public SpriteDrawMode drawMode { get => (SpriteDrawMode)Read().draw_mode; set { var v = Read(); v.draw_mode = (uint)value; Write(v); } }

    /// <summary>The size a sliced or tiled sprite is drawn at. Stored and read back; it starts at zero and nothing reads it yet.</summary>
    public Vector2 size { get => _size; set => _size = value; }
    public int sortingLayer { get => sortingLayerID; set => sortingLayerID = value; }
    public override unsafe Bounds bounds
    {
        get
        {
            DisunityBounds v;
            DisunityHost.ThrowIfError(NativeBindings.disunity_sprite_bounds(DisunityHost.WorldHandle, Handle, &v));
            return new(new((v.min_x + v.max_x) / 2, (v.min_y + v.max_y) / 2, (v.min_z + v.max_z) / 2),
                new(v.max_x - v.min_x, v.max_y - v.min_y, v.max_z - v.min_z));
        }
    }
}
