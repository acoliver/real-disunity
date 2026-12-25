using Disunity.Hosting;
using UnityEngine.Rendering;

namespace UnityEngine;

public enum BuiltinSpriteMaterial : uint { Unlit = 0, Lit = 1 }

/// <summary>
/// A shader and the values set for it, kept in managed memory for reads and followed by a material in the native world:
/// the world's material is what a host draws a mesh renderer, a blit or a camera's offscreen work with. A material
/// has a world material once something needs one (a mesh renderer slot, <see cref="Graphics.Blit(Texture, RenderTexture, Material, int)"/>),
/// is sent whole then, and every later change to its shader, queue, keywords, passes and float, integer, vector, color, matrix
/// and texture properties is sent as it is made. A compute buffer set with <see cref="SetBuffer(string, ComputeBuffer)"/> is bound to the property name in the world's material; array, constant buffer and graphics buffer properties stay in managed memory. The two
/// built-in sprite materials are drawn by the native 2D pipeline; a sprite renderer with any other material draws
/// as the unlit sprite material. A material made from a <see cref="Shader"/>
/// or another material has no shader declarations to consult, so it knows only what was set on it: see
/// <see cref="Material.HasProperty(string)"/>. Unity's convenience members map to fixed names, as it does for
/// a shader without [MainColor] and [MainTexture]: <see cref="color"/> is _Color and <see cref="mainTexture"/>,
/// <see cref="mainTextureOffset"/> and <see cref="mainTextureScale"/> are _MainTex. The sprite materials start
/// with _Color white, as the sprite shaders declare; for any other shader a property never set reads as zero,
/// so <see cref="color"/> reads (0, 0, 0, 0) until it is set. The sprite materials are built in and cannot be
/// destroyed. <c>new Material(Material.SpriteLit)</c> is a copy that keeps the native sprite identity but is not
/// the one the native 2D pipeline draws with, so editing the copy does not change what a renderer draws.
/// </summary>
public partial class Material : Object
{
    private static readonly Shader SpriteUnlitShader =
        DisunityHost.DeclareShader("Sprites/Default", BuiltInShaders.SpriteUnlit, _ => { });
    private static readonly Shader SpriteLitShader =
        DisunityHost.DeclareShader("Universal Render Pipeline/2D/Sprite-Lit-Default", BuiltInShaders.SpriteLit, _ => { });
    private static readonly int ColorId = Shader.PropertyToID("_Color");
    private static readonly int MainTexId = Shader.PropertyToID("_MainTex");

    public static Material SpriteUnlit { get; } = new(BuiltinSpriteMaterial.Unlit);
    public static Material SpriteLit { get; } = new(BuiltinSpriteMaterial.Lit);

    private readonly PropertyStore _properties = new();
    private readonly List<string> _keywords = new();
    private readonly Dictionary<string, string> _overrideTags = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, bool> _passEnabled = new();
    private readonly BuiltinSpriteMaterial? _sprite;
    private int _renderQueue = -1;
    private Shader _shader = null!;
    private WorldGraphics.Link _world;

    internal override string? DestroyRefusal =>
        ReferenceEquals(this, SpriteUnlit) || ReferenceEquals(this, SpriteLit)
            ? $"The built-in sprite material '{name}' (Material.SpriteUnlit and Material.SpriteLit) cannot be destroyed: renderers draw with it"
            : null;

    /// <summary>The built-in sprite material this is; only the two sprite materials have one.</summary>
    public BuiltinSpriteMaterial SpriteMaterial =>
        _sprite ?? throw new NotSupportedException("Material.SpriteMaterial is not supported yet for a material other than the built-in sprite materials");

    /// <summary>The built-in sprite material the native 2D pipeline draws this as: itself for a sprite material or a copy
    /// of one, and the unlit sprite material for any other material.</summary>
    internal BuiltinSpriteMaterial NativeSpriteIdentity => _sprite ?? BuiltinSpriteMaterial.Unlit;

