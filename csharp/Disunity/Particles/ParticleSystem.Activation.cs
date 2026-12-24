using Disunity.Hosting;

namespace UnityEngine;

/// <summary>An inactive object stops and clears its system; play on awake controls whether activation starts it.</summary>
public sealed partial class ParticleSystem
{
    // Whether the object was active in the hierarchy when last looked at. A clone does not copy it.
    private bool _seenActive;

    // A spare list for the walk. A walk takes it while it runs, because starting a system can log and a log handler
    // is game code that may activate objects.
    [ThreadStatic] private static List<ParticleSystem>? _activated;

    /// <summary>A system added to an already active object has seen it active, so it does not start.</summary>
    internal void ObserveAttachment() => _seenActive = gameObject.activeInHierarchy;

    /// <summary>Call after the activity of <paramref name="root"/> or its parent changed, before callbacks run.</summary>
    internal static void ActivationChanged(GameObject root)
    {
        // Most worlds have no particle system, and then an activation does not walk the subtree.
        if (!DisunityHost.NativeComponentsOf<ParticleSystem>().Any()) return;
        var systems = _activated ?? [];
        _activated = null;
        root.GetComponentsInChildren(true, systems);
        foreach (var system in systems) system.ObserveActivity();
        systems.Clear();
        _activated = systems;
    }

    /// <summary>Call after a construction publishes its objects, before callbacks run. It looks at every system once,
    /// where a walk from each constructed object would visit a deep hierarchy repeatedly.</summary>
    internal static void ObjectsPublished()
    {
        foreach (var system in DisunityHost.NativeComponentsOf<ParticleSystem>()) system.ObserveActivity();
    }

    private void ObserveActivity()
    {
        var active = gameObject.activeInHierarchy;
        if (active == _seenActive) return;
        _seenActive = active;
        if (!active)
        {
            _state = PlayState.Stopped;
            _particles.Clear();
            return;
        }
        if (main.playOnAwake) StartPlaying();
    }
}
