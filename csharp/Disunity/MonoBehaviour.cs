using Disunity.Hosting;

namespace UnityEngine;

/// <summary>Script methods are bound by name; native state owns message eligibility.</summary>
public abstract class MonoBehaviour : Behaviour
{
    private PresentationCache<bool> _enabledObservation;

    private protected override unsafe bool EnabledState
    {
        get
        {
            var identity = Disunity.Hosting.DisunityHost.ScriptIdentity(this);
            var stamp = PresentationReadCache.Current(gameObject, PresentationReadRevision.Enabled);
            return _enabledObservation.TryRead(stamp, out var enabled, identity) ? enabled : _enabledObservation.Store(stamp, ReadEnabled(identity), identity);
        }
        set
        {
            Disunity.Native.DisunityAdvance work;
            Disunity.Hosting.DisunityHost.ThrowIfError(Disunity.Native.NativeBindings.disunity_script_set_enabled(Disunity.Hosting.DisunityHost.WorldHandle,
                Disunity.Hosting.DisunityHost.ScriptIdentity(this), value ? 1u : 0u, &work));
            Disunity.Hosting.DisunityHost.Drain(work);
        }
    }

    internal unsafe bool IsActiveAndEnabled
    {
        get
        {
            uint value;
            var identity = Disunity.Hosting.DisunityHost.ScriptIdentity(this);
            PresentationReadInstrumentation.Record(PresentationReadKind.ScriptEnabled);
            Disunity.Hosting.DisunityHost.ThrowIfError(Disunity.Native.NativeBindings.disunity_script_active_and_enabled(
                Disunity.Hosting.DisunityHost.WorldHandle, identity, &value));
            return value == 1;
        }
    }

    private unsafe bool ReadEnabled(ulong identity)
    {
        uint value;
        Disunity.Hosting.PresentationReadInstrumentation.Record(Disunity.Hosting.PresentationReadKind.ScriptEnabled);
        Disunity.Hosting.DisunityHost.ThrowIfError(Disunity.Native.NativeBindings.disunity_script_enabled(
            Disunity.Hosting.DisunityHost.WorldHandle, identity, &value));
        return value == 1;
    }

    /// <summary>Stored: the engine draws no OnGUI layer. Defaults to true.</summary>
    public bool useGUILayout { get; set; } = true;

    /// <summary>Starts the coroutine, or logs an error and returns null when this script is inactive or being torn down
    /// (the engine's choice: the caller carries on).</summary>
    public Coroutine? StartCoroutine(System.Collections.IEnumerator iterator) => Disunity.Hosting.DisunityHost.StartCoroutine(this, iterator);
    public void StopCoroutine(Coroutine routine) => Disunity.Hosting.DisunityHost.StopCoroutine(this, routine);
    public void StopCoroutine(System.Collections.IEnumerator iterator) => Disunity.Hosting.DisunityHost.StopCoroutine(this, iterator);
    public void StopAllCoroutines() => Disunity.Hosting.DisunityHost.StopAllCoroutines(this);
}