    public Material(BuiltinSpriteMaterial material)
    {
        if (material is not (BuiltinSpriteMaterial.Unlit or BuiltinSpriteMaterial.Lit))
            throw new NotSupportedException($"unsupported sprite material {material}");
        _sprite = material;
        shader = material == BuiltinSpriteMaterial.Unlit ? SpriteUnlitShader : SpriteLitShader;
        color = Color.white;
        name = material == BuiltinSpriteMaterial.Unlit ? "Sprites-Default" : "Sprite-Lit-Default";
    }

    public Material(Shader shader)
    {
        ArgumentNullException.ThrowIfNull(shader);
        this.shader = shader;
    }

    public Material(Material source)
    {
        ArgumentNullException.ThrowIfNull(source);
        _sprite = source._sprite;
        CopyStateFrom(source);
        name = source.name;
    }

    [Obsolete("Creating materials from shader source code is no longer supported. Use Shader assets instead.")]
    public Material(string contents) => throw Unsupported("Material(string)");

    [Obsolete("Creating materials from shader source code is no longer supported. Use Shader assets instead.")]
    public static Material Create(string scriptContents) => throw Unsupported(nameof(Create));

    internal static Material FromNative(uint value) => value switch
    {
        0 => SpriteUnlit, 1 => SpriteLit,
        _ => throw new InvalidOperationException($"invalid native sprite material {value}")
    };

    private void CopyStateFrom(Material source)
    {
        var passesBefore = _passEnabled.Keys.ToArray();
        shader = source.shader;
        _properties.CopyFrom(source._properties);
        ReplaceKeywords(source._keywords.ToArray());
        RenderQueueCore = source._renderQueue;
        globalIlluminationFlags = source.globalIlluminationFlags;
        enableInstancing = source.enableInstancing;
        doubleSidedGI = source.doubleSidedGI;
        _overrideTags.Clear();
        foreach (var (tag, value) in source._overrideTags) _overrideTags[tag] = value;
        _passEnabled.Clear();
        foreach (var (pass, enabled) in source._passEnabled) _passEnabled[pass] = enabled;
        if (!_world.IsCurrent) return;
        SendBuffers(_world);
        foreach (var pass in passesBefore.Union(_passEnabled.Keys)) WorldGraphics.WritePass(_world, pass, GetShaderPassEnabled(pass));
    }

    public Shader shader
    {
        get => _shader;
        set
        {
            _shader = value!;
            if (_world.IsCurrent && value is { } own && own) WorldGraphics.WriteMaterialShader(_world, own.WorldLink);
            foreach (var id in _properties.MaterialColors.Keys.ToArray())
                _properties.ChangeMaterialColorSpace(id, value is { } current && current && current.HasHdrColor(id));
        }
    }

    public Color color { get => GetColor(ColorId); set => SetColor(ColorId, value); }
    public Texture? mainTexture { get => GetTexture(MainTexId); set => SetTexture(MainTexId, value!); }
    public Vector2 mainTextureOffset { get => GetTextureOffset(MainTexId); set => SetTextureOffset(MainTexId, value); }
    public Vector2 mainTextureScale { get => GetTextureScale(MainTexId); set => SetTextureScale(MainTexId, value); }

    /// <summary>The queue the material renders in; -1 set on the material means the shader's queue.</summary>
    public int renderQueue
    {
        get => _renderQueue >= 0 ? _renderQueue : shader.renderQueue;
        set => RenderQueueCore = value;
    }

    private int RenderQueueCore
    {
        set
        {
            _renderQueue = value;
            if (_world.IsCurrent) WorldGraphics.WriteRenderQueue(_world, value);
        }
    }

    /// <summary>The queue stored on the material, or -1 when it comes from the shader.</summary>
    public int rawRenderQueue => _renderQueue;

    public MaterialGlobalIlluminationFlags globalIlluminationFlags { get; set; }
    public bool doubleSidedGI { get; set; }
    public bool enableInstancing { get; set; }
    public int passCount => shader.passCount;

    /// <summary>The pass count the shader declares, or null when the material has no shader or the shader declares none.</summary>
    internal int? DeclaredPassCount => shader is { } own && own ? own.DeclaredPassCount : null;

    public string[] shaderKeywords
    {
        get => _keywords.ToArray();
        // Null clears the keywords: URP's post-processing resets its materials that way.
        set => ReplaceKeywords(value ?? []);
    }

