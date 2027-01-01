namespace UnityEngine;

/// <summary>A state a controller registers for playback: the clip it plays (or none),
/// its short-name and full-path hashes and its speed.</summary>
internal readonly record struct PlannedAnimatorState(AnimationClip? Clip, int ShortNameHash, int FullPathHash, float Speed, string Name = "", StateMachineBehaviour[]? Behaviours = null);

/// <summary>An Animator's controller. Planned controllers carry clips and parameter defaults.
/// Only script controllers currently supply states for playback.</summary>
public class RuntimeAnimatorController : Object
{
    public virtual AnimationClip[] animationClips => [];
    internal virtual ParameterTable Parameters => ParameterTable.Empty;
    internal virtual bool HasPlaybackData => true;

    /// <summary>What a world registration reads from this controller, used to tell whether the
    /// cached handle still matches the current data. Each state keeps its own clip identity,
    /// name and revision, so a swap with the same revision count still re-registers.</summary>
    internal virtual RegistrationFingerprint RegistrationFingerprint =>
        new(StateClips().Select(state => new RegistrationEntry(state.Clip, state.Name, state.Clip.Revision)).ToArray());

    internal virtual bool RegistrationChanged(RegistrationFingerprint stored) =>
        !RegistrationFingerprint.Equals(stored);

    /// <summary>The state names and clips a registration stores, paired by base clip name:
    /// plain controllers name states after their clips, overrides keep the base names.</summary>
    internal virtual (string Name, AnimationClip Clip)[] StateClips()
    {
        var clips = animationClips;
        return clips.Select(clip => (clip.name, clip)).ToArray();
    }

    /// <summary>The state bindings a controller registers with, when it carries them
    /// explicitly; otherwise one state per listed clip, named after the clip.</summary>
    internal virtual PlannedAnimatorState[] PlayStates() =>
        StateClips().Select(state => new PlannedAnimatorState(state.Clip,
            Animator.StringToHash(state.Name), Animator.StringToHash("Base Layer." + state.Name), 1f, state.Name)).ToArray();

    internal virtual int DefaultStateIndex(int stateCount) => 0;
}

/// <summary>One state in a registration snapshot: its clip, state name and revision.</summary>
internal readonly record struct RegistrationEntry(AnimationClip? Clip, string Name, long Revision);

/// <summary>A snapshot of what a registration reads: one entry per state with
/// its clip identity, name and revision, plus the base controller's snapshot
/// for overrides. Equality compares the entries directly, so two different
/// clips never collide.</summary>
internal sealed record class RegistrationFingerprint(RegistrationEntry[] States)
{
    internal RegistrationFingerprint? Base { get; init; }

    public bool Equals(RegistrationFingerprint? other)
    {
        if (other is null || other.States.Length != States.Length) return false;
        if (!Equals(Base, other.Base)) return false;
        for (var i = 0; i < States.Length; i++)
            if (!States[i].Equals(other.States[i])) return false;
        return true;
    }

    public override int GetHashCode()
    {
        var hash = new HashCode();
        hash.Add(Base);
        foreach (var state in States) hash.Add(state);
        return hash.ToHashCode();
    }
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
        PlannedAnimatorState[] states, int defaultState)
        : this(clips, definitions)
    {
        States = states;
        DefaultState = defaultState;
    }

    private readonly AnimationClip[] Clips;
    private readonly AnimatorControllerParameter[] Definitions;
    internal PlannedAnimatorState[] States { get; } = [];
    internal int DefaultState { get; }

    public override AnimationClip[] animationClips => (AnimationClip[])Clips.Clone();
    internal override ParameterTable Parameters => _parameters ??= new(Definitions);
    private ParameterTable? _parameters;
    internal override bool HasPlaybackData => States.Length != 0;

    internal override PlannedAnimatorState[] PlayStates() => States.Length == 0 ? base.PlayStates() : States;

    internal override int DefaultStateIndex(int stateCount) =>
        States.Length == 0 ? base.DefaultStateIndex(stateCount) : Math.Min(DefaultState, stateCount - 1);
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
            if (value is not null && ClosesCycle(value))
            {
                Debug.LogWarning($"AnimatorOverrideController.runtimeAnimatorController was ignored: assigning {value.name} would close a cycle.", this);
                return;
            }
            _baseController = value;
        }
    }

    /// <summary>True when walking the candidate's base chain reaches this controller,
    /// so assigning it as the base would close a cycle through the override chain.</summary>
    private bool ClosesCycle(RuntimeAnimatorController candidate)
    {
        for (var current = candidate; current is not null; current = (current as AnimatorOverrideController)?._baseController)
            if (ReferenceEquals(current, this)) return true;
        return false;
    }
    private RuntimeAnimatorController? _baseController;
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

    private AnimationClip? StateClipByName(string name)
    {
        // Match the state names the base controller reports, paired by
        // position with the clips it lists. A state whose name differs from
        // its clip's name (Stride bound to Walk) is found by the state name.
        var names = StateNames();
        var originals = Originals();
        for (var i = 0; i < names.Length && i < originals.Length; i++)
            if (names[i] == name) return originals[i];
        return null;
    }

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

    /// <summary>The base controller's states, with each non-null clip replaced by its
    /// effective clip, so clipless states, hashes and speeds survive the override.</summary>
    internal override PlannedAnimatorState[] PlayStates() =>
        runtimeAnimatorController is null ? [] : runtimeAnimatorController.PlayStates()
            .Select(state => state with { Clip = state.Clip is { } clip ? Effective(clip) : null }).ToArray();

    internal override int DefaultStateIndex(int stateCount) =>
        runtimeAnimatorController?.DefaultStateIndex(stateCount) ?? base.DefaultStateIndex(stateCount);

    /// <summary>The base controller's fingerprint plus the effective clips, so a
    /// change to either side re-registers this controller. Base changes fold
    /// through the base fingerprint, and StateClips carries the state names
    /// and effective clips, so renaming a clip's state re-registers too.</summary>
    internal override RegistrationFingerprint RegistrationFingerprint
    {
        get
        {
            var baseFingerprint = runtimeAnimatorController?.RegistrationFingerprint;
            var entries = StateClips()
                .Select(state => new RegistrationEntry(state.Clip, state.Name, state.Clip.Revision)).ToArray();
            return new RegistrationFingerprint(entries) { Base = baseFingerprint };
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

    /// <summary>The state names the string indexer matches: the base controller's
    /// state names, paired by position with the clips it lists. Plain
    /// controllers name states after their clips, planned ones carry the
    /// state names in their bindings, and nested overrides keep the ultimate
    /// base names.</summary>
    internal string[] StateNames()
    {
        if (runtimeAnimatorController is AnimatorOverrideController nested)
            return nested.StateNames();
        if (runtimeAnimatorController is PlannedAnimatorController planned && planned.States.Length != 0)
        {
            var originals = Originals();
            return planned.States.Select((state, i) =>
                state.Clip is not null && i < originals.Length && ReferenceEquals(state.Clip, originals[i])
                    ? state.Name
                    : "").ToArray();
        }
        return Originals().Select(original => original.name).ToArray();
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
