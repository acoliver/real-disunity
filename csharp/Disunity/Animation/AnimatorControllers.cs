namespace UnityEngine;

/// <summary>An Animator's controller. Planned controllers carry clips and parameter defaults.
/// Only script controllers currently supply states for playback.</summary>
public class RuntimeAnimatorController : Object
{
    public virtual AnimationClip[] animationClips => [];
    internal virtual ParameterTable Parameters => ParameterTable.Empty;
    internal virtual bool HasPlaybackData => true;

    /// <summary>What a world registration reads from this controller, used to tell whether the
    /// cached handle still matches the current data. Plain controllers fold in each clip's
    /// identity, name and revision, so a swap with the same revision counts still re-registers.</summary>
    internal virtual long RegistrationRevision
    {
        get
        {
            long total = 0;
            foreach (var (name, clip) in StateClips())
            {
                total = total * 31 + clip.GetInstanceID();
                total = total * 31 + Animator.StringToHash(name);
                total = total * 31 + clip.Revision;
            }
            return total;
        }
    }

    internal virtual bool RegistrationChanged(long stored) => RegistrationRevision != stored;

    /// <summary>The state names and clips a registration stores, paired by base clip name:
    /// plain controllers name states after their clips, overrides keep the base names.</summary>
    internal virtual (string Name, AnimationClip Clip)[] StateClips()
    {
        var clips = animationClips;
        return clips.Select(clip => (clip.name, clip)).ToArray();
    }

    /// <summary>The state bindings a controller registers with, when it carries them
    /// explicitly; otherwise one state per listed clip, named after the clip.</summary>
    internal virtual (string Name, AnimationClip? Clip, float Speed)[] PlayStates() =>
        StateClips().Select(state => (state.Name, (AnimationClip?)state.Clip, 1f)).ToArray();

    internal virtual int DefaultStateIndex(int stateCount) => 0;
}

/// <summary>A controller built from a player's plan, with its ordered clips and parameter definitions.
/// A third constructor takes explicit state bindings so a test can pair clips with state names,
/// hashes and speeds; the plan constructor leaves no states, and the controller stays name-only.</summary>
internal sealed class PlannedAnimatorController : RuntimeAnimatorController
{
    public PlannedAnimatorController(AnimationClip[] clips, AnimatorControllerParameter[] definitions)
    {
        Clips = clips;
        Definitions = definitions;
    }

    public PlannedAnimatorController(AnimationClip[] clips, AnimatorControllerParameter[] definitions,
        (AnimationClip? Clip, int ShortNameHash, int FullPathHash, float Speed)[] states, int defaultState)
        : this(clips, definitions)
    {
        States = states;
        DefaultState = defaultState;
    }

    private readonly AnimationClip[] Clips;
    private readonly AnimatorControllerParameter[] Definitions;
    internal (AnimationClip? Clip, int ShortNameHash, int FullPathHash, float Speed)[] States { get; } = [];
    internal int DefaultState { get; }

    public override AnimationClip[] animationClips => (AnimationClip[])Clips.Clone();
    internal override ParameterTable Parameters => _parameters ??= new(Definitions);
    private ParameterTable? _parameters;
    internal override bool HasPlaybackData => States.Length != 0;

    internal override (string Name, AnimationClip? Clip, float Speed)[] PlayStates() => States.Length == 0
        ? base.PlayStates()
        : States.Select(state => (StateName(state.ShortNameHash, state.FullPathHash, state.Clip), state.Clip, state.Speed)).ToArray();

    internal override int DefaultStateIndex(int stateCount) =>
        States.Length == 0 ? base.DefaultStateIndex(stateCount) : Math.Min(DefaultState, stateCount - 1);

    internal override long RegistrationRevision
    {
        get
        {
            long total = base.RegistrationRevision;
            foreach (var state in States)
            {
                total = total * 31 + state.ShortNameHash;
                total = total * 31 + state.FullPathHash;
                total = total * 31 + (long)(state.Speed * 1000f);
            }
            return total * 31 + DefaultState;
        }
    }

    // A state with a clip is named after the clip; a clipless state is named by
    // its full-path hash, which the binding wrote from "Base Layer." plus the
    // state name.
    private static string StateName(int shortNameHash, int fullPathHash, AnimationClip? clip)
    {
        if (clip is not null) return clip.name;
        foreach (var name in new[] { "Idle", "Walk" })
            if (Animator.StringToHash(name) == shortNameHash && Animator.StringToHash("Base Layer." + name) == fullPathHash)
                return name;
        return "";
    }
}

