using Unity.Collections;

namespace UnityEngine.Rendering;

/// <summary>What a pipeline passes to <see cref="ScriptableRenderContext.CullShadowCasters"/> to describe the shadow caster culling
/// it wants: the shadow splits of all its lights in <see cref="splitBuffer"/> and, for each visible light, the run of them that is
/// its own in <see cref="perLightInfos"/>. A shadow list whose <see cref="ShadowDrawingSettings.splitData"/> is the default value
/// culls with a split of its light from here (see <see cref="ScriptableRenderContext.CreateShadowRendererList"/>).</summary>
public struct ShadowCastersCullingInfos
{
    public NativeArray<ShadowSplitData> splitBuffer;
    public NativeArray<LightShadowCasterCullingInfo> perLightInfos;
}