    public LocalKeyword[] enabledKeywords
    {
        get => _keywords.Select(keyword => new LocalKeyword(shader, keyword)).ToArray();
        // Null clears the keywords, as for shaderKeywords: URP's final blit pass resets its material that way each frame.
        set => ReplaceKeywords((value ?? []).Select(keyword => keyword.name).ToArray());
    }

    public void EnableKeyword(string keyword) => SetKeyword(keyword, true);

    public void DisableKeyword(string keyword) => SetKeyword(keyword, false);

    public bool IsKeywordEnabled(string keyword)
    {
        ArgumentNullException.ThrowIfNull(keyword);
        return _keywords.Contains(keyword);
    }

    public void EnableKeyword(ref LocalKeyword keyword) => SetKeyword(keyword.name, true);

    public void DisableKeyword(ref LocalKeyword keyword) => SetKeyword(keyword.name, false);

    public void SetKeyword(ref LocalKeyword keyword, bool value) => SetKeyword(keyword.name, value);

    public bool IsKeywordEnabled(ref LocalKeyword keyword) => IsKeywordEnabled(keyword.name);

    private void SetKeyword(string keyword, bool enabled)
    {
        ArgumentNullException.ThrowIfNull(keyword);
        if (enabled && !_keywords.Contains(keyword)) _keywords.Add(keyword);
        else if (!enabled) _keywords.Remove(keyword);
        if (_world.IsCurrent) WorldGraphics.WriteKeyword(WorldGraphics.ScopeMaterial, _world, keyword, enabled);
    }

    /// <summary>Makes exactly <paramref name="keywords"/> the enabled ones, in the world too.</summary>
    private void ReplaceKeywords(IReadOnlyCollection<string> keywords)
    {
        foreach (var keyword in keywords) ArgumentNullException.ThrowIfNull(keyword);
        foreach (var keyword in _keywords.Where(held => !keywords.Contains(held)).ToArray()) SetKeyword(keyword, false);
        foreach (var keyword in keywords) SetKeyword(keyword, true);
    }

    public void SetShaderPassEnabled(string passName, bool enabled)
    {
        ArgumentNullException.ThrowIfNull(passName);
        _passEnabled[passName] = enabled;
        if (_world.IsCurrent) WorldGraphics.WritePass(_world, passName, enabled);
    }

    /// <summary>A pass is enabled until SetShaderPassEnabled turns it off, including a pass the shader does not have.</summary>
    public bool GetShaderPassEnabled(string passName)
    {
        ArgumentNullException.ThrowIfNull(passName);
        return _passEnabled.GetValueOrDefault(passName, true);
    }

    /// <summary>The name of a pass of the shader's first sub-shader, as a player's plan declares it (empty for an unnamed pass).
    /// A pass outside 0 to <see cref="passCount"/> - 1 logs an error naming the material, the pass and the count and returns the
    /// empty string (the engine's choice, as <see cref="SetPass"/> logs). A shader whose pass names are not declared throws
    /// <see cref="NotSupportedException"/>.</summary>
    public string GetPassName(int pass)
    {
        var names = shader.PassNames("Material.GetPassName");
        if (pass >= 0 && pass < names.Count) return names[pass];
        Debug.LogError($"Material.GetPassName: pass {pass} is out of range for material '{name}', whose shader has {names.Count} passes");
        return "";
    }

    /// <summary>The index of the first pass of the shader's first sub-shader whose name equals <paramref name="passName"/>, ignoring
    /// case (the engine's choice), or -1 when none does. A shader whose pass names are not declared throws
    /// <see cref="NotSupportedException"/>.</summary>
    public int FindPass(string passName)
    {
        ArgumentNullException.ThrowIfNull(passName);
        var names = shader.PassNames("Material.FindPass");
        for (var pass = 0; pass < names.Count; pass++)
            if (string.Equals(names[pass], passName, StringComparison.OrdinalIgnoreCase)) return pass;
        return -1;
    }

    /// <summary>An empty value removes the override. Tag names match in any case, as <see cref="GetTag(string, bool, string)"/> reads them.</summary>
    public void SetOverrideTag(string tag, string val)
    {
        ArgumentNullException.ThrowIfNull(tag);
        ArgumentNullException.ThrowIfNull(val);
        if (val.Length == 0) _overrideTags.Remove(tag);
        else _overrideTags[tag] = val;
    }

