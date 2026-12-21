using System.Diagnostics;

namespace Disunity.Hosting;

internal enum PresentationReadKind
{
    Parent,
    ObjectFlags,
    ScriptEnabled,
    UiRect,
    Rect,
    Transform,
    Children,
    Camera,
    CameraMatrix,
    Canvas,
    CanvasRenderer,
    Rotation,
    Cancellation,
    ChildEnumeration,
    RectListenerSize,
    WorldMatrix,
    ObjectState,
    CanvasDepths,
    CameraRectMatrix
}

internal static class PresentationReadInstrumentation
{
    internal static Action<PresentationReadKind>? OnRead;

    [Conditional("DEBUG")]
    internal static void Record(PresentationReadKind kind) => OnRead?.Invoke(kind);
}
