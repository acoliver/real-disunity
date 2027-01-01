namespace UnityEngine.Rendering;

/// <summary>What a skybox renderer list draws: the sky material of the camera when the list was made, or null for none, with
/// the view and projection of this draw alone, or null for the ones set where the list is drawn. Lists with equal values are
/// equal.</summary>
internal sealed record SkyboxDraw(int CameraId, Material? Material, Matrix4x4? View, Matrix4x4? Projection)
{
    /// <summary>The sky of a camera: the material of its enabled <see cref="Skybox"/> when that has one, and otherwise the
    /// scene's. A destroyed material counts as none.</summary>
    internal static SkyboxDraw Of(Camera camera, Matrix4x4? view, Matrix4x4? projection)
    {
        var own = camera.TryGetComponent<Skybox>(out var sky) && sky.enabled ? sky.material : null;
        var material = own ? own : RenderSettings.skybox;
        return new SkyboxDraw(camera.GetInstanceID(), material ? material : null, view, projection);
    }

    /// <summary>Records the sky into the targets bound at this point of the offscreen list, or nothing without a material.</summary>
    internal void Record()
    {
        if (Material is null) return;
        if (!Material) throw new ArgumentException("CommandBuffer.DrawRendererList: the sky material was destroyed");
        WorldGraphics.RecordDrawSkybox(PrimitiveMeshes.Sky().RendererIdentity, Material.WorldLink.Id, View, Projection);
    }
}
