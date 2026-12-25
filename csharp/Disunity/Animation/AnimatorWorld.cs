using System.Runtime.InteropServices;
using System.Text;
using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

/// <summary>
/// The world's animation store behind the managed Animator. A clip built by code registers
/// its transform curves when a controller plays it, a controller registers its states, and
/// Play, speed and pause write through to the world. Handles are the world's dense ids plus
/// one, so 0 means none; they are cached per clip and controller beside the revision the
/// registration read, so unchanged objects reuse the handle and changed ones register again.
/// A fresh world starts empty again.
/// </summary>
internal static class AnimatorWorld
{
    private static readonly Dictionary<AnimationClip, (ulong Handle, long Revision)> ClipHandles = new(ReferenceEqualityComparer.Instance);
    // Every handle a clip has registered with in this world. Clip info resolves a
    // playing handle through this map, so a replaced or re-registered clip still reports.
    private static readonly Dictionary<ulong, AnimationClip> HandleToClip = new();
    private static readonly Dictionary<RuntimeAnimatorController, (ulong Handle, RegistrationFingerprint Fingerprint)> ControllerHandles = new(ReferenceEqualityComparer.Instance);

    /// <summary>Registers a script-built clip, or returns the handle it already has when its
    /// revision is unchanged. Only Transform curves on the local position, rotation and
    /// scale properties register; every other curve is listed as unsupported and skipped.</summary>
    internal static ulong RegisterClip(AnimationClip clip)
    {
        if (ClipHandles.TryGetValue(clip, out var cached) && cached.Revision == clip.Revision) return cached.Handle;
        var handle = RegisterClipFresh(clip);
        ClipHandles[clip] = (handle, clip.Revision);
        HandleToClip[handle] = clip;
        return handle;
    }

    /// <summary>True when the controller's cached handle was registered at its current data.
    /// A controller that never registered in this world reports false, so a same-reference
    /// assignment registers it.</summary>
    internal static bool ControllerIsCurrent(RuntimeAnimatorController controller) =>
        ControllerHandles.TryGetValue(controller, out var cached) && !controller.RegistrationChanged(cached.Fingerprint);

    /// <summary>The fingerprint a registration last read for this controller, or a
    /// never-registered fingerprint when it has not registered in this world.</summary>
    internal static RegistrationFingerprint RegisteredFingerprint(RuntimeAnimatorController controller) =>
        ControllerHandles.TryGetValue(controller, out var cached) ? cached.Fingerprint : new RegistrationFingerprint([]);

    /// <summary>The handle a clip most recently registered with, or 0 when it has not registered.</summary>
    internal static ulong ClipHandleOf(AnimationClip clip) =>
        ClipHandles.TryGetValue(clip, out var cached) ? cached.Handle : 0;

    /// <summary>The clip a handle names, from any registration in this world. A snapshot
    /// keeps playing the handle it registered with even after the clip registers again.</summary>
    internal static AnimationClip? ClipForHandle(ulong handle) =>
        HandleToClip.GetValueOrDefault(handle);

    /// <summary>Registers a controller built from clips: one state per clip, named by the
    /// state name the controller reports and playing its clip at speed 1, with the first state
    /// as the default. Unchanged controllers keep their handle.</summary>
    internal static ulong RegisterController(RuntimeAnimatorController controller)
    {
        if (ControllerIsCurrent(controller)) return ControllerHandles[controller].Handle;
        if (!controller.HasPlaybackData) return 0;
        var states = controller.PlayStates();
        if (states.Length == 0) return 0;
        var stateRecords = new DisunityControllerState[states.Length];
        for (var i = 0; i < states.Length; i++)
        {
            stateRecords[i] = new DisunityControllerState
            {
                short_name_hash = states[i].ShortNameHash,
                full_path_hash = states[i].FullPathHash,
                clip = states[i].Clip is { } clip ? RegisterClip(clip) : 0UL,
                speed = states[i].Speed,
            };
        }
        var name = NativeText.Of(controller.name);
        ulong registered;
        unsafe
        {
            fixed (byte* nameBytes = name)
            fixed (DisunityControllerState* stateBytes = stateRecords)
            {
                DisunityHost.ThrowIfError(NativeBindings.disunity_animation_controller_register(
                    DisunityHost.WorldHandle, (ulong)nameBytes, stateBytes, (uint)stateRecords.Length,
                    (uint)controller.DefaultStateIndex(states.Length), &registered));
            }
        }
        ControllerHandles[controller] = (registered, controller.RegistrationFingerprint);
        return registered;
    }

