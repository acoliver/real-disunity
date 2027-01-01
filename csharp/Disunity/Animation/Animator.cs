using System.Text;
using Disunity.Hosting;

namespace UnityEngine;

/// <summary>
/// Unity's animation component. Each Animator keeps its own parameter values, initialized from
/// its controller's defaults. Missing or mismatched parameters are ignored with a warning when
/// <see cref="logWarnings"/> is set.
/// The world holds an attached animator's enabled flag, speed and current state. Script-built
/// transform clips play on layer zero. Other layers and transitions remain unsupported.
/// Members that would evaluate or record animation throw <see cref="NotSupportedException"/>.
/// The <c>playableGraph</c> property is not defined, because the playable types are not.
/// </summary>
public partial class Animator : Behaviour
{
    public Animator() { }

    public Avatar? avatar { get; set; }
    private float _speed = 1f;

    /// <summary>An attached animator's speed lives in the world; one made with <c>new</c> holds it.</summary>
    public float speed
    {
        get => Handle != 0 && Disunity.Hosting.DisunityHost.IsLoaded ? AnimatorWorld.ReadSpeed(this) : _speed;
        set
        {
            _speed = value;
            if (Handle != 0 && Disunity.Hosting.DisunityHost.IsLoaded)
                AnimatorWorld.SetSpeed(this, value);
        }
    }
    public AnimatorCullingMode cullingMode { get; set; }
    public AnimatorUpdateMode updateMode { get; set; }
    public bool applyRootMotion { get; set; }
    public bool linearVelocityBlending { get; set; }
    public bool stabilizeFeet { get; set; }
    public bool layersAffectMassCenter { get; set; }
    public float feetPivotActive { get; set; }
    public bool logWarnings { get; set; } = true;
    public bool fireEvents { get; set; } = true;
    public bool keepAnimatorStateOnDisable { get; set; }
    public bool writeDefaultValuesOnDisable { get; set; }
    public Vector3 rootPosition { get; set; }
    public Quaternion rootRotation { get; set; } = Quaternion.identity;
    public Vector3 bodyPosition { get; set; }
    public Quaternion bodyRotation { get; set; } = Quaternion.identity;
    public float playbackTime { get; set; }
    public float recorderStartTime { get; set; }
    public float recorderStopTime { get; set; }

    [Obsolete("Use keepAnimatorStateOnDisable instead.")]
    public bool keepAnimatorControllerStateOnDisable { get => keepAnimatorStateOnDisable; set => keepAnimatorStateOnDisable = value; }

    [Obsolete("Use updateMode instead.")]
    public bool animatePhysics
    {
        get => updateMode == AnimatorUpdateMode.Fixed;
        set => updateMode = value ? AnimatorUpdateMode.Fixed : AnimatorUpdateMode.Normal;
    }

    public bool isOptimizable => false;
    public bool isHuman => avatar is { isHuman: true };
    public bool hasRootMotion => false;
    public float humanScale => 1f;
    public bool isInitialized => false;
    public bool hasTransformHierarchy => true;
    public bool hasBoundPlayables => false;
    public bool isMatchingTarget => false;
    public float gravityWeight => 0f;
    public float pivotWeight => 0f;
    public Vector3 pivotPosition => Vector3.zero;
    public Vector3 deltaPosition => Vector3.zero;
    public Quaternion deltaRotation => Quaternion.identity;
    public Vector3 velocity => Vector3.zero;
    public Vector3 angularVelocity => Vector3.zero;
    public Vector3 targetPosition => Vector3.zero;
    public Quaternion targetRotation => Quaternion.identity;
    public float leftFeetBottomHeight => 0f;
    public float rightFeetBottomHeight => 0f;
    public Transform? avatarRoot => null;
    public AnimatorRecorderMode recorderMode => AnimatorRecorderMode.Offline;
    public int layerCount
    {
        get
        {
            if (Handle == 0 || !Disunity.Hosting.DisunityHost.IsLoaded) return 0;
            // The layer count follows the snapshot the world is playing: a
            // controller whose base was dropped after playback started still
            // reports its layer until the animator is reassigned.
            var state = AnimatorWorld.ReadState(this);
            return state.present != 0 ? 1 : 0;
        }
    }
    /// <summary>The hash Unity gives names of states, layers and parameters: the CRC-32 (IEEE 802.3, as in zlib) of the name's UTF-8 bytes, as a signed int.</summary>
    public static int StringToHash(string name)
    {
        ArgumentNullException.ThrowIfNull(name);
        return unchecked((int)Crc32.Of(Encoding.UTF8.GetBytes(name)));
    }

