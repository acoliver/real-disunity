using Disunity.Hosting;
using Unity.Collections;

namespace UnityEngine.Rendering;

/// <summary>
/// The handle a render pipeline schedules its work through. <see cref="ExecuteCommandBuffer"/> copies a buffer's
/// commands onto the pending list and <see cref="Submit"/> sends the pending commands to the world in order and empties
/// the list. The list is the engine's single one, so every copy of a context shares it, and the struct holds no data:
/// all values are equal. The renderer list members make lists the host draws. The other members are declared so a pipeline loads
/// and links, but the engine does not draw or validate render passes through a context yet: they throw
/// <see cref="NotSupportedException"/> naming the member.
/// </summary>
public struct ScriptableRenderContext : IEquatable<ScriptableRenderContext>
{
    private static readonly List<Action> Pending = new();

    /// <summary>How many commands wait for <see cref="Submit"/>.</summary>
    internal static int PendingCount
    {
        get
        {
            lock (Pending) return Pending.Count;
        }
    }

    /// <summary>Drops the commands that were queued and not submitted. The host calls it when a pipeline's Render
    /// returns, so work a pipeline forgot to submit does not run in a later frame (the engine's choice).</summary>
    internal static void DiscardPending()
    {
        lock (Pending) Pending.Clear();
    }

    public void Submit()
    {
        using var span = RenderTiming.Phase("context_submit");
        SendPending();
    }

    /// <summary>Sends the pending commands to the world in order and empties the list.</summary>
    private static void SendPending()
    {
        Action[] batch;
        lock (Pending)
        {
            batch = Pending.ToArray();
            Pending.Clear();
        }
        foreach (var send in batch) send();
    }

    public readonly bool SubmitForRenderPassValidation() => throw Unsupported("SubmitForRenderPassValidation");
    public void ExecuteCommandBuffer(CommandBuffer commandBuffer)
    {
        using var span = RenderTiming.Phase("record_commands");
        ArgumentNullException.ThrowIfNull(commandBuffer);
        var commands = commandBuffer.Commands();
        lock (Pending) Pending.AddRange(commands);
    }

    public void ExecuteCommandBufferAsync(CommandBuffer commandBuffer, ComputeQueueType queueType) => throw Unsupported("ExecuteCommandBufferAsync");
    /// <summary>Queues a culling of the world's renderers with the parameters and returns a handle to the result. The record
    /// reaches the world's offscreen list at <see cref="Submit"/>, in order with the commands executed before and after. Parameters
    /// that did not come from <see cref="Camera.TryGetCullingParameters(out ScriptableCullingParameters)"/> throw
    /// <see cref="InvalidOperationException"/>. The visible lights are found at this call, not at <see cref="Submit"/>: the
    /// result lists the enabled lights on active GameObjects, whatever their layer, that are directional or whose
    /// range sphere is not wholly outside the planes of the culling matrix, directional lights first (see
    /// <see cref="CullingResults"/>). The engine has no offscreen vertex lights or reflection probes to report.</summary>
    public CullingResults Cull(ref ScriptableCullingParameters parameters)
    {
        using var span = RenderTiming.Phase("cull");
        if (parameters.CameraHandle == 0) throw new InvalidOperationException("ScriptableRenderContext.Cull: the parameters did not come from a camera");
        var id = WorldGraphics.NextHandle();
        var copy = parameters;
        var lights = VisibleLightSet.Collect(parameters);
        lock (Pending) Pending.Add(() => WorldGraphics.RecordCull(id, copy));
        var planes = new Plane[parameters.cullingPlaneCount];
        for (var index = 0; index < planes.Length; index++) planes[index] = parameters.GetCullingPlane(index);
        var batches = BatchCull.Run(BatchCullingViewType.Camera, planes, parameters.cullingMask);
        return new CullingResults
        {
            Handle = id, Lights = lights, Casters = new ShadowCasterSet(parameters), Batches = batches, ShadowSplits = new ShadowSplitPositions(),
        };
    }
    /// <summary>Queues a record that draws after it use the camera's view and projection matrices and target (its target texture, or the
    /// color and depth buffers <see cref="Camera.SetTargetBuffers(RenderBuffer, RenderBuffer)"/> set), read now. The
    /// record reaches the world's offscreen list at <see cref="Submit"/>. A null camera throws <see cref="ArgumentNullException"/>, a
    /// destroyed one <see cref="InvalidOperationException"/>, and <paramref name="stereoSetup"/> <see cref="NotSupportedException"/>
    /// because the engine has no stereo rendering.</summary>
    public void SetupCameraProperties(Camera camera, bool stereoSetup = false)
    {
        using var span = RenderTiming.Phase("record_setup");
        ArgumentNullException.ThrowIfNull(camera);
        if (stereoSetup) throw new NotSupportedException("ScriptableRenderContext.SetupCameraProperties: stereo setup is not supported, the engine has no stereo rendering");
        var setup = WorldGraphics.CaptureCameraSetup(camera, bindTargets: true);
        lock (Pending) Pending.Add(setup);
    }
    /// <summary>Checks that the camera is not null. Culling already considers built world-space CanvasRenderer geometry.</summary>
    public static void EmitGeometryForCamera(Camera camera) => ArgumentNullException.ThrowIfNull(camera);

