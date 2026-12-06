namespace UnityEngine.Rendering;

/// <summary>
/// Camera setup on a command buffer. <see cref="SetupCameraProperties(Camera)"/> records the camera's matrices and destination
/// as they are when called. The destination selects the projection convention. Setup leaves the attachments and raster state
/// unchanged and sets no shader globals of its own. A null camera throws <see cref="ArgumentNullException"/> and a destroyed one
/// <see cref="InvalidOperationException"/>.
/// </summary>
public sealed partial class CommandBuffer
{
    public void SetupCameraProperties(Camera camera)
    {
        ThrowIfReleased();
        ArgumentNullException.ThrowIfNull(camera);
        Record(WorldGraphics.CaptureCameraSetup(camera, bindTargets: false));
    }
}
