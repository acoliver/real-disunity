using Disunity.Native;
using UnityEngine;

namespace Disunity.Hosting;

public static partial class DisunityHost
{
    /// <summary>The message the native scheduler sends after animator evaluation.</summary>
    private const uint AnimatorBehavioursMessage = 13;

    /// <summary>The message the native scheduler sends the delayed-tasks identity each frame.</summary>
    private const uint DelayedTasksMessage = 14;

    /// <summary>The message the same identity gets after the scripts' LateUpdate, which raises the canvas events.</summary>
    private const uint WillRenderMessage = 15;

    private static UnitySynchronizationContext? _mainThreadContext;
    private static SynchronizationContext? _previousContext;
    private static ulong _delayedTasks;

    /// <summary>The player loop's phases that run before the frame's scripts, in order.</summary>
    private static readonly Type[] LoopBeforeScripts =
    [
        typeof(global::UnityEngine.PlayerLoop.Initialization), typeof(global::UnityEngine.PlayerLoop.EarlyUpdate),
        typeof(global::UnityEngine.PlayerLoop.PreUpdate),
    ];
    private static int _mainThread = Environment.CurrentManagedThreadId;

    /// <summary>Whether the caller runs on the thread that loaded the world.</summary>
    internal static bool OnMainThread => Environment.CurrentManagedThreadId == _mainThread;

    /// <summary>Throws for state Unity restricts to the main thread (shader globals, the render texture pool and
    /// the active render texture, the built-in textures), which the engine keeps without locks.</summary>
    internal static void RequireMainThread(string what)
    {
        if (!OnMainThread) throw new InvalidOperationException($"{what} can only be used from the main thread");
    }

    /// <summary>Installs the main thread's synchronization context for the loaded world and has
    /// the native scheduler run its work each frame.</summary>
    private static void InstallMainThreadContext()
    {
        _delayedTasks = checked(_nextScript++);
        ThrowIfError(NativeBindings.disunity_world_delayed_tasks(WorldHandle, _delayedTasks, 1));
        _mainThread = Environment.CurrentManagedThreadId;
        _previousContext = SynchronizationContext.Current;
        _mainThreadContext = new UnitySynchronizationContext();
        SynchronizationContext.SetSynchronizationContext(_mainThreadContext);
    }

    /// <summary>Restores the context the thread had before the world loaded. Work still queued
    /// is dropped with the world, and threads waiting in <c>Send</c> are released with an
    /// error.</summary>
    private static void RemoveMainThreadContext()
    {
        if (_mainThreadContext is null) return;
        _mainThreadContext.Close();
        if (ReferenceEquals(SynchronizationContext.Current, _mainThreadContext))
            SynchronizationContext.SetSynchronizationContext(_previousContext);
        _mainThreadContext = null;
        _previousContext = null;
    }

    /// <summary>Queues work for the next frame's delayed tasks; false when no world is loaded.</summary>
    internal static bool PostToMainThread(Action work)
    {
        if (_mainThreadContext is not { } context) return false;
        context.Post(_ => work(), null);
        return true;
    }

    /// <summary>Whether a native callback is the delayed-tasks phase, which it then runs.</summary>
    private static bool DispatchDelayedTasks(ulong identity, uint message)
    {
        if (identity != _delayedTasks) return false;
        switch (message)
        {
            case AnimatorBehavioursMessage:
                AnimatorBehaviours.Evaluate();
                return true;
            case DelayedTasksMessage:
                _mainThreadContext?.Execute();
                global::UnityEngine.LowLevel.PlayerLoop.Run(typeof(global::UnityEngine.PlayerLoop.Update));
                return true;
            case WillRenderMessage:
                global::UnityEngine.LowLevel.PlayerLoop.Run(typeof(global::UnityEngine.PlayerLoop.PreLateUpdate));
                // Here and not in RaiseWillRender, which Canvas.ForceUpdateCanvases also calls.
                ParticleSystem.StepFrame();
                ParticleSystemRenderer.BuildFrame();
                Canvas.RaiseWillRender();
                StoreChangedMeshes();
                return true;
            default: return false;
        }
    }
}