    /// <summary>Queues the camera's sky at this position, with the view and projection set here. The camera's enabled
    /// <see cref="Skybox"/> material takes precedence over <see cref="RenderSettings.skybox"/>. A missing material draws nothing,
    /// and a null camera throws <see cref="ArgumentNullException"/>.</summary>
    public void DrawSkybox(Camera camera)
    {
        ArgumentNullException.ThrowIfNull(camera);
        var sky = SkyboxDraw.Of(camera, null, null);
        lock (Pending) Pending.Add(sky.Record);
    }
    public void DrawGizmos(Camera camera, GizmoSubset gizmoSubset) => throw Unsupported("DrawGizmos");
    public void DrawUIOverlay(Camera camera) => throw Unsupported("DrawUIOverlay");
    public void DrawWireOverlay(Camera camera) => throw Unsupported("DrawWireOverlay");

    /// <summary>Whether an active, enabled script defines <c>OnRenderObject</c>, so the pipeline has callbacks to run.</summary>
    public bool HasInvokeOnRenderObjectCallbacks()
    {
        var receivers = DisunityHost.RenderObjectReceivers;
        for (var i = 0; i < receivers.Count; i++)
            if (CanInvokeRenderObject(receivers[i])) return true;
        return false;
    }

    /// <summary>Calls <c>OnRenderObject</c> on each active, enabled script that defines it, at once and in no set order (the
    /// engine's choice: nothing draws in between). An exception a script throws is logged against it.</summary>
    public void InvokeOnRenderObjectCallback()
    {
        var receivers = DisunityHost.RenderObjectReceivers;
        var eligible = new List<MonoBehaviour>();
        for (var i = 0; i < receivers.Count; i++)
            if (CanInvokeRenderObject(receivers[i])) eligible.Add(receivers[i]);
        // Take eligibility before invoking: a receiver can change the roster while it runs.
        foreach (var script in eligible) ScriptMessages.Invoke(script, DisunityHost.RenderObjectMessage);
    }

    private static bool CanInvokeRenderObject(MonoBehaviour script) => !script.Destroyed && script.isActiveAndEnabled;

    public void DrawRenderers(CullingResults cullingResults, ref DrawingSettings drawingSettings, ref FilteringSettings filteringSettings) =>
        throw Unsupported("DrawRenderers");

    public void DrawRenderers(CullingResults cullingResults, ref DrawingSettings drawingSettings, ref FilteringSettings filteringSettings,
        ref RenderStateBlock stateBlock) => throw Unsupported("DrawRenderers");

    public void DrawRenderers(CullingResults cullingResults, ref DrawingSettings drawingSettings, ref FilteringSettings filteringSettings,
        NativeArray<ShaderTagId> renderTypes, NativeArray<RenderStateBlock> stateBlocks) => throw Unsupported("DrawRenderers");

    public void BeginRenderPass(int width, int height, int samples, NativeArray<AttachmentDescriptor> attachments, int depthAttachmentIndex = -1) =>
        throw Unsupported("BeginRenderPass");

    public void BeginSubPass(NativeArray<int> colors, bool isDepthStencilReadOnly = false) => throw Unsupported("BeginSubPass");
    public void BeginSubPass(NativeArray<int> colors, NativeArray<int> inputs, bool isDepthStencilReadOnly = false) => throw Unsupported("BeginSubPass");
    public void EndSubPass() => throw Unsupported("EndSubPass");
    public void EndRenderPass() => throw Unsupported("EndRenderPass");