    /// <summary>The value of <paramref name="tag"/>: the override set on this material, else the tag the shader declares in its
    /// first sub-shader, and with <paramref name="searchFallbacks"/> else the tag of the shader's fallback, and that shader's
    /// fallback in turn, else <paramref name="defaultValue"/>. A shader whose tags are not declared throws
    /// <see cref="NotSupportedException"/> naming this member unless the material overrides the tag, and so does a search of
    /// fallbacks that reaches a fallback the engine does not know. Tag names match in any case, in the material's override tags and in the shader's alike.</summary>
    public string GetTag(string tag, bool searchFallbacks, string defaultValue)
    {
        ArgumentNullException.ThrowIfNull(tag);
        if (_overrideTags.TryGetValue(tag, out var overridden)) return overridden;
        return shader.FindTag(tag, searchFallbacks, "Material.GetTag") ?? defaultValue;
    }

    public string GetTag(string tag, bool searchFallbacks) => GetTag(tag, searchFallbacks, "");

    /// <summary>Makes <paramref name="pass"/> the active pass of the immediate-mode draws that follow and records it in the
    /// native world, making the material's world material on first use as a blit does. A pass outside 0 to <see cref="passCount"/> - 1 logs an error
    /// and returns false (the engine's choice) and leaves the earlier active pass. A shader whose pass count is not declared
    /// throws <see cref="NotSupportedException"/> from <see cref="Shader.passCount"/>. Immediate-mode draws are not supported
    /// yet, so nothing draws with the active pass.</summary>
    public bool SetPass(int pass)
    {
        var count = passCount;
        if (pass < 0 || pass >= count)
        {
            Debug.LogError($"Material.SetPass: pass {pass} is out of range for material '{name}', whose shader has {count} passes");
            return false;
        }
        WorldGraphics.WriteActivePass(WorldLink, (uint)pass);
        return true;
    }

    /// <summary>Copies the shader, every property, the keywords, the render queue and the other settings from <paramref name="mat"/>.</summary>
    public void CopyPropertiesFromMaterial(Material mat)
    {
        ArgumentNullException.ThrowIfNull(mat);
        CopyStateFrom(mat);
    }

    /// <summary>Choosing the properties both shaders declare needs the shaders' declarations.</summary>
    public void CopyMatchingPropertiesFromMaterial(Material mat) => throw Unsupported(nameof(CopyMatchingPropertiesFromMaterial));

    /// <summary>
    /// Sets each float and color or vector property that both materials have to the interpolation of
    /// their values, with <paramref name="t"/> kept between 0 and 1. Properties only one has are left alone.
    /// </summary>
    public void Lerp(Material start, Material end, float t)
    {
        ArgumentNullException.ThrowIfNull(start);
        ArgumentNullException.ThrowIfNull(end);
        t = Mathf.Clamp01(t);
        foreach (var (id, from) in start._properties.Floats)
            if (end._properties.Floats.TryGetValue(id, out var to)) _properties.Floats[id] = Mathf.Lerp(from, to, t);
        foreach (var (id, from) in start._properties.Vectors)
            if (end._properties.Vectors.TryGetValue(id, out var to))
            {
                var value = Vector4.Lerp(from, to, t);
                if (start._properties.MaterialColors.ContainsKey(id))
                    _properties.SetLerpedMaterialColor(id, value, shader is { } own && own && own.HasHdrColor(id));
                else
                {
                    _properties.MaterialColors.Remove(id);
                    _properties.Vectors[id] = value;
                }
            }
    }

    public void SetTextureOffset(string name, Vector2 value) => SetTextureOffset(Shader.PropertyToID(name), value);

    public void SetTextureOffset(int nameID, Vector2 value) => _properties.Offsets[nameID] = value;

    public void SetTextureScale(string name, Vector2 value) => SetTextureScale(Shader.PropertyToID(name), value);

    public void SetTextureScale(int nameID, Vector2 value) => _properties.Scales[nameID] = value;

