using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

public partial class Transform
{
    /// <summary>The local position, rotation and scale. A rectangle laid out inside another rectangle takes its x and y
    /// from its anchors, pivot and anchored position, as the layout places it, so its local position, matrices and
    /// corners move when the anchored position or the parent's size changes.</summary>
    private DisunityTransform ReadLocal() => ReadLocal(this is RectTransform ? parent : null);

    private DisunityTransform ReadLocal(Transform? ancestor)
    {
        var value = ReadRawLocal();
        if (this is RectTransform rect && rect.LayoutPosition(ancestor) is { } xy) (value.x, value.y) = (xy.x, xy.y);
        return value;
    }

    private unsafe DisunityTransform ReadRawLocal()
    {
        var owner = gameObject;
        var objectHandle = owner.NativeHandle;
        var stamp = PresentationReadCache.Current(owner, PresentationReadRevision.Transform);
        if (!owner.LocalObservation.TryRead(stamp, out var value))
        {
            PresentationReadInstrumentation.Record(PresentationReadKind.Transform);
            DisunityHost.ThrowIfError(NativeBindings.disunity_transform_read(DisunityHost.WorldHandle, objectHandle, &value));
            owner.LocalObservation.Store(stamp, value);
        }
        return value;
    }
    /// <summary>Stores the local values. For a rectangle laid out inside another rectangle, a new x or y sets the
    /// anchored position that puts it there; writing back the place it already has leaves the anchored position alone,
    /// so setting only the rotation, scale or z never moves it.</summary>
    private unsafe void WriteLocal(DisunityTransform value)
    {
        using var timing = UpdateTiming.Api("transform_write");
        if (this is RectTransform rect && rect.LayoutPosition(parent) is { } placed && (placed.x != value.x || placed.y != value.y))
            rect.PlaceAt(new Vector2(value.x, value.y));
        DisunityHost.ThrowIfError(NativeBindings.disunity_transform_write(DisunityHost.WorldHandle, gameObject.NativeHandle, &value));
        MarkChanged();
    }
    public unsafe Quaternion rotation
    {
        get => ReadWorldRotation();
        set
        {
            using var timing = UpdateTiming.Api("transform_write");
            DisunityHost.ThrowIfError(NativeBindings.disunity_rotation_write(DisunityHost.WorldHandle, gameObject.NativeHandle, value.x, value.y, value.z, value.w));
            MarkChanged();
        }
    }
    /// <summary>How many times a world rotation read multiplied the ancestors' rotations; tests use it to see
    /// repeated reads reuse the answer.</summary>
    internal static long RotationWalks;

    /// <summary>Drops a reused world rotation so the next read works it out again (a test oracle).</summary>
    internal void ForgetWorldRotation() => _rotationPose = 0;

    // The world rotation and the world-matrix version it was read under. That version changes whenever this
    // transform's or any ancestor's values or parent change, so the walk below is repeated only then.
    private Quaternion _worldRotation;
    private ulong _rotationPose;

    private Quaternion ReadWorldRotation()
    {
        var pose = WorldPoseVersion;
        if (pose != 0 && pose == _rotationPose) return _worldRotation;
        if (WalkWorldRotation() is not { } rotation) return ReadNativeRotation();
        (_worldRotation, _rotationPose) = (rotation, pose);
        return rotation;
    }

    // Null when an ancestor is not tracked by the managed host, in which case the native world answers instead.
    private Quaternion? WalkWorldRotation()
    {
        RotationWalks++;
        var result = Quaternion.identity;
        for (Transform current = this; ;)
        {
            var local = current.ReadRawLocal();
            result = new Quaternion(local.qx, local.qy, local.qz, local.qw) * result;
            var parentHandle = DisunityHost.ParentHandle(current.gameObject);
            if (parentHandle == 0) return result.normalized;
            if (DisunityHost.TrackedObject(parentHandle) is not { } owner) return null;
            current = owner.transform;
        }
    }

    private unsafe Quaternion ReadNativeRotation()
    {
        float x, y, z, w;
        PresentationReadInstrumentation.Record(PresentationReadKind.Rotation);
        DisunityHost.ThrowIfError(NativeBindings.disunity_rotation_read(DisunityHost.WorldHandle, gameObject.NativeHandle, &x, &y, &z, &w));
        return new(x, y, z, w);
    }

    public Vector3 localScale
    {
        get { var value = ReadLocal(); return new(value.sx, value.sy, value.sz); }
        set { var current = ReadLocal(); current.sx = value.x; current.sy = value.y; current.sz = value.z; WriteLocal(current); }
    }
    public Vector3 localPosition
    {
        get { var value = ReadLocal(); return new(value.x, value.y, value.z); }
        set { var current = ReadLocal(); current.x = value.x; current.y = value.y; current.z = value.z; WriteLocal(current); }
    }
    public Quaternion localRotation
    {
        get { var value = ReadLocal(); return new(value.qx, value.qy, value.qz, value.qw); }
        set { var current = ReadLocal(); current.qx = value.x; current.qy = value.y; current.qz = value.z; current.qw = value.w; WriteLocal(current); }
    }
}