    /// <summary>Makes a list of the renderers a culling result kept that have a pass named in <c>drawSettings</c> (up to the first
    /// empty slot; at least one name), filtered by the queue range and layer masks and sorted by the sorting criteria, and
    /// returns it. The list is made at once, so the context first sends the pending commands, in order, which brings the culling
    /// result into the world. A default culling result, a settings value without a pass name, a queue range whose lower bound is above
    /// its upper bound or an override material that was destroyed throws <see cref="ArgumentException"/>. The list lasts for the
    /// frame that made it.</summary>
    public RendererList CreateRendererList(ref RendererListParams parameters)
    {
        using var span = RenderTiming.Phase("renderer_list");
        var cull = RequireCulling(parameters.cullingResults, "RendererListParams.cullingResults");
        var drawing = parameters.drawSettings;
        var filtering = parameters.filteringSettings;
        var range = filtering.renderQueueRange;
        var names = PassNames(drawing);
        if (range.lowerBound > range.upperBound)
            throw new ArgumentException($"ScriptableRenderContext.CreateRendererList: the queue range {range.lowerBound} to {range.upperBound} is empty");
        var material = drawing.overrideMaterial;
        if (material is not null && !material)
            throw new ArgumentException("ScriptableRenderContext.CreateRendererList: the override material was destroyed", nameof(parameters));
        var materialId = material is null ? 0UL : material.WorldLink.Id;
        SendPending();
        return new RendererList
        {
            Id = WorldGraphics.CreateDrawList(cull, names, range.lowerBound, range.upperBound, (uint)filtering.layerMask,
                filtering.renderingLayerMask, (uint)drawing.sortingSettings.criteria, (uint)drawing.perObjectData, materialId,
                drawing.overrideMaterialPassIndex),
            Batches = parameters.cullingResults.Batches is { } batches ? BatchListDraws.ForDrawing(batches, names, range, filtering.renderingLayerMask) : null,
        };
    }

    /// <summary>Takes the shadow splits a pipeline passes after it has fitted its shadow maps, and culls nothing yet: the casters of a
    /// light are culled when <see cref="CreateShadowRendererList"/> makes its list. The splits and each light's range are copied, so the
    /// caller may dispose its arrays, and the next list of each light takes that light's first split again. A default culling result or a
    /// split range outside the split buffer throws <see cref="ArgumentException"/>, and the earlier splits stay.</summary>
    public void CullShadowCasters(CullingResults cullingResults, ShadowCastersCullingInfos infos)
    {
        RequireCulling(cullingResults, "cullingResults");
        cullingResults.ShadowSplits!.Replace(infos);
    }

    /// <summary>Makes a list of the shadow casters a culling result kept for one light, inside the split's culling planes and
    /// sphere, and returns it. The split is <see cref="ShadowDrawingSettings.splitData"/>. When that is the default value, the n-th list
    /// made for a light since <see cref="CullShadowCasters"/> takes the n-th split of that light's range, and a list past the range keeps
    /// the default split, which has no planes and no sphere. When the rendering-layer test is on, the list uses the light mask captured
    /// at <see cref="Cull"/>. An index past the visible lights disables the test because no mask is available. A default culling result
    /// throws <see cref="ArgumentException"/> and a negative light index throws <see cref="ArgumentOutOfRangeException"/>. As in <see cref="CreateRendererList"/>, the context sends pending commands first.</summary>
    public RendererList CreateShadowRendererList(ref ShadowDrawingSettings settings)
    {
        using var span = RenderTiming.Phase("shadow_list");
        var cull = RequireCulling(settings.cullingResults, "ShadowDrawingSettings.cullingResults");
        if (settings.lightIndex < 0)
            throw new ArgumentOutOfRangeException(nameof(settings), settings.lightIndex, "ScriptableRenderContext.CreateShadowRendererList: the light index is negative");
        var split = settings.cullingResults.ShadowSplits!.Next(settings.lightIndex, settings.splitData);
        var planes = new float[split.cullingPlaneCount * 4];
        var cullingPlanes = new Plane[split.cullingPlaneCount];
        for (var index = 0; index < cullingPlanes.Length; index++)
        {
            var plane = cullingPlanes[index] = split.GetCullingPlane(index);
            (planes[index * 4], planes[index * 4 + 1], planes[index * 4 + 2], planes[index * 4 + 3]) = (plane.normal.x, plane.normal.y, plane.normal.z, plane.distance);
        }
        uint? lightRenderingLayers = null;
        if (settings.useRenderingLayerMaskTest && settings.cullingResults.Lights is { } lights && settings.lightIndex < lights.Count)
            lightRenderingLayers = lights.RenderingLayerMask(settings.lightIndex);
        var batches = BatchCull.Run(BatchCullingViewType.Light, cullingPlanes, settings.cullingResults.Batches?.LayerMask ?? uint.MaxValue);
        SendPending();
        return new RendererList
        {
            Id = WorldGraphics.CreateShadowList(cull, settings, split, planes, lightRenderingLayers),
            Batches = BatchListDraws.ForShadows(batches, lightRenderingLayers),
        };
    }

