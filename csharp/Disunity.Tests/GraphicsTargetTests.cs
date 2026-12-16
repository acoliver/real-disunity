using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;
using static GraphicsTestSupport;

/// <summary>Graphics.SetRenderTarget preserves target-buffer state and records direct render-buffer bindings.</summary>
internal static class GraphicsTargetTests
{
    [ManagedTest("GraphicsTargetTests.Run", Library = LibraryUse.Before, TypedGraphics = true, InFullRun = true, Order = 198)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            EachOverloadSetsAndClearsTheActiveTexture();
            MipLevelAndDepthSliceAreChecked();
            EveryArgumentCountIsItsOwnMethod();
            DirectBuffersRecordTargetsAndExposeTheActiveBuffers();
            SetupBindingsRecordValidatedTargetsAndOwnTheirArrays();
            InvalidSetupsLeaveTheBindingAndWorldUntouched();
            InvalidBuffersLeaveTheBindingAndWorldUntouched();
            BufferBindingsResetWhenReplacedOrReleased();
            ActiveBufferStateIsOwnedAndResetByThePublicActiveSetter();
            MainThreadAndUnloadedHostBehavior();
            Console.WriteLine("PASS: direct and setup SetRenderTarget calls record validated targets and maintain active target state");
        }
        finally
        {
            DisunityHost.UnloadWorld();
        }
    }

    private static RenderTexture Volume() => new(new RenderTextureDescriptor(8, 8, RenderTextureFormat.ARGB32, 0, 4)
    {
        dimension = TextureDimension.Tex2DArray, volumeDepth = 3, useMipMap = true, autoGenerateMips = false,
    });

    private static void EachOverloadSetsAndClearsTheActiveTexture()
    {
        var target = Volume();
        var calls = new Action[]
        {
            () => Graphics.SetRenderTarget(target),
            () => Graphics.SetRenderTarget(target, 1),
            () => Graphics.SetRenderTarget(target, 1, CubemapFace.Unknown),
            () => Graphics.SetRenderTarget(target, 1, CubemapFace.PositiveX, 2),
        };
        foreach (var call in calls)
        {
            RenderTexture.active = null;
            call();
            Expect.That(ReferenceEquals(RenderTexture.active, target), "the target becomes active");
            Expect.That(target.IsCreated(), "and is created");
            Graphics.SetRenderTarget(null!);
            Expect.That(RenderTexture.active == null, "null restores the screen");
        }
        Graphics.SetRenderTarget(target, 2);
        Graphics.SetRenderTarget(null!, 5, CubemapFace.Unknown, 9);
        Expect.That(RenderTexture.active == null, "the engine does not check a mip level or slice when restoring the screen");
    }

    private static void MipLevelAndDepthSliceAreChecked()
    {
        var target = Volume();
        RenderTexture.active = null;
        Throws<ArgumentException>(() => Graphics.SetRenderTarget(target, 4), "a mip level past the chain", "mip level 4", "0 to 3");
        Throws<ArgumentException>(() => Graphics.SetRenderTarget(target, -1), "a negative mip level", "mip level -1");
        Throws<ArgumentException>(() => Graphics.SetRenderTarget(target, 0, CubemapFace.Unknown, 3), "a slice past the depth", "depth slice 3", "0 to 2");
        Throws<ArgumentException>(() => Graphics.SetRenderTarget(target, 0, CubemapFace.Unknown, -1), "a negative slice", "depth slice -1");
        Expect.That(RenderTexture.active == null, "a rejected call leaves the active texture alone");
        var plain = new RenderTexture(4, 4, 0);
        Graphics.SetRenderTarget(plain);
        Throws<ArgumentException>(() => Graphics.SetRenderTarget(plain, 1), "a texture without mips has one level", "mip level 1", "0 to 0");
        Throws<ArgumentException>(() => Graphics.SetRenderTarget(plain, 0, CubemapFace.Unknown, 1), "a 2D texture has one slice", "depth slice 1");
        RenderTexture.active = null;
    }

    private static void EveryArgumentCountIsItsOwnMethod()
    {
        var overloads = typeof(Graphics).GetMethods().Where(method => method.Name == "SetRenderTarget").ToArray();
        var singleColor = overloads.Where(method => method.GetParameters()[0].ParameterType == typeof(RenderBuffer));
        Expect.That(singleColor.All(method => method.GetParameters()[0].Name == "colorBuffer"
            && method.GetParameters()[1].Name == "depthBuffer"),
            "single-buffer SetRenderTarget parameter names remain available to named callers");
        var multipleColors = overloads.Single(method => method.GetParameters()[0].ParameterType == typeof(RenderBuffer[]));
        Expect.Sequence(["colorBuffers", "depthBuffer"], multipleColors.GetParameters().Select(parameter => parameter.Name),
            "MRT SetRenderTarget parameter names remain available to named callers");

        var counts = typeof(Graphics).GetMethods().Where(method => method.Name == "SetRenderTarget" && method.GetParameters()[0].ParameterType == typeof(RenderTexture))
            .Select(method => method.GetParameters()).ToList();
        Expect.Sequence([1, 2, 3, 4], counts.Select(parameters => parameters.Length).Order(), "a compiled call finds the overload of its argument count");
        Expect.That(counts.All(parameters => parameters.All(parameter => !parameter.IsOptional)), "no overload relies on optional parameters");
    }

    private static void DirectBuffersRecordTargetsAndExposeTheActiveBuffers()
    {
        var first = new RenderTexture(8, 8, 24);
        var second = new RenderTexture(8, 8, 24);
        var depth = new RenderTexture(8, 8, 24);
        var bindings = new (Action Call, string Expected)[]
        {
            (() => Graphics.SetRenderTarget(first.colorBuffer, depth.depthBuffer),
                $"SetRenderTarget colors=[Render:{first.WorldId}] depth=Render:{depth.WorldId} mip=0 face=-1 slice=0"),
            (() => Graphics.SetRenderTarget(first.colorBuffer, depth.depthBuffer, 2),
                $"SetRenderTarget colors=[Render:{first.WorldId}] depth=Render:{depth.WorldId} mip=2 face=-1 slice=0"),
            (() => Graphics.SetRenderTarget(first.colorBuffer, depth.depthBuffer, 1, CubemapFace.PositiveX),
                $"SetRenderTarget colors=[Render:{first.WorldId}] depth=Render:{depth.WorldId} mip=1 face=0 slice=0"),
            (() => Graphics.SetRenderTarget(first.colorBuffer, depth.depthBuffer, 1, CubemapFace.NegativeZ, 3),
                $"SetRenderTarget colors=[Render:{first.WorldId}] depth=Render:{depth.WorldId} mip=1 face=5 slice=3"),
        };
        foreach (var (call, expected) in bindings)
        {
            GraphicsProbe.Take();
            call();
            Expect.Sequence([expected], GraphicsProbe.Take(), "the actual world receives the direct target record");
            Expect.Equal(first.colorBuffer, Graphics.activeColorBuffer, "activeColorBuffer follows the first color");
            Expect.Equal(depth.depthBuffer, Graphics.activeDepthBuffer, "activeDepthBuffer follows the explicit depth");
            Expect.That(ReferenceEquals(RenderTexture.active, first), "RenderTexture.active follows the first color");
        }

        Graphics.SetRenderTarget(new[] { first.colorBuffer, second.colorBuffer }, depth.depthBuffer);
        Expect.Sequence([$"SetRenderTarget colors=[Render:{first.WorldId},Render:{second.WorldId}] depth=Render:{depth.WorldId} mip=0 face=-1 slice=0"],
            GraphicsProbe.Take(), "MRT colors retain order");
        Expect.Equal(first.colorBuffer, Graphics.activeColorBuffer, "active color is the first MRT buffer");
        Expect.Equal(depth.depthBuffer, Graphics.activeDepthBuffer, "MRT depth is active");
        Expect.That(ReferenceEquals(RenderTexture.active, first), "RenderTexture.active is the first MRT color");

        Graphics.SetRenderTarget(first.colorBuffer, default);
        Expect.Sequence([$"SetRenderTarget colors=[Render:{first.WorldId}] depth=- mip=0 face=-1 slice=0"],
            GraphicsProbe.Take(), "an all-zero depth buffer has no separate depth token");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "no explicit depth buffer is active");
        Graphics.SetRenderTarget(first);
        Expect.That(ReferenceEquals(RenderTexture.active, first), "whole texture binding remains supported");
        Graphics.SetRenderTarget(null!);
        Expect.That(RenderTexture.active is null, "null restores the screen");
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "null clears active color buffer state");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "null clears active depth buffer state");
    }

    private static void SetupBindingsRecordValidatedTargetsAndOwnTheirArrays()
    {
        var first = Volume();
        var second = Volume();
        var depth = Volume();
        var colors = new[] { first.colorBuffer, second.colorBuffer };
        var setup = new RenderTargetSetup(colors, depth.depthBuffer, 1, CubemapFace.NegativeZ, 2);
        GraphicsProbe.Take();
        Graphics.SetRenderTarget(setup: setup);
        colors[0] = default;
        colors[1] = default;
        setup.colorLoad[0] = RenderBufferLoadAction.Clear;
        Expect.Sequence([$"SetRenderTarget colors=[Render:{first.WorldId},Render:{second.WorldId}] depth=Render:{depth.WorldId} mip=1 face=5 slice=2"],
            GraphicsProbe.Take(), "setup records the copied ordered targets and subresource metadata");
        Expect.Equal(first.colorBuffer, Graphics.activeColorBuffer, "active color uses the first copied target");
        Expect.Equal(depth.depthBuffer, Graphics.activeDepthBuffer, "active depth uses the copied setup depth");
        Expect.That(ReferenceEquals(RenderTexture.active, first), "setup activates its first color");
        second.Release();
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "releasing a setup-bound secondary color clears active buffers");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "releasing a setup-bound color clears its depth binding");

        var noDepth = new RenderTargetSetup(first.colorBuffer, default);
        Graphics.SetRenderTarget(noDepth);
        Expect.Sequence([$"SetRenderTarget colors=[Render:{first.WorldId}] depth=- mip=0 face=-1 slice=0"],
            GraphicsProbe.Take(), "default depth is omitted");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "default depth leaves no active depth");
    }

    private static void InvalidSetupsLeaveTheBindingAndWorldUntouched()
    {
        var active = new RenderTexture(8, 8, 24);
        var next = new RenderTexture(8, 8, 24);
        var depth = new RenderTexture(8, 8, 24);
        var staleTexture = new RenderTexture(8, 8, 24);
        var stale = staleTexture.colorBuffer;
        UnityEngine.Object.DestroyImmediate(staleTexture);
        Graphics.SetRenderTarget(active.colorBuffer, depth.depthBuffer);
        var activeColor = Graphics.activeColorBuffer;
        var activeDepth = Graphics.activeDepthBuffer;
        GraphicsProbe.Take();

        void Reject<T>(RenderTargetSetup setup, string name, string fragment) where T : Exception
        {
            Throws<T>(() => Graphics.SetRenderTarget(setup), name, fragment);
            Expect.Equal(activeColor, Graphics.activeColorBuffer, $"{name} preserves active color");
            Expect.Equal(activeDepth, Graphics.activeDepthBuffer, $"{name} preserves active depth");
            Expect.That(ReferenceEquals(RenderTexture.active, active), $"{name} preserves active texture");
            Expect.That(!next.IsCreated(), $"{name} leaves the proposed color uncreated");
            Expect.Equal(0, GraphicsProbe.Take().Length, $"{name} records no partial world work");
        }

        Reject<ArgumentNullException>(default, "null colors", "setup.color");
        Reject<ArgumentNullException>(new(next.colorBuffer, default) { colorLoad = null! }, "null load actions", "setup.colorLoad");
        Reject<ArgumentNullException>(new(next.colorBuffer, default) { colorStore = null! }, "null store actions", "setup.colorStore");
        Reject<ArgumentException>(new(Array.Empty<RenderBuffer>(), default), "empty colors", "one to eight");
        Reject<ArgumentException>(new(new RenderBuffer[9], default), "too many colors", "one to eight");
        Reject<ArgumentException>(new(next.colorBuffer, default) { colorLoad = [] }, "missing load action", "color buffer count");
        Reject<ArgumentException>(new(next.colorBuffer, default) { colorStore = [] }, "missing store action", "color buffer count");
        Reject<ArgumentException>(new([next.colorBuffer, stale], default), "stale second color", "not a live render texture");
        Reject<ArgumentOutOfRangeException>(new(next.colorBuffer, default, -1), "negative mip", "mipLevel");
        Reject<ArgumentOutOfRangeException>(new(next.colorBuffer, default) { depthSlice = -1 }, "negative slice", "depthSlice");

        var clear = new RenderTargetSetup([next.colorBuffer, active.colorBuffer], default);
        clear.colorLoad[1] = RenderBufferLoadAction.Clear;
        Reject<NotSupportedException>(clear, "later color clear", "color buffer 1");
        var resolve = new RenderTargetSetup([next.colorBuffer, active.colorBuffer], default);
        resolve.colorStore[1] = RenderBufferStoreAction.Resolve;
        Reject<NotSupportedException>(resolve, "later color resolve", "color buffer 1");
        Reject<NotSupportedException>(new(next.colorBuffer, depth.depthBuffer) { depthLoad = RenderBufferLoadAction.DontCare },
            "depth dont-care load", "depth buffer");
        Reject<NotSupportedException>(new(next.colorBuffer, depth.depthBuffer) { depthStore = RenderBufferStoreAction.DontCare },
            "depth dont-care store", "depth buffer");
        Reject<NotSupportedException>(new(next.colorBuffer, default) { depthStore = RenderBufferStoreAction.StoreAndResolve },
            "default depth store and resolve", "depth buffer");
        Reject<ArgumentOutOfRangeException>(new(next.colorBuffer, default, 0, (CubemapFace)6), "invalid face", "face");
    }

    private static void InvalidBuffersLeaveTheBindingAndWorldUntouched()
    {
        var color = new RenderTexture(8, 8, 24);
        var depth = new RenderTexture(8, 8, 24);
        var wrong = new RenderTexture(8, 8, 24);
        var sizedWrong = new RenderTexture(9, 8, 24);
        var sizedDepth = new RenderTexture(9, 8, 24);
        Graphics.SetRenderTarget(color.colorBuffer, depth.depthBuffer);
        var activeColor = Graphics.activeColorBuffer;
        var activeDepth = Graphics.activeDepthBuffer;
        GraphicsProbe.Take();
        var staleTexture = new RenderTexture(8, 8, 24);
        var stale = staleTexture.colorBuffer;
        UnityEngine.Object.DestroyImmediate(staleTexture);
        var forged = wrong.colorBuffer;
        forged.m_BufferPtr += 2;
        var ownerless = new RenderBuffer { m_BufferPtr = new IntPtr(99) };
        var invalid = new (string Name, Action Call)[]
        {
            ("default color", () => Graphics.SetRenderTarget(default(RenderBuffer), depth.depthBuffer)),
            ("depth in color slot", () => Graphics.SetRenderTarget(depth.depthBuffer, wrong.depthBuffer)),
            ("color in depth slot", () => Graphics.SetRenderTarget(wrong.colorBuffer, depth.colorBuffer)),
            ("empty color set", () => Graphics.SetRenderTarget(Array.Empty<RenderBuffer>(), depth.depthBuffer)),
            ("duplicate color", () => Graphics.SetRenderTarget([wrong.colorBuffer, wrong.colorBuffer], depth.depthBuffer)),
            ("too many colors", () => Graphics.SetRenderTarget(new RenderBuffer[9], depth.depthBuffer)),
            ("ownerless depth", () => Graphics.SetRenderTarget(wrong.colorBuffer, ownerless)),
            ("forged color", () => Graphics.SetRenderTarget(forged, depth.depthBuffer)),
            ("stale color", () => Graphics.SetRenderTarget(stale, depth.depthBuffer)),
            ("mismatched color sizes", () => Graphics.SetRenderTarget(new[] { wrong.colorBuffer, sizedWrong.colorBuffer }, depth.depthBuffer)),
            ("mismatched depth size", () => Graphics.SetRenderTarget(wrong.colorBuffer, sizedDepth.depthBuffer)),
            ("later invalid MRT color", () => Graphics.SetRenderTarget([wrong.colorBuffer, default], depth.depthBuffer)),
        };
        foreach (var (name, call) in invalid)
        {
            Expect.Catch<ArgumentException>(call, name);
            Expect.Equal(activeColor, Graphics.activeColorBuffer, $"{name} preserves active color");
            Expect.Equal(activeDepth, Graphics.activeDepthBuffer, $"{name} preserves active depth");
            Expect.That(ReferenceEquals(RenderTexture.active, color), $"{name} preserves RenderTexture.active");
            Expect.Equal(0, GraphicsProbe.Take().Length, $"{name} records no partial world work");
        }
        Graphics.SetRenderTarget(null!);
    }

    private static void MainThreadAndUnloadedHostBehavior()
    {
        var color = new RenderTexture(8, 8, 24);
        var depth = new RenderTexture(8, 8, 24);
        Graphics.SetRenderTarget(color.colorBuffer, depth.depthBuffer);
        var previousColor = Graphics.activeColorBuffer;
        var previousDepth = Graphics.activeDepthBuffer;
        var offThread = Task.Run(() =>
        {
            try { Graphics.SetRenderTarget(color.colorBuffer, depth.depthBuffer); }
            catch (Exception error) { return error; }
            return null;
        }).GetAwaiter().GetResult();
        Expect.That(offThread is InvalidOperationException && offThread.Message.Contains("main thread", StringComparison.Ordinal),
            "direct target changes are restricted to the host main thread");
        Expect.Equal(previousColor, Graphics.activeColorBuffer, "an off-thread call preserves active color");
        Expect.Equal(previousDepth, Graphics.activeDepthBuffer, "an off-thread call preserves active depth");

        DisunityHost.UnloadWorld();
        var unloaded = Expect.Catch<InvalidOperationException>(() => Graphics.SetRenderTarget(color.colorBuffer, depth.depthBuffer), "an unloaded host");
        Expect.That(unloaded.Message.Contains("no world is loaded", StringComparison.Ordinal), "the unloaded host error identifies the missing world");
        Expect.Equal(previousColor, Graphics.activeColorBuffer, "an unloaded-host call preserves active color");
        Expect.Equal(previousDepth, Graphics.activeDepthBuffer, "an unloaded-host call preserves active depth");
        DisunityHost.LoadWorld();
        Graphics.SetRenderTarget(null!);
    }

    private static void BufferBindingsResetWhenReplacedOrReleased()
    {
        var first = new RenderTexture(8, 8, 24);
        var second = new RenderTexture(8, 8, 24);
        var depth = new RenderTexture(8, 8, 24);
        Graphics.SetRenderTarget(new[] { first.colorBuffer, second.colorBuffer }, depth.depthBuffer);
        Graphics.SetRenderTarget(second);
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "whole texture replacement clears buffer state");
        Expect.That(ReferenceEquals(RenderTexture.active, second), "whole texture replacement activates the whole target");
        Graphics.SetRenderTarget(new[] { first.colorBuffer, second.colorBuffer }, depth.depthBuffer);
        second.Release();
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "releasing a non-first active color clears the binding");
        Expect.That(ReferenceEquals(RenderTexture.active, first), "releasing a non-first color keeps the surviving first texture active");
        var destroyedColor = new RenderTexture(8, 8, 24);
        Graphics.SetRenderTarget(new[] { first.colorBuffer, destroyedColor.colorBuffer }, depth.depthBuffer);
        UnityEngine.Object.DestroyImmediate(destroyedColor);
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "destroying a non-first color clears the binding");
        Expect.That(ReferenceEquals(RenderTexture.active, first), "destroying a non-first color keeps the surviving first texture active");

        Graphics.SetRenderTarget(new[] { first.colorBuffer, second.colorBuffer }, depth.depthBuffer);
        depth.Release();
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "releasing active depth clears color binding state");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "releasing active depth clears depth binding state");
        var destroyedDepth = new RenderTexture(8, 8, 24);
        Graphics.SetRenderTarget(first.colorBuffer, destroyedDepth.depthBuffer);
        UnityEngine.Object.DestroyImmediate(destroyedDepth);
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "destroying the active depth clears color binding state");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "destroying the active depth clears depth binding state");
        Graphics.SetRenderTarget(first.colorBuffer, default);
        first.Release();
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "releasing the active primary color clears its binding");
        Expect.That(RenderTexture.active is null, "releasing active primary color clears active texture state");
        Graphics.SetRenderTarget(first.colorBuffer, default);
        UnityEngine.Object.DestroyImmediate(first);
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "destroying the active primary color clears its binding");
        Expect.That(RenderTexture.active is null, "destroying active primary color clears active texture state");
    }

    private static void ActiveBufferStateIsOwnedAndResetByThePublicActiveSetter()
    {
        var first = new RenderTexture(8, 8, 24);
        var second = new RenderTexture(8, 8, 24);
        var depth = new RenderTexture(8, 8, 24);
        var colors = new[] { first.colorBuffer, second.colorBuffer };
        Graphics.SetRenderTarget(colors, depth.depthBuffer);
        colors[0] = default;
        colors[1] = default;
        Expect.Equal(first.colorBuffer, Graphics.activeColorBuffer, "active MRT state does not retain the caller's mutable array");
        Expect.Equal(depth.depthBuffer, Graphics.activeDepthBuffer, "active depth state is preserved independently of caller input");
        second.Release();
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "releasing a copied secondary color invalidates the MRT binding");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "invalidating MRT clears its separate depth binding");

        Graphics.SetRenderTarget(first.colorBuffer, depth.depthBuffer);
        RenderTexture.active = second;
        Expect.That(ReferenceEquals(RenderTexture.active, second), "direct active assignment selects its texture");
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "direct active assignment clears direct color state");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "direct active assignment clears direct depth state");
        Graphics.SetRenderTarget(first.colorBuffer, depth.depthBuffer);
        RenderTexture.active = null;
        Expect.That(RenderTexture.active is null, "direct null assignment selects the screen");
        Expect.Equal(default(RenderBuffer), Graphics.activeColorBuffer, "direct null assignment clears direct color state");
        Expect.Equal(default(RenderBuffer), Graphics.activeDepthBuffer, "direct null assignment clears direct depth state");
    }
}
