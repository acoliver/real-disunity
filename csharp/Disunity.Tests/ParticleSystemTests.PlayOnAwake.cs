using Disunity.Hosting;
using UnityEngine;

/// <summary>Play on awake: a system starts when its object goes from inactive to active in the hierarchy.</summary>
internal static partial class ParticleSystemTests
{
    private sealed class StopInAwake : MonoBehaviour
    {
        private void Awake() => GetComponent<ParticleSystem>()!.Stop();
    }

    private sealed class SeesPlaying : MonoBehaviour
    {
        public bool sawPlaying;

        private void OnEnable() => sawPlaying = GetComponent<ParticleSystem>()!.isPlaying;
    }

    private static void PlayOnAwake()
    {
        AConstructionStartsItsSystems();
        SetActiveStartsASystemOnce();
        AnAttachedSystemOnAnActiveObjectDoesNotStart();
        AnInstantiatedSystemStarts();
        ACloneStartsFresh();
        ActivationReachesDescendants();
        AMoveStartsASystemThatBecomesActive();
        ReactivationStartsAgainFromZero();
        WithoutPlayOnAwakeAnInactiveSystemStaysStopped();
        ALogHandlerMayActivateWhileSystemsStart();
    }

    private static void SetPlayOnAwake(ParticleSystem system, bool value)
    {
        var main = system.main;
        main.playOnAwake = value;
    }

    private static ParticleSystem InactiveSystem(bool playOnAwake = true)
    {
        var owner = new GameObject("asleep");
        owner.SetActive(false);
        var system = owner.AddComponent<ParticleSystem>();
        SetPlayOnAwake(system, playOnAwake);
        return system;
    }

    private static void Advance(ParticleSystem system) => system.Simulate(1.5f, false, false);

    private static void AConstructionStartsItsSystems()
    {
        using var construction = DisunityHost.BeginConstruction();
        var owner = construction.CreateGameObject();
        var system = owner.AddComponent<ParticleSystem>();
        var seen = owner.AddComponent<SeesPlaying>();
        var quiet = construction.CreateGameObject().AddComponent<ParticleSystem>();
        SetPlayOnAwake(quiet, false);
        var stopped = construction.CreateGameObject().AddComponent<ParticleSystem>();
        stopped.gameObject.AddComponent<StopInAwake>();
        Expect.That(system.isStopped, "a system in an open construction has not started");
        construction.Activate();
        Expect.That(system.isPlaying, "activating a construction starts a play on awake system");
        Expect.That(seen.sawPlaying, "a construction's system plays before OnEnable runs");
        Expect.That(quiet.isStopped, "activating a construction leaves a system without play on awake");
        Expect.That(stopped.isStopped, "Stop in Awake wins over play on awake in a construction");
    }

    private static void SetActiveStartsASystemOnce()
    {
        var system = InactiveSystem();
        var seen = system.gameObject.AddComponent<SeesPlaying>();
        Expect.That(system.isStopped, "a system added to an inactive object has not started");
        system.gameObject.SetActive(true);
        Expect.That(system.isPlaying, "SetActive(true) starts a play on awake system");
        Expect.That(seen.sawPlaying, "SetActive starts the system before OnEnable runs");
        Advance(system);
        system.gameObject.SetActive(true);
        Expect.Near(1.5f, system.time, "SetActive(true) on an active object keeps the time");
        system.Stop();
        system.gameObject.SetActive(true);
        Expect.That(system.isStopped, "SetActive(true) on an active object starts nothing");

        var quiet = InactiveSystem(false);
        quiet.gameObject.SetActive(true);
        Expect.That(quiet.isStopped, "SetActive(true) leaves a system without play on awake");

        var stopped = InactiveSystem();
        stopped.gameObject.AddComponent<StopInAwake>();
        stopped.gameObject.SetActive(true);
        Expect.That(stopped.isStopped, "Stop in Awake wins over play on awake on SetActive");
    }

    private static void AnAttachedSystemOnAnActiveObjectDoesNotStart()
    {
        var system = NewSystem();
        Expect.That(system.isStopped, "AddComponent on an active object does not start the system");
        system.gameObject.SetActive(true);
        Expect.That(system.isStopped, "SetActive(true) after AddComponent on an active object starts nothing");
    }

    private static void AnInstantiatedSystemStarts()
    {
        var source = NewSystem();
        source.gameObject.AddComponent<SeesPlaying>();
        var copy = CloneOf(source);
        Expect.That(copy.isPlaying, "Instantiate starts a play on awake system");
        Expect.That(copy.GetComponent<SeesPlaying>()!.sawPlaying, "a clone's system plays before OnEnable runs");
        Expect.That(source.isStopped, "Instantiate leaves the source stopped");

        source.gameObject.AddComponent<StopInAwake>();
        Expect.That(CloneOf(source).isStopped, "Stop in Awake wins over play on awake in a clone");

        var asleep = InactiveSystem();
        var sleeping = CloneOf(asleep);
        Expect.That(sleeping.isStopped, "an inactive clone has not started");
        sleeping.gameObject.SetActive(true);
        Expect.That(sleeping.isPlaying, "an inactive clone starts when it becomes active");

        var quiet = NewSystem();
        SetPlayOnAwake(quiet, false);
        Expect.That(CloneOf(quiet).isStopped, "Instantiate leaves a stopped system without play on awake");
    }

    private static void ExpectState(ParticleSystem system, (bool Playing, bool Paused) state, float time, string what)
    {
        Expect.That(system.isPlaying == state.Playing && system.isPaused == state.Paused,
            $"{what}: expected playing {state.Playing} and paused {state.Paused}, got {system.isPlaying} and {system.isPaused}");
        Expect.Near(time, system.time, $"{what}: time");
    }