    /// <summary>The camera's screen-space overlay UI as a list. Drawing a list whose subset includes
    /// <see cref="UISubset.UIToolkit_UGUI"/> records the overlay UI position in offscreen work. Lists with different cameras or
    /// subsets are distinct. A null camera throws <see cref="ArgumentNullException"/>.</summary>
    public RendererList CreateUIOverlayRendererList(Camera camera) => CreateUIOverlayRendererList(camera, UISubset.All);

    /// <inheritdoc cref="CreateUIOverlayRendererList(Camera)"/>
    public RendererList CreateUIOverlayRendererList(Camera camera, UISubset uiSubset)
    {
        ArgumentNullException.ThrowIfNull(camera);
        return new RendererList { UiOverlay = true, UiSubset = uiSubset, UiCameraId = camera.GetInstanceID() };
    }

    /// <summary>The camera's sky as a list: the material of its enabled <see cref="Skybox"/>, or the scene's
    /// <see cref="RenderSettings.skybox"/>. The list is valid without a sky material and then draws nothing. It is drawn with the
    /// view and projection set where it is drawn. A null camera throws <see cref="ArgumentNullException"/>.</summary>
    public RendererList CreateSkyboxRendererList(Camera camera)
    {
        ArgumentNullException.ThrowIfNull(camera);
        return new RendererList { Sky = SkyboxDraw.Of(camera, null, null) };
    }

    /// <summary>The camera's sky as a list that is drawn with these matrices. The draws after it keep the view and projection set
    /// before it. A null camera throws <see cref="ArgumentNullException"/>.</summary>
    public RendererList CreateSkyboxRendererList(Camera camera, Matrix4x4 projectionMatrix, Matrix4x4 viewMatrix)
    {
        ArgumentNullException.ThrowIfNull(camera);
        return new RendererList { Sky = SkyboxDraw.Of(camera, viewMatrix, projectionMatrix) };
    }

    /// <summary>An invalid list reports <see cref="RendererListStatus.kRendererListInvalid"/>. An overlay UI list without
    /// <see cref="UISubset.UIToolkit_UGUI"/> and a skybox list without a sky material report <see cref="RendererListStatus.kRendererListEmpty"/>. Every other list reports
    /// <see cref="RendererListStatus.kRendererListPopulated"/>, because the engine cannot know how many renderers a list holds until
    /// the host draws it (the engine's choice).</summary>
    public readonly RendererListStatus QueryRendererListStatus(RendererList rendererList) =>
        !rendererList.isValid ? RendererListStatus.kRendererListInvalid
        : rendererList.UiOverlay && (rendererList.UiSubset & UISubset.UIToolkit_UGUI) == 0 ? RendererListStatus.kRendererListEmpty
        : rendererList.Sky is { Material: null } ? RendererListStatus.kRendererListEmpty
        : RendererListStatus.kRendererListPopulated;

    /// <summary>The world builds a renderer list when <c>CreateRendererList</c> makes it, so every list is ready before this call and
    /// there is no background work to start.</summary>
    public void PrepareRendererListsAsync(List<RendererList> rendererLists)
    {
    }

    private static ulong RequireCulling(CullingResults results, string member) =>
        results.Handle != 0 ? results.Handle : throw new ArgumentException($"{member} holds no culling result", nameof(results));

    /// <summary>The pass names of the settings up to the first slot that holds no tag.</summary>
    private static string[] PassNames(DrawingSettings settings)
    {
        var names = new List<string>();
        for (var slot = 0; slot < DrawingSettings.maxShaderPasses; slot++)
        {
            var tag = settings.GetShaderPassName(slot);
            if (tag == ShaderTagId.none || tag == default) break;
            names.Add(tag.name);
        }
        return names.Count > 0
            ? names.ToArray()
            : throw new ArgumentException("ScriptableRenderContext.CreateRendererList: the drawing settings name no shader pass");
    }

    private static NotSupportedException Unsupported(string member) =>
        new($"ScriptableRenderContext.{member} is not supported: the engine does not render through a scriptable render context yet");

    public readonly bool Equals(ScriptableRenderContext other) => true;
    public override readonly bool Equals(object? obj) => obj is ScriptableRenderContext;
    public override readonly int GetHashCode() => 0;
    public static bool operator ==(ScriptableRenderContext left, ScriptableRenderContext right) => left.Equals(right);
    public static bool operator !=(ScriptableRenderContext left, ScriptableRenderContext right) => !left.Equals(right);
}
