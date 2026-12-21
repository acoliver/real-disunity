using System.Runtime.InteropServices;
using System.Text;
using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

/// <summary>
/// The world's animation store behind the managed Animator. A clip built by code registers
/// its transform curves when a controller plays it, a controller registers its states, and
/// Play, speed and pause write through to the world. Handles are the world's dense ids plus
/// one, so 0 means none; they are cached per clip and controller so one registration is
/// reused, and a fresh world starts empty again.
/// </summary>
internal static class AnimatorWorld
{
    private static readonly Dictionary<AnimationClip, ulong> ClipHandles = new(ReferenceEqualityComparer.Instance);
    private static readonly Dictionary<RuntimeAnimatorController, ulong> ControllerHandles = new(ReferenceEqualityComparer.Instance);

    /// <summary>Registers a script-built clip, or returns the handle it already has. Only
    /// Transform curves on the local position, rotation and scale properties register; every
    /// other curve is listed as unsupported and skipped.</summary>
    internal static ulong RegisterClip(AnimationClip clip)
    {
        if (ClipHandles.TryGetValue(clip, out var handle)) return handle;
        handle = RegisterClipFresh(clip);
        ClipHandles[clip] = handle;
        return handle;
    }

    /// <summary>The handle a clip registered with, or 0 when it has not registered.</summary>
    internal static ulong ClipHandleOf(AnimationClip clip) =>
        ClipHandles.TryGetValue(clip, out var handle) ? handle : 0;

    /// <summary>Registers a controller built from clips: one state per clip, named by the
    /// clip's name and playing it at speed 1, with the first clip as the default state.</summary>
    internal static ulong RegisterController(RuntimeAnimatorController controller)
    {
        if (ControllerHandles.TryGetValue(controller, out var handle)) return handle;
        var clips = controller.animationClips;
        if (clips.Length == 0) return 0;
        var states = new DisunityControllerState[clips.Length];
        for (var i = 0; i < clips.Length; i++)
        {
            states[i] = new DisunityControllerState
            {
                short_name_hash = Animator.StringToHash(clips[i].name),
                full_path_hash = Animator.StringToHash("Base Layer." + clips[i].name),
                clip = RegisterClip(clips[i]),
                speed = 1f,
            };
        }
        var name = NativeText.Of(controller.name);
        ulong registered;
        unsafe
        {
            fixed (byte* nameBytes = name)
            fixed (DisunityControllerState* stateBytes = states)
            {
                DisunityHost.ThrowIfError(NativeBindings.disunity_animation_controller_register(
                    DisunityHost.WorldHandle, (ulong)nameBytes, stateBytes, (uint)states.Length, 0, &registered));
            }
        }
        ControllerHandles[controller] = registered;
        return registered;
    }

    internal static void SetController(Animator animator, ulong controller) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_animator_controller_write(
            DisunityHost.WorldHandle, animator.Handle, controller));

    internal static void Play(Animator animator, int stateHash, float normalizedTime) =>
        DisunityHost.ThrowIfError(NativeBindings.disunity_animator_play(
            DisunityHost.WorldHandle, animator.Handle, stateHash, normalizedTime));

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

    internal static void ClearRegistrations()
    {
        ClipHandles.Clear();
        ControllerHandles.Clear();
    }

    private static unsafe ulong RegisterClipFresh(AnimationClip clip)
    {
        var grouped = GroupTransformCurves(clip);
        var name = NativeText.Of(clip.name);
        var paths = grouped.Select(g => NativeText.Of(g.Path)).ToArray();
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
        // Paths, channels and keys remain pinned until native registration has copied the entire graph.
        using var pins = new PinScope();
        var nameBytes = pins.Pin(name);
        var curveBytes = pins.Pin(curves);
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
            WrapOf(clip.wrapMode), curveBytes, (uint)curves.Length, &handle));
        return handle;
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

    private static List<(string Path, int Target, AnimationCurve?[] Channels)> GroupTransformCurves(AnimationClip clip)
    {
        var grouped = new List<(string Path, int Target, AnimationCurve?[] Channels)>();
        foreach (var (path, type, property, curve) in clip.SnapshotCurves())
        {
            if (type != typeof(Transform)) continue;
            var target = property switch
            {
                "localPosition.x" or "localPosition.y" or "localPosition.z" => 0,
                "localRotation.x" or "localRotation.y" or "localRotation.z" or "localRotation.w" => 1,
                "localScale.x" or "localScale.y" or "localScale.z" => 2,
                _ => -1,
            };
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