    private static void ExpectFreshClone(ParticleSystem source, bool playing, string what)
    {
        var before = (source.isPlaying, source.isPaused, source.time, source.particleCount);
        var copy = CloneOf(source);
        ExpectState(copy, (playing, false), 0f, what);
        Expect.Equal(0, copy.particleCount, $"{what}: particles");
        Expect.Equal(before, (source.isPlaying, source.isPaused, source.time, source.particleCount), $"{what}: the source");
    }

    private static void ACloneStartsFresh()
    {
        var source = NewSystem();
        source.Play();
        Advance(source);
        Expect.That(source.particleCount > 0, "the source of the clones holds particles");
        ExpectFreshClone(source, true, "a clone of a playing system");
        source.Pause();
        ExpectFreshClone(source, true, "a clone of a paused system");
        source.Stop();
        ExpectFreshClone(source, true, "a clone of a stopped system");

        SetPlayOnAwake(source, false);
        ExpectFreshClone(source, false, "without play on awake a clone of a stopped system");
        source.Play();
        Advance(source);
        ExpectFreshClone(source, false, "without play on awake a clone of a playing system");
        source.Pause();
        ExpectFreshClone(source, false, "without play on awake a clone of a paused system");
    }

    private static void ActivationReachesDescendants()
    {
        var root = new GameObject("root");
        root.SetActive(false);
        var middle = new GameObject("middle");
        middle.transform.SetParent(root.transform, false);
        var awake = new GameObject("awake grandchild");
        awake.transform.SetParent(middle.transform, false);
        var reached = awake.AddComponent<ParticleSystem>();
        var off = InactiveSystem();
        off.transform.SetParent(middle.transform, false);
        root.SetActive(true);
        Expect.That(reached.isPlaying, "activating a parent starts a descendant's system");
        Expect.That(off.isStopped, "activating a parent leaves an inactive child stopped");
        off.gameObject.SetActive(true);
        Expect.That(off.isPlaying, "the inactive child starts when it becomes active");
    }

    private static void AMoveStartsASystemThatBecomesActive()
    {
        var asleep = new GameObject("asleep parent");
        asleep.SetActive(false);
        var (first, second) = (new GameObject("first parent"), new GameObject("second parent"));
        var carrier = new GameObject("carrier");
        carrier.transform.SetParent(asleep.transform, false);
        var child = new GameObject("carried");
        child.transform.SetParent(carrier.transform, false);
        var system = child.AddComponent<ParticleSystem>();
        carrier.transform.SetParent(first.transform, false);
        Expect.That(system.isPlaying, "moving from an inactive parent to an active one starts the system");
        Advance(system);
        carrier.transform.SetParent(second.transform, false);
        Expect.Near(1.5f, system.time, "moving between active parents keeps the time");
        system.Stop();
        carrier.transform.SetParent(first.transform, false);
        Expect.That(system.isStopped, "moving between active parents does not restart a stopped system");
        system.Play();
        Advance(system);
        carrier.transform.SetParent(asleep.transform, false);
        carrier.transform.SetParent(second.transform, false);
        ExpectState(system, (true, false), 0f, "moving to an inactive parent and back");
    }

    private static void ReactivationStartsAgainFromZero()
    {
        var system = NewSystem();
        system.Play();
        Advance(system);
        system.gameObject.SetActive(false);
        system.gameObject.SetActive(true);
        ExpectState(system, (true, false), 0f, "a playing system after inactive and active again");
        Advance(system);
        system.Pause();
        system.gameObject.SetActive(false);
        system.gameObject.SetActive(true);
        ExpectState(system, (true, false), 0f, "a paused system after inactive and active again");
    }

    /// <summary>A prewarm can log, and a handler of that log may activate objects during the activation walk.</summary>
    private static void ALogHandlerMayActivateWhileSystemsStart()
    {
        var root = new GameObject("logging parent");
        root.SetActive(false);
        var (first, second, other) = (InactiveSystem(), InactiveSystem(), InactiveSystem());
        var (main, emission) = (first.main, first.emission);
        main.prewarm = true;
        emission.rateOverDistance = 1f;
        foreach (var system in new[] { first, second })
        {
            system.transform.SetParent(root.transform, false);
            system.gameObject.SetActive(true);
        }
        Application.LogCallback activate = (_, _, _) => other.gameObject.SetActive(true);
        Application.logMessageReceived += activate;
        try { root.SetActive(true); }
        finally { Application.logMessageReceived -= activate; }
        Expect.That(first.isPlaying && second.isPlaying && other.isPlaying,
            "a log handler may activate objects while play on awake starts systems");
    }

    private static void WithoutPlayOnAwakeAnInactiveSystemStaysStopped()
    {
        var system = NewSystem();
        SetPlayOnAwake(system, false);
        system.Play();
        Advance(system);
        system.gameObject.SetActive(false);
        ExpectState(system, (false, false), 1.5f, "without play on awake a playing system going inactive");
        system.gameObject.SetActive(true);
        ExpectState(system, (false, false), 1.5f, "without play on awake a playing system after reactivation");
        system.Play();
        Advance(system);
        system.Pause();
        ExpectState(system, (false, true), 1.5f, "without play on awake a paused system before moving");
        var asleep = new GameObject("asleep parent");
        asleep.SetActive(false);
        system.transform.SetParent(asleep.transform, false);
        system.transform.SetParent(null, false);
        ExpectState(system, (false, false), 1.5f, "without play on awake a paused system after moving");
        system.gameObject.SetActive(false);
        system.gameObject.SetActive(true);
        ExpectState(system, (false, false), 1.5f, "without play on awake a stopped system after reactivation");
    }
}