    public Vector2 GetTextureOffset(string name) => GetTextureOffset(Shader.PropertyToID(name));

    public Vector2 GetTextureOffset(int nameID) => _properties.Offsets.GetValueOrDefault(nameID, Vector2.zero);

    public Vector2 GetTextureScale(string name) => GetTextureScale(Shader.PropertyToID(name));

    public Vector2 GetTextureScale(int nameID) => _properties.Scales.GetValueOrDefault(nameID, Vector2.one);

    public GraphicsBufferHandle GetBuffer(string name) => throw Unsupported(nameof(GetBuffer));

    public GraphicsBufferHandle GetConstantBuffer(string name) => throw Unsupported(nameof(GetConstantBuffer));

    /// <summary>The texture properties set on this material; the shader's declared texture slots are not known.</summary>
    public string[] GetTexturePropertyNames() => Names(_properties.Textures.Keys);

    public int[] GetTexturePropertyNameIDs() => _properties.Textures.Keys.ToArray();

    public void GetTexturePropertyNames(List<string> outNames)
    {
        ArgumentNullException.ThrowIfNull(outNames);
        outNames.Clear();
        outNames.AddRange(GetTexturePropertyNames());
    }

    public void GetTexturePropertyNameIDs(List<int> outNames)
    {
        ArgumentNullException.ThrowIfNull(outNames);
        outNames.Clear();
        outNames.AddRange(GetTexturePropertyNameIDs());
    }

    /// <summary>The names of the properties of a type that were set on this material.</summary>
    public string[] GetPropertyNames(MaterialPropertyType type) => type switch
    {
        MaterialPropertyType.Float => Names(_properties.Floats.Keys),
        MaterialPropertyType.Int => Names(_properties.Ints.Keys),
        MaterialPropertyType.Vector => Names(_properties.Vectors.Keys),
        MaterialPropertyType.Matrix => Names(_properties.Matrices.Keys),
        MaterialPropertyType.Texture => Names(_properties.Textures.Keys),
        MaterialPropertyType.ConstantBuffer => Names(_properties.ConstantBuffers.Keys),
        MaterialPropertyType.ComputeBuffer => Names(_properties.Buffers.Keys),
        _ => throw new ArgumentOutOfRangeException(nameof(type)),
    };

    private static string[] Names(IEnumerable<int> ids) => ids.Select(id => Shader.PropertyName(id) ?? "").ToArray();

    internal override Object CloneAsset() => Named(new Material(this));

    /// <summary>The material's resource in the loaded world, made on first use and sent whole, then kept in step with every
    /// change. A material made for a world that was unloaded is made again for the one loaded now.</summary>
    internal WorldGraphics.Link WorldLink
    {
        get
        {
            if (_world.IsCurrent) return _world;
            var link = WorldGraphics.CreateMaterial(shader.WorldLink);
            try
            {
                if (_renderQueue >= 0) WorldGraphics.WriteRenderQueue(link, _renderQueue);
                foreach (var keyword in _keywords) WorldGraphics.WriteKeyword(WorldGraphics.ScopeMaterial, link, keyword, true);
                foreach (var (pass, enabled) in _passEnabled)
                    if (!enabled) WorldGraphics.WritePass(link, pass, false);
                WorldGraphics.SendAll(WorldGraphics.ScopeMaterial, link, _properties);
                SendBuffers(link);
            }
            catch
            {
                WorldGraphics.DestroyMaterial(link);
                throw;
            }
            _world = link;
            _properties.Changed = SendProperty;
            _properties.Cleared = () => { if (_world.IsCurrent) WorldGraphics.ClearProperties(WorldGraphics.ScopeMaterial, _world); };
            return link;
        }
    }

    private void SendProperty(int id, PropertyKind kind)
    {
        if (_world.IsCurrent) WorldGraphics.SendProperty(WorldGraphics.ScopeMaterial, _world, _properties, id, kind);
    }

    internal override void OnAssetDestroyed()
    {
        if (!_world.IsCurrent) return;
        WorldGraphics.DestroyMaterial(_world);
        _world = default;
    }

    private static NotSupportedException Unsupported(string member) =>
        new($"Material.{member} is not supported yet: the engine has no shader declarations or GPU");
}