    public string GetLayerName(int layerIndex) => "";
    public int GetLayerIndex(string layerName) => -1;
    public float GetLayerWeight(int layerIndex) => 0f;
    public bool HasState(int layerIndex, int stateID)
    {
        if (layerIndex is not 0 and not -1) return false;
        if (Handle == 0 || !Disunity.Hosting.DisunityHost.IsLoaded) return false;
        try { return AnimatorWorld.HasState(this, stateID); }
        catch (Disunity.Hosting.DisunityException) { return false; }
    }
    public bool IsInTransition(int layerIndex) => false;
    public bool IsControlled(Transform transform) => false;
    public Transform? GetBoneTransform(HumanBodyBones humanBoneId) => null;
    public bool IsParameterControlledByCurve(string name) => false;
    public bool IsParameterControlledByCurve(int id) => false;
    public AnimatorStateInfo GetCurrentAnimatorStateInfo(int layerIndex)
    {
        if (layerIndex is not 0 and not -1) return default;
        if (Handle == 0 || !Disunity.Hosting.DisunityHost.IsLoaded) return default;
        var state = AnimatorWorld.ReadState(this);
        if (state.present == 0) return default;
        return new AnimatorStateInfo(state.short_name_hash, StringToHash("Base Layer"), state.full_path_hash,
            (float)state.normalized_time, state.length, state.speed, speed, 0, state.looping != 0);
    }
    public AnimatorStateInfo GetNextAnimatorStateInfo(int layerIndex) => default;
    public AnimatorTransitionInfo GetAnimatorTransitionInfo(int layerIndex) => default;
    public int GetCurrentAnimatorClipInfoCount(int layerIndex)
    {
        if (layerIndex is not 0 and not -1) return 0;
        if (Handle == 0 || !Disunity.Hosting.DisunityHost.IsLoaded) return 0;
        var state = AnimatorWorld.ReadState(this);
        return state.present != 0 && state.clip != 0 ? 1 : 0;
    }
    public int GetNextAnimatorClipInfoCount(int layerIndex) => 0;
    public AnimatorClipInfo[] GetCurrentAnimatorClipInfo(int layerIndex)
    {
        if (layerIndex is not 0 and not -1) return [];
        if (Handle == 0 || !Disunity.Hosting.DisunityHost.IsLoaded) return [];
        var state = AnimatorWorld.ReadState(this);
        if (state.present == 0 || state.clip == 0) return [];
        // The world's handle-to-clip map covers every registration this world has seen,
        // so a snapshot that still plays an older registration resolves its clip even
        // after the clip or its override changed.
        var clip = AnimatorWorld.ClipForHandle(state.clip);
        return clip is null ? [] : [new AnimatorClipInfo(clip, 1f)];
    }
    public AnimatorClipInfo[] GetNextAnimatorClipInfo(int layerIndex) => [];
    public void GetCurrentAnimatorClipInfo(int layerIndex, List<AnimatorClipInfo> clips)
    {
        ArgumentNullException.ThrowIfNull(clips);
        clips.Clear();
        clips.AddRange(GetCurrentAnimatorClipInfo(layerIndex));
    }
    public void GetNextAnimatorClipInfo(int layerIndex, List<AnimatorClipInfo> clips) => Empty(clips);
    public T? GetBehaviour<T>() where T : StateMachineBehaviour =>
        _behaviourStates.SelectMany(state => state.Items).OfType<T>().FirstOrDefault();
    public T[] GetBehaviours<T>() where T : StateMachineBehaviour =>
        _behaviourStates.SelectMany(state => state.Items).OfType<T>().ToArray();
    public StateMachineBehaviour[] GetBehaviours(int fullPathHash, int layerIndex) =>
        layerIndex == 0 ? _behaviourStates.FirstOrDefault(state => state.Hash == fullPathHash).Items ?? [] : [];

    private AnimatorBehaviours.StateCopies[] _behaviourStates = [];
    private AnimatorStateInfo _previousBehaviourInfo;
    private int _previousBehaviourState;
    internal AnimatorBehaviours.StateCopies[] BehaviourStates => _behaviourStates;
    internal int PreviousBehaviourState => _previousBehaviourState;
    internal AnimatorStateInfo PreviousBehaviourInfo => _previousBehaviourInfo;
    internal void SetBehaviourStates(AnimatorBehaviours.StateCopies[] states)
    {
        _behaviourStates = states;
        ResetBehaviourState();
    }
    internal void ResetBehaviourState() => _previousBehaviourState = 0;
    internal void SetBehaviourState(AnimatorStateInfo info)
    {
        _previousBehaviourInfo = info;
        _previousBehaviourState = info.fullPathHash;
    }

    private static void Empty(List<AnimatorClipInfo> clips)
    {
        ArgumentNullException.ThrowIfNull(clips);
        clips.Clear();
    }

    private void Ignored(string what)
    {
        if (logWarnings) Debug.LogWarning($"Animator.{what} was ignored: the animator has no controller state machine", this);
    }

    private T Ignored<T>(string what, T result)
    {
        Ignored(what);
        return result;
    }

    private static NotSupportedException Unsupported(string member) =>
        new($"Animator.{member} is not supported yet: the engine plays no animation");
}