    internal static void SetController(Animator animator, ulong controller) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_animator_controller_write(
            DisunityHost.WorldHandle, animator.Handle, controller));

    internal static void Play(Animator animator, int stateHash, float normalizedTime) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_animator_play(
            DisunityHost.WorldHandle, animator.Handle, stateHash, normalizedTime));

    internal static void PlayInFixedTime(Animator animator, int stateHash, float fixedTime) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_animator_play_fixed(
            DisunityHost.WorldHandle, animator.Handle, stateHash, fixedTime));

    internal static bool HasState(Animator animator, int stateHash)
    {
        uint has;
        unsafe { DisunityHost.ThrowIfError(NativeBindings.disunity_animator_has_state(DisunityHost.WorldHandle, animator.Handle, stateHash, &has)); }
        return has != 0;
    }

    internal static void SetSpeed(Animator animator, float speed) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_animator_speed_write(
            DisunityHost.WorldHandle, animator.Handle, speed));

    internal static float ReadSpeed(Animator animator)
    {
        float speed;
        unsafe { DisunityHost.ThrowIfError(NativeBindings.disunity_animator_speed_read(DisunityHost.WorldHandle, animator.Handle, &speed)); }
        return speed;
    }

    internal static void Pause(Animator animator) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_animator_pause(DisunityHost.WorldHandle, animator.Handle));

    internal static void Resume(Animator animator) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_animator_resume(DisunityHost.WorldHandle, animator.Handle));

    internal static DisunityAnimatorState ReadState(Animator animator)
    {
        var state = new DisunityAnimatorState();
        unsafe { DisunityHost.ThrowIfError(NativeBindings.disunity_animator_state_read(DisunityHost.WorldHandle, animator.Handle, &state)); }
        return state;
    }

    internal static uint DiagnosticCount(Animator animator)
    {
        uint count;
        unsafe { DisunityHost.ThrowIfError(NativeBindings.disunity_animator_diagnostics_count(DisunityHost.WorldHandle, animator.Handle, &count)); }
        return count;
    }

    internal static void ClearRegistrations()
    {
        ClipHandles.Clear();
        HandleToClip.Clear();
        ControllerHandles.Clear();
    }

    private static unsafe ulong RegisterClipFresh(AnimationClip clip)
    {
        var snapshot = clip.SnapshotCurves();
        var grouped = GroupTransformCurves(snapshot);
        var unsupported = UnsupportedCurves(snapshot);
        var name = NativeText.Of(clip.name);
        var paths = grouped.Select(g => NativeText.Of(g.Path)).ToArray();
        var unsupportedBytes = unsupported.Select(NativeText.Of).ToArray();
        var authored = grouped.Select(g => g.Channels.Select((curve, channel) => (curve, channel))
            .Where(part => part.curve is not null).Select(part => (Curve: part.curve!, part.channel)).ToArray()).ToArray();
        var keyArrays = authored.Select(parts => parts.Select(part => part.Curve.keys.Select(ToKey).ToArray()).ToArray()).ToArray();
        var componentArrays = authored.Select((parts, i) => parts.Select((part, c) => new DisunityCurve
        {
            channel = (uint)part.channel,
            count = (uint)keyArrays[i][c].Length,
        }).ToArray()).ToArray();
        var curves = grouped.Select((g, i) => new DisunityTransformCurve
        {
            target = (uint)g.Target,
            curve_count = (uint)componentArrays[i].Length,
        }).ToArray();
        // Paths, channels, keys and unsupported descriptions remain pinned until native
        // registration has copied the entire graph.
        using var pins = new PinScope();
        var nameBytes = pins.Pin(name);
        var curveBytes = pins.Pin(curves);
        var unsupportedRecords = new DisunityUnsupportedCurve[unsupportedBytes.Length];
        var unsupportedPinned = pins.Pin(unsupportedRecords);
        for (var i = 0; i < unsupportedBytes.Length; i++)
            unsupportedPinned[i].text = (ulong)pins.Pin(unsupportedBytes[i]);
        for (var i = 0; i < grouped.Count; i++)
        {
            curveBytes[i].path = (ulong)pins.Pin(paths[i]);
            var componentBytes = pins.Pin(componentArrays[i]);
            curveBytes[i].curves = (ulong)componentBytes;
            for (var c = 0; c < componentArrays[i].Length; c++)
                componentBytes[c].keys = (ulong)pins.Pin(keyArrays[i][c]);
        }
        ulong handle;
        DisunityHost.ThrowIfError(NativeBindings.disunity_animation_clip_register(
            DisunityHost.WorldHandle, (ulong)nameBytes, clip.length, clip.frameRate,
            WrapOf(clip.wrapMode), curveBytes, (uint)curves.Length, unsupportedPinned, (uint)unsupportedBytes.Length, &handle));
        return handle;
    }

    /// <summary>One description per curve the world cannot play: a curve on any component
    /// other than Transform, or on a Transform property outside the local position, rotation
    /// and scale channels. The path, type name and property name identify the curve.</summary>
    private static List<string> UnsupportedCurves(List<(string Path, Type Type, string Property, AnimationCurve Curve)> snapshot)
    {
        var descriptions = new List<string>();
        foreach (var (path, type, property, _) in snapshot)
        {
            if (type != typeof(Transform) || TransformTarget(property) < 0)
                descriptions.Add($"{path} {type.Name} {property}");
        }
        return descriptions;
    }

    private sealed class PinScope : IDisposable
    {
        private readonly List<GCHandle> _handles = [];

        public unsafe T* Pin<T>(T[] array) where T : unmanaged
        {
            if (array.Length == 0) return null;
            // Reserve the slot first so allocation failure cannot strand an untracked pin.
            _handles.EnsureCapacity(_handles.Count + 1);
            var handle = GCHandle.Alloc(array, GCHandleType.Pinned);
            _handles.Add(handle);
            return (T*)handle.AddrOfPinnedObject();
        }

        public void Dispose()
        {
            foreach (var handle in _handles) handle.Free();
            _handles.Clear();
        }
    }

    private static List<(string Path, int Target, AnimationCurve?[] Channels)> GroupTransformCurves(List<(string Path, Type Type, string Property, AnimationCurve Curve)> snapshot)
    {
        var grouped = new List<(string Path, int Target, AnimationCurve?[] Channels)>();
        foreach (var (path, type, property, curve) in snapshot)
        {
            if (type != typeof(Transform)) continue;
            var target = TransformTarget(property);
            if (target < 0) continue;
            var channel = "xyzw".IndexOf(property[^1]);
            var slot = grouped.FindIndex(g => g.Path == path && g.Target == target);
            if (slot < 0)
            {
                grouped.Add((path, target, new AnimationCurve?[target == 1 ? 4 : 3]));
                slot = grouped.Count - 1;
            }
            grouped[slot].Channels[channel] = curve;
        }
        return grouped.Where(g => g.Channels.Any(c => c is not null)).ToList();
    }

    private static int TransformTarget(string property) => property switch
    {
        "localPosition.x" or "localPosition.y" or "localPosition.z" => 0,
        "localRotation.x" or "localRotation.y" or "localRotation.z" or "localRotation.w" => 1,
        "localScale.x" or "localScale.y" or "localScale.z" => 2,
        _ => -1,
    };

    private static DisunityKey ToKey(Keyframe key) => new()
    {
        time = key.time,
        value = key.value,
        in_slope = key.inTangent,
        out_slope = key.outTangent,
        in_weight = key.inWeight,
        out_weight = key.outWeight,
        weighted_mode = (uint)key.weightedMode,
    };

    private static uint WrapOf(WrapMode wrap) => wrap switch
    {
        WrapMode.Loop => 1,
        WrapMode.PingPong => 2,
        _ => 0,
    };
}

internal static class NativeText
{
    internal static byte[] Of(string value) => Encoding.UTF8.GetBytes(value).Concat(new byte[] { 0 }).ToArray();
}