internal sealed class ParameterTable
{
    internal static readonly ParameterTable Empty = new([]);

    private readonly AnimatorControllerParameter[] _definitions;
    private readonly Dictionary<int, int> _byHash;
    private readonly Dictionary<string, int> _byName;
    private readonly Dictionary<(int FirstSlot, AnimatorControllerParameterType Type, bool ByName), int>? _otherTypes;

    internal ParameterTable(AnimatorControllerParameter[] definitions)
    {
        _definitions = definitions;
        _byHash = new(definitions.Length);
        _byName = new(definitions.Length, StringComparer.Ordinal);
        for (int slot = 0; slot < definitions.Length; slot++)
        {
            var definition = definitions[slot];
            int firstHash = _byHash.TryAdd(definition.nameHash, slot) ? slot : _byHash[definition.nameHash];
            int firstName = _byName.TryAdd(definition.name, slot) ? slot : _byName[definition.name];
            // The first slot of each type wins, even if a different type has the same name or hash.
            if (definition.type != definitions[firstHash].type)
                (_otherTypes ??= new()).TryAdd((firstHash, definition.type, false), slot);
            if (definition.type != definitions[firstName].type)
                (_otherTypes ??= new()).TryAdd((firstName, definition.type, true), slot);
        }
    }

    internal ReadOnlySpan<AnimatorControllerParameter> Definitions => _definitions;

    internal int FindSlot<TKey>(TKey key, AnimatorControllerParameterType type)
    {
        int first = key switch
        {
            int hash => _byHash.GetValueOrDefault(hash, -1),
            string name => _byName.GetValueOrDefault(name, -1),
            _ => -1,
        };
        if (first < 0 || _definitions[first].type == type) return first;
        return _otherTypes?.GetValueOrDefault((first, type, key is string), -1) ?? -1;
    }
}

/// <summary>An original clip and the clip that replaces it, as the older <c>clips</c> property reports them.</summary>
public class AnimationClipPair
{
    public AnimationClip? originalClip;
    public AnimationClip? overrideClip;
    public AnimationClipPair() { }
}

/// <summary>
/// A controller that replaces some clips of another. The overrides are data: the original clips are those
/// the base controller lists, reading a clip gives its override or else the original, and an override of
/// null removes it. Clips the base controller does not list are ignored with a warning.
/// Parameters are inherited from the base controller.
/// </summary>
public sealed class AnimatorOverrideController : RuntimeAnimatorController
{
    private readonly Dictionary<AnimationClip, AnimationClip> _overrides = new(ReferenceEqualityComparer.Instance);

    public AnimatorOverrideController() { }
    public AnimatorOverrideController(RuntimeAnimatorController controller) => runtimeAnimatorController = controller;

    public RuntimeAnimatorController? runtimeAnimatorController
    {
        get => _baseController;
        set
        {
            _baseController = value;
            _revision++;
        }
    }
    private RuntimeAnimatorController? _baseController;
    private long _revision;
    public int overridesCount => Originals().Length;
    public override AnimationClip[] animationClips => Originals().Select(Effective).ToArray()!;

    public AnimationClip? this[string name]
    {
        // The name matches the base controller's state names, which for a nested
        // base are the ultimate originals' names. The listed clip for that state
        // may be the base controller's own override; resolve it through this
        // controller's overrides keyed on the listed clip.
        get => StateClipByName(name) is { } listed ? EffectiveListed(listed) : null;
        set
        {
            if (StateClipByName(name) is { } listed) Override(listed, value);
            else Debug.LogWarning($"AnimatorOverrideController has no clip named {name} to override.", this);
        }
    }

    private AnimationClip? StateClipByName(string name) =>
        runtimeAnimatorController?.StateClips().FirstOrDefault(state => state.Name == name).Clip;

    public AnimationClip? this[AnimationClip clip]
    {
        get => Array.IndexOf(Originals(), clip) >= 0 ? Effective(clip) : null;
        set
        {
            if (Array.IndexOf(Originals(), clip) >= 0) Override(clip, value);
            else Debug.LogWarning($"AnimatorOverrideController has no clip {clip?.name} to override.", this);
        }
    }

