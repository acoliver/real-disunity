using Unity.Collections;

namespace UnityEngine.Rendering;

/// <summary>
/// A list of renderers to draw, made by <see cref="ScriptableRenderContext.CreateRendererList"/> or
/// <see cref="ScriptableRenderContext.CreateShadowRendererList"/> and drawn by <see cref="CommandBuffer.DrawRendererList"/>.
/// It holds the id of the list the world recorded, which names a list of the frame that made it. The default value is the null
/// list, which is never valid. Overlay lists also include their camera and subset in equality, and skybox lists their camera,
/// sky material and matrices.
/// </summary>
public struct RendererList : IEquatable<RendererList>
{
    /// <summary>The id of the world's list record; 0 for no list.</summary>
    internal ulong Id;

    /// <summary>The batch draws the list takes from its view, recorded after the list when it is drawn; null when the view has none to ask.</summary>
    internal BatchListDraws? Batches;

    /// <summary>Marks a list of the camera's screen-space overlay UI. That UI is drawn where the last list whose subset
    /// includes UIToolkit_UGUI is drawn, or at the end of the frame when there is none.</summary>
    internal bool UiOverlay;

    /// <summary>The UI subset selected when this overlay list was created.</summary>
    internal UISubset UiSubset;

    /// <summary>Camera identity for an overlay UI list.</summary>
    internal int UiCameraId;

    /// <summary>The sky a skybox list draws; null for every other list.</summary>
    internal SkyboxDraw? Sky;

    public static readonly RendererList nullRendererList = default;

    public readonly bool isValid => Id != 0 || UiOverlay || Sky is not null;

    public readonly bool Equals(RendererList other) => Id == other.Id && UiOverlay == other.UiOverlay && Equals(Sky, other.Sky)
        && (!UiOverlay || (UiSubset == other.UiSubset && UiCameraId == other.UiCameraId));
    public override readonly bool Equals(object? obj) => obj is RendererList other && Equals(other);
    public override readonly int GetHashCode() => HashCode.Combine(Id, UiOverlay, UiSubset, UiCameraId, Sky);
    public static bool operator ==(RendererList left, RendererList right) => left.Equals(right);
    public static bool operator !=(RendererList left, RendererList right) => !left.Equals(right);
}

/// <summary>What a renderer list is made from: the culling results, the shader passes to draw (<c>drawSettings</c> names them, with
/// the sorting criteria, per-object data and override material) and the filter on queue, layers and rendering layers. The
/// pass tag fields <c>tagName</c>, <c>isPassTagName</c>, <c>tagValues</c> and <c>stateBlocks</c> are stored, and the engine
/// reads none of them; the last two are nullable arrays, null unless the pipeline sets them, because the pipelines read and
/// write them as such. It is valid once its culling results hold a culling result.</summary>
public struct RendererListParams
{
    public CullingResults cullingResults;
    public DrawingSettings drawSettings;
    public FilteringSettings filteringSettings;
    public ShaderTagId tagName;
    public bool isPassTagName;
    public NativeArray<ShaderTagId>? tagValues;
    public NativeArray<RenderStateBlock>? stateBlocks;

    public RendererListParams(CullingResults cullingResults, DrawingSettings drawSettings, FilteringSettings filteringSettings)
    {
        this.cullingResults = cullingResults;
        this.drawSettings = drawSettings;
        this.filteringSettings = filteringSettings;
        tagName = ShaderTagId.none;
        isPassTagName = false;
        tagValues = null;
        stateBlocks = null;
    }

    public readonly bool isValid => cullingResults.Handle != 0;
}