    [Obsolete("Use overridesCount, GetOverrides and ApplyOverrides instead.")]
    public AnimationClipPair[] clips
    {
        get => Originals().Select(o => new AnimationClipPair { originalClip = o, overrideClip = Replacement(o) }).ToArray();
        set
        {
            ArgumentNullException.ThrowIfNull(value);
            ApplyOverrides(value.Select(p => new KeyValuePair<AnimationClip, AnimationClip>(p.originalClip!, p.overrideClip!)).ToList());
        }
    }

    /// <summary>Replaces the list's content with each original clip and its override, or null where there is none.</summary>
    public void GetOverrides(List<KeyValuePair<AnimationClip, AnimationClip>> overrides)
    {
        ArgumentNullException.ThrowIfNull(overrides);
        overrides.Clear();
        foreach (var original in Originals()) overrides.Add(new(original, Replacement(original)!));
    }

    public void ApplyOverrides(IList<KeyValuePair<AnimationClip, AnimationClip>> overrides)
    {
        ArgumentNullException.ThrowIfNull(overrides);
        foreach (var pair in overrides) this[pair.Key] = pair.Value;
    }

    internal override ParameterTable Parameters => runtimeAnimatorController?.Parameters ?? ParameterTable.Empty;
    internal override bool HasPlaybackData => runtimeAnimatorController?.HasPlaybackData ?? false;

    /// <summary>Own changes plus the base controller's identity and its effective clips, so a
    /// change to either side re-registers this controller. The base revision is folded in
    /// before the own counter, so changing the base and then overriding back still differs.
    /// The state names are folded in again from StateClips, so renaming a clip's state
    /// re-registers through this controller.</summary>
    internal override long RegistrationRevision
    {
        get
        {
            long total = runtimeAnimatorController is { } baseController ? baseController.RegistrationRevision : 0L;
            foreach (var clip in animationClips)
            {
                total = total * 31 + clip.GetInstanceID();
                total = total * 31 + clip.Revision;
            }
            foreach (var (name, _) in StateClips()) total = total * 31 + Animator.StringToHash(name);
            return total * 31 + _revision;
        }
    }

    /// <summary>State names come from the base controller's original clips, while the clip
    /// played is the effective one, through nested overrides as well.</summary>
    internal override (string Name, AnimationClip Clip)[] StateClips()
    {
        if (runtimeAnimatorController is AnimatorOverrideController nested)
        {
            // Originals() lists the same states in the same order, with the
            // nested controller's effective clips. Key each override on the
            // listed clip so the outermost override wins.
            var originals = Originals();
            var baseStates = nested.StateClips();
            return baseStates.Select((state, i) => (state.Name, i < originals.Length ? Effective(originals[i]) : state.Clip)).ToArray();
        }
        return Originals().Select(original => (original.name, Effective(original))).ToArray();
    }

    private AnimationClip EffectiveListed(AnimationClip listed) =>
        _overrides.GetValueOrDefault(listed) ?? listed;

    private AnimationClip[] Originals() => runtimeAnimatorController?.animationClips ?? [];
    private AnimationClip? Replacement(AnimationClip original) => _overrides.GetValueOrDefault(original);
    private AnimationClip Effective(AnimationClip original) => Replacement(original) ?? original;

    private void Override(AnimationClip original, AnimationClip? replacement)
    {
        if (replacement is null) _overrides.Remove(original);
        else _overrides[original] = replacement;
        _revision++;
    }
}

/// <summary>A controller parameter definition, with its name, hash, type and authored default.</summary>
public class AnimatorControllerParameter
{

    public AnimatorControllerParameter() { }

    public string name { get; } = "";
    public int nameHash { get; }
    public AnimatorControllerParameterType type { get; set; }
    public float defaultFloat { get; set; }
    public int defaultInt { get; set; }
    public bool defaultBool { get; set; }

    internal AnimatorControllerParameter(string name, int nameHash, AnimatorControllerParameterType type)
    {
        this.name = name;
        this.nameHash = nameHash;
        this.type = type;
    }

    internal AnimatorControllerParameter Copy() => (AnimatorControllerParameter)MemberwiseClone();

    public override bool Equals(object? o) => o is AnimatorControllerParameter other
        && other.name == name && other.nameHash == nameHash && other.type == type && other.defaultFloat.Equals(defaultFloat)
        && other.defaultInt == defaultInt && other.defaultBool == defaultBool;

    public override int GetHashCode() => name.GetHashCode();
}
