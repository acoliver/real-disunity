using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using static GraphicsTestSupport;

/// <summary>What a command buffer records and what reaches the world when it is executed, read back from the world's offscreen
/// list the way a host takes it.</summary>
internal static class CommandBufferExecutionTests
{
    [ManagedTest("CommandBufferExecutionTests.Run", Library = LibraryUse.Before, TypedGraphics = true, InFullRun = true, Order = 134)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            NothingReachesTheWorldUntilTheBufferIsExecuted();
            Console.WriteLine("PASS: a command buffer records in order, sends nothing to the world until executed, and Clear empties it");
            ExecutingTwiceDeliversTwice();
            Console.WriteLine("PASS: Graphics.ExecuteCommandBuffer delivers the commands in order and again each time it runs");
            ContextExecutesThenSubmits();
            Console.WriteLine("PASS: ScriptableRenderContext.ExecuteCommandBuffer queues commands in order and Submit sends them once");
            TargetsResolveByKind();
            Console.WriteLine("PASS: a RenderTargetIdentifier resolves to a render texture, a temporary, the camera target or none");
            UnsupportedTargetsNameThemselves();
            Console.WriteLine("PASS: a render target with no world form throws NotSupportedException naming it");
            RenderBufferTargetsAreValidatedBeforeRecording();
            Console.WriteLine("PASS: explicit color and depth render buffers record in order and invalid buffer tokens record nothing");
            SetRenderTargetOverloads();
            Console.WriteLine("PASS: SetRenderTarget records its colors, depth, mip level, cube face and depth slice for each overload");
            SetRenderTargetCanBeForbidden();
            Console.WriteLine("PASS: SetRenderTarget throws and records nothing while ThrowOnSetRenderTarget is set");
            ClearOverloads();
            Console.WriteLine("PASS: ClearRenderTarget records which parts clear, the color, the depth and the stencil");
            GlobalsAreRecordedInOrder();
            Console.WriteLine("PASS: SetGlobal values, textures and keywords reach the global state by name and id and are ordered in front of the next record");
            NonFiniteGlobalsAreSentAsZero();
            Console.WriteLine("PASS: a NaN or infinity in a SetGlobal float, vector or matrix is sent as 0, as a material property is");
            PlainTexturesAreReadThroughAnIdentifier();
            Console.WriteLine("PASS: a Texture2D named by a RenderTargetIdentifier is read as a global, a blit source and a copy source, and refused as a target");
            TemporariesCarryTheirDescriptions();
            Console.WriteLine("PASS: GetTemporaryRT and ReleaseTemporaryRT record the description the arguments give");
            TemporariesCarryTheirShape();
            Console.WriteLine("PASS: a temporary of an array or volume descriptor records its dimension and depth");
            BlitAndCopyRecordRenderTextures();
            Console.WriteLine("PASS: CommandBuffer.Blit and CopyTexture record render texture draws and refuse targets they cannot hold");
            TemporariesAreBlitAndCopyEnds();
            Console.WriteLine("PASS: a temporary render texture is a blit source and target, a copy source and target, and a global texture");
            GenerateMipsIsRecorded();
            Console.WriteLine("PASS: CommandBuffer.GenerateMips records the render texture's GenerateMips when executed and refuses targets it cannot name");
            RenderTextureGenerateMipsIsRecorded();
            Console.WriteLine("PASS: RenderTexture.GenerateMips records the GenerateMips of a texture with mips it does not fill itself, and logs the existing error otherwise");
            ViewProjectionIsRecordedColumnByColumn();
            Console.WriteLine("PASS: SetViewProjectionMatrices records both matrices column by column, and the world refuses a value that is not finite");
            ViewportIsRecordedBetweenTargetAndDraw();
            Console.WriteLine("PASS: SetViewport records its rectangle in order with the target and the draw, and refuses a value that is not finite or a negative size");
            DrawMeshIsRecordedInOrder();
            Console.WriteLine("PASS: DrawMesh records the mesh identity, matrix, material, sub-mesh and pass after the target, clear and view of the portrait helper, and the world refuses a matrix that is not finite");
            ReleasedAndNullBuffersAreRefused();
            Console.WriteLine("PASS: executing a null or released command buffer throws");
        }
        finally
        {
            // An executed buffer's texture globals persist like Shader.SetGlobalTexture and outlive the world; clear them
            // so the next world is not handed textures this one destroyed.
            foreach (var name in new[] { "_Plain", "_T", "_T2" }) Shader.SetGlobalTexture(name, (Texture?)null);
            DisunityHost.UnloadWorld();
        }
    }

    private static string[] Taken() => GraphicsProbe.Take();

    private static string[] TakenOrdered() => GraphicsProbe.TakeOrdered();

    private static RenderTexture Target(int size = 16, int depth = 0)
    {
        var texture = new RenderTexture(size, size, depth, RenderTextureFormat.ARGB32);
        texture.Create();
        return texture;
    }

    private static void Same(string[] expected, string[] actual, string what) =>
        Expect.That(expected.SequenceEqual(actual), $"{what}: expected\n  {string.Join("\n  ", expected)}\ngot\n  {string.Join("\n  ", actual)}");

    private static void NothingReachesTheWorldUntilTheBufferIsExecuted()
    {
        Taken();
        var buffer = new CommandBuffer();
        buffer.EnableShaderKeyword("FIRST");
        buffer.SetGlobalFloat("_Second", 2f);
        buffer.DisableShaderKeyword("FIRST");
        Expect.Equal(3, buffer.commandCount, "three commands are held");
        Expect.Equal(0, Taken().Length, "nothing reaches the world while recording");
        Graphics.ExecuteCommandBuffer(buffer);
        Same(["SetGlobal _Second=float (2)", "Keyword FIRST=False"], TakenOrdered(), "executed: each name once, with the value it ends with");
        Expect.That(!Shader.IsKeywordEnabled("FIRST") && Shader.GetGlobalFloat("_Second") == 2f, "executing sets the globals");
        buffer.Clear();
        Expect.Equal(0, buffer.commandCount, "Clear empties the buffer");
        Graphics.ExecuteCommandBuffer(buffer);
        Expect.Equal(0, Taken().Length, "an emptied buffer sends nothing");
        buffer.EnableShaderKeyword("AFTER");
        Graphics.ExecuteCommandBuffer(buffer);
        Same(["Keyword AFTER=True"], TakenOrdered(), "a buffer records again after Clear");
    }

    private static void ExecutingTwiceDeliversTwice()
    {
        var (a, b, c) = (Shader.PropertyToID("_A"), Shader.PropertyToID("_B"), Shader.PropertyToID("_C"));
        var buffer = new CommandBuffer();
        buffer.ReleaseTemporaryRT(a);
        buffer.ReleaseTemporaryRT(b);
        Graphics.ExecuteCommandBuffer(buffer);
        Graphics.ExecuteCommandBuffer(buffer);
        buffer.ReleaseTemporaryRT(c);
        Same([$"Release {a}", $"Release {b}", $"Release {a}", $"Release {b}"], Taken(), "two executions");
        Graphics.ExecuteCommandBuffer(buffer);
        Same([$"Release {a}", $"Release {b}", $"Release {c}"], Taken(), "a command recorded after an execution joins the next one");
    }

    private static void ContextExecutesThenSubmits()
    {
        var (first, second) = (new CommandBuffer(), new CommandBuffer());
        first.ReleaseTemporaryRT(1);
        first.ReleaseTemporaryRT(2);
        second.ReleaseTemporaryRT(3);
        var context = new ScriptableRenderContext();
        context.ExecuteCommandBuffer(first);
        context.ExecuteCommandBuffer(second);
        context.ExecuteCommandBuffer(first);
        Expect.Equal(5, ScriptableRenderContext.PendingCount, "five commands wait");
        Expect.Equal(0, Taken().Length, "nothing is sent before Submit");
        first.Clear();
        new ScriptableRenderContext().Submit();
        Same(["Release 1", "Release 2", "Release 3", "Release 1", "Release 2"], Taken(), "submitted in order, copies taken at Execute");
        Expect.Equal(0, ScriptableRenderContext.PendingCount, "Submit empties the list");
        context.Submit();
        Expect.Equal(0, Taken().Length, "a second Submit sends nothing");
        Expect.That(second.commandCount == 1, "the buffer keeps its commands after being queued");
        Throws<ArgumentNullException>(() => context.ExecuteCommandBuffer(null!), "a null buffer");
    }

    private static void SetRenderTargetCanBeForbidden()
    {
        Taken();
        Expect.That(!CommandBuffer.ThrowOnSetRenderTarget, "SetRenderTarget is allowed by default");
        Expect.That(!Watermark.IsVisible(), "the engine draws no watermark");
        var buffer = new CommandBuffer();
        CommandBuffer.ThrowOnSetRenderTarget = true;
        try
        {
            Expect.Throws<InvalidOperationException>(() => buffer.SetRenderTarget(BuiltinRenderTextureType.CameraTarget), "one target");
            Expect.Throws<InvalidOperationException>(() => buffer.SetRenderTarget(new RenderTargetIdentifier[] { BuiltinRenderTextureType.CameraTarget },
                BuiltinRenderTextureType.None), "several targets");
        }
        finally { CommandBuffer.ThrowOnSetRenderTarget = false; }
        buffer.SetRenderTarget(BuiltinRenderTextureType.CameraTarget);
        Graphics.ExecuteCommandBuffer(buffer);
        Same(["SetRenderTarget colors=[Camera] depth=- mip=0 face=-1 slice=0"], Taken(), "only the call made after clearing the flag");
    }

    private static void TargetsResolveByKind()
    {
        var texture = Target();
        var named = Shader.PropertyToID("_Named");
        var buffer = new CommandBuffer();
        buffer.SetRenderTarget(texture);
        buffer.SetRenderTarget(new RenderTargetIdentifier(named));
        buffer.SetRenderTarget(new RenderTargetIdentifier("_Named"));
        buffer.SetRenderTarget(BuiltinRenderTextureType.CameraTarget);
        buffer.SetRenderTarget(BuiltinRenderTextureType.None);
        buffer.SetRenderTarget(BuiltinRenderTextureType.CameraTarget, BuiltinRenderTextureType.Depth);
        Graphics.ExecuteCommandBuffer(buffer);
        var id = texture.WorldId;
        Same([
            $"SetRenderTarget colors=[Render:{id}] depth=- mip=0 face=-1 slice=0",
            $"SetRenderTarget colors=[Temp:{named}] depth=- mip=0 face=-1 slice=0",
            $"SetRenderTarget colors=[Temp:{named}] depth=- mip=0 face=-1 slice=0",
            "SetRenderTarget colors=[Camera] depth=- mip=0 face=-1 slice=0",
            "SetRenderTarget colors=[None] depth=- mip=0 face=-1 slice=-1",
            "SetRenderTarget colors=[Camera] depth=Camera mip=0 face=-1 slice=0",
        ], Taken(), "each kind of target, and the camera's depth as a depth target");
        var uncreated = new RenderTexture(8, 8, 0);
        var late = new CommandBuffer();
        late.SetRenderTarget(uncreated);
        Expect.That(!uncreated.IsCreated(), "recording does not create the texture");
        Graphics.ExecuteCommandBuffer(late);
        Expect.That(uncreated.IsCreated(), "executing creates it, as a blit does");
        Same([$"SetRenderTarget colors=[Render:{uncreated.WorldId}] depth=- mip=0 face=-1 slice=0"], Taken(), "a texture made at execution");
        UnityEngine.Object.DestroyImmediate(texture);
        Throws<InvalidOperationException>(() => Graphics.ExecuteCommandBuffer(buffer), "a texture destroyed after recording");
        Taken();
        Throws<ArgumentException>(() => new CommandBuffer().SetRenderTarget(new RenderTargetIdentifier(texture)), "a destroyed texture identifier");
    }

    private static void UnsupportedTargetsNameThemselves()
    {
        var buffer = new CommandBuffer();
        foreach (var type in new[] { BuiltinRenderTextureType.Depth, BuiltinRenderTextureType.MotionVectors, BuiltinRenderTextureType.GBuffer0, BuiltinRenderTextureType.CurrentActive })
            Throws<NotSupportedException>(() => buffer.SetRenderTarget(type), $"target {type}", $"BuiltinRenderTextureType.{type}", "CommandBuffer.SetRenderTarget");
        Throws<NotSupportedException>(() => buffer.SetRenderTarget(new Texture2D(2, 2)), "a plain texture", "Texture2D", "render target");
        Throws<NotSupportedException>(() => buffer.SetRenderTarget(Target().colorBuffer), "a render buffer", "BufferPtr");
        Throws<NotSupportedException>(() => buffer.SetGlobalTexture("_T", BuiltinRenderTextureType.Depth), "the camera depth as a texture", "Depth");
        Throws<NotSupportedException>(() => buffer.SetGlobalTexture("_T", BuiltinRenderTextureType.GBuffer1), "a global texture", "GBuffer1");
        Expect.Equal(0, buffer.commandCount, "a refused record leaves the buffer as it was");
    }

    private static void RenderBufferTargetsAreValidatedBeforeRecording()
    {
        var first = Target();
        var second = Target();
        var depth = Target(16, 24);
        var command = new CommandBuffer();
        command.SetRenderTarget(new RenderTargetIdentifier[] { first.colorBuffer, second.colorBuffer }, depth.depthBuffer);
        Expect.Equal(0, Taken().Length, "recording a buffer binding leaves world work until execution");
        Graphics.ExecuteCommandBuffer(command);
        Same([$"SetRenderTarget colors=[Render:{first.WorldId},Render:{second.WorldId}] depth=Render:{depth.WorldId} mip=0 face=-1 slice=0"],
            Taken(), "ordered MRT color buffers and a distinct depth buffer");
        command.Clear();
        command.SetRenderTarget(new RenderTargetIdentifier(first.colorBuffer, 2, CubemapFace.NegativeZ, 3), depth.depthBuffer);
        Graphics.ExecuteCommandBuffer(command);
        Same([$"SetRenderTarget colors=[Render:{first.WorldId}] depth=Render:{depth.WorldId} mip=2 face=5 slice=3"],
            Taken(), "buffer identifiers retain the selected subresource");
        command.Clear();
        command.SetRenderTarget(first.colorBuffer, default(RenderBuffer));
        Graphics.ExecuteCommandBuffer(command);
        Same([$"SetRenderTarget colors=[Render:{first.WorldId}] depth=None mip=0 face=-1 slice=0"], Taken(), "a default depth buffer means no depth target");
        command.Clear();
        command.ReleaseTemporaryRT(78);

        var stale = Target();
        var staleColor = stale.colorBuffer;
        UnityEngine.Object.DestroyImmediate(stale);
        var forged = first.colorBuffer;
        forged.m_BufferPtr += 2;
        var invalid = new RenderBuffer { m_RenderTextureInstanceID = first.GetInstanceID() };
        var ownerlessDepth = new RenderTargetIdentifier(new RenderBuffer { m_BufferPtr = new IntPtr(2) }, 0, CubemapFace.Unknown, 0);
        var cases = new (string Name, Action Call)[]
        {
            ("default color", () => command.SetRenderTarget(default(RenderBuffer), depth.depthBuffer)),
            ("invalid token", () => command.SetRenderTarget(invalid, depth.depthBuffer)),
            ("ownerless non-default depth token", () => command.SetRenderTarget(first.colorBuffer, ownerlessDepth)),
            ("forged token", () => command.SetRenderTarget(forged, depth.depthBuffer)),
            ("stale token", () => command.SetRenderTarget(staleColor, depth.depthBuffer)),
            ("depth token used as color", () => command.SetRenderTarget(depth.depthBuffer, first.depthBuffer)),
            ("color token used as depth", () => command.SetRenderTarget(first.colorBuffer, depth.colorBuffer)),
            ("later MRT color token invalid", () => command.SetRenderTarget(new RenderTargetIdentifier[] { first.colorBuffer, default(RenderBuffer) }, depth.depthBuffer)),
        };
        foreach (var (name, call) in cases)
        {
            Expect.Throws<ArgumentException>(call, name);
            Expect.Equal(1, command.commandCount, $"{name} leaves existing commands unchanged");
        }
        command.Clear();
        command.SetRenderTarget(first.colorBuffer, depth.depthBuffer);
        UnityEngine.Object.DestroyImmediate(depth);
        Throws<InvalidOperationException>(() => Graphics.ExecuteCommandBuffer(command), "a buffer texture destroyed after recording");
        Expect.Equal(0, Taken().Length, "the destroyed target pair records no world work");
    }

    private static void SetRenderTargetOverloads()
    {
        var (color, depth) = (Target(), Target(16, 24));
        var cube = new RenderTargetIdentifier(color, 3, CubemapFace.NegativeY, 7);
        var named = Shader.PropertyToID("_Depth");
        var buffer = new CommandBuffer();
        buffer.SetRenderTarget(cube);
        buffer.SetRenderTarget(color, 2);
        buffer.SetRenderTarget(color, 2, CubemapFace.PositiveZ);
        buffer.SetRenderTarget(color, 2, CubemapFace.PositiveZ, 5);
        buffer.SetRenderTarget(color, RenderBufferLoadAction.DontCare, RenderBufferStoreAction.DontCare);
        buffer.SetRenderTarget(color, depth);
        buffer.SetRenderTarget(color, depth, 1);
        buffer.SetRenderTarget(color, depth, 1, CubemapFace.NegativeX);
        buffer.SetRenderTarget(color, depth, 1, CubemapFace.NegativeX, -1);
        buffer.SetRenderTarget(color, RenderBufferLoadAction.Load, RenderBufferStoreAction.Store, new RenderTargetIdentifier(named), RenderBufferLoadAction.Clear, RenderBufferStoreAction.DontCare);
        buffer.SetRenderTarget(new RenderTargetIdentifier[] { color, new RenderTargetIdentifier(named) }, depth);
        buffer.SetRenderTarget(new RenderTargetIdentifier[] { color }, depth, 4, CubemapFace.Unknown, 2);
        Graphics.ExecuteCommandBuffer(buffer);
        var (c, d) = (color.WorldId, depth.WorldId);
        Same([
            $"SetRenderTarget colors=[Render:{c}] depth=- mip=3 face=3 slice=7",
            $"SetRenderTarget colors=[Render:{c}] depth=- mip=2 face=-1 slice=0",
            $"SetRenderTarget colors=[Render:{c}] depth=- mip=2 face=4 slice=0",
            $"SetRenderTarget colors=[Render:{c}] depth=- mip=2 face=4 slice=5",
            $"SetRenderTarget colors=[Render:{c}] depth=- mip=0 face=-1 slice=0",
            $"SetRenderTarget colors=[Render:{c}] depth=Render:{d} mip=0 face=-1 slice=0",
            $"SetRenderTarget colors=[Render:{c}] depth=Render:{d} mip=1 face=-1 slice=0",
            $"SetRenderTarget colors=[Render:{c}] depth=Render:{d} mip=1 face=1 slice=0",
            $"SetRenderTarget colors=[Render:{c}] depth=Render:{d} mip=1 face=1 slice=-1",
            $"SetRenderTarget colors=[Render:{c}] depth=Temp:{named} mip=0 face=-1 slice=0",
            $"SetRenderTarget colors=[Render:{c},Temp:{named}] depth=Render:{d} mip=0 face=-1 slice=0",
            $"SetRenderTarget colors=[Render:{c}] depth=Render:{d} mip=4 face=-1 slice=2",
        ], Taken(), "each overload");
        Throws<ArgumentOutOfRangeException>(() => buffer.SetRenderTarget(color, -1), "a negative mip level");
        Throws<ArgumentNullException>(() => buffer.SetRenderTarget((RenderTargetIdentifier[])null!, depth), "null colors");
    }

    private static void ClearOverloads()
    {
        var buffer = new CommandBuffer();
        var color = new Color(0.25f, 0.5f, 0.75f, 1f);
        buffer.ClearRenderTarget(true, false, color);
        buffer.ClearRenderTarget(false, true, color, 0.5f);
        buffer.ClearRenderTarget(RTClearFlags.All, color, 0.25f, 9);
        buffer.ClearRenderTarget(RTClearFlags.Stencil, color, 1f, 3);
        buffer.ClearRenderTarget(RTClearFlags.Color3, color, 1f, 0);
        buffer.ClearRenderTarget(RTClearFlags.DepthStencil, color, 0f, 255);
        Graphics.ExecuteCommandBuffer(buffer);
        Same([
            "Clear flags=D color=(0.25 0.5 0.75 1) depth=1 stencil=0",
            "Clear flags=C color=(0.25 0.5 0.75 1) depth=0.5 stencil=0",
            "Clear flags=CDS color=(0.25 0.5 0.75 1) depth=0.25 stencil=9",
            "Clear flags=S color=(0.25 0.5 0.75 1) depth=1 stencil=3",
            "Clear flags=C color=(0.25 0.5 0.75 1) depth=1 stencil=0",
            "Clear flags=DS color=(0.25 0.5 0.75 1) depth=0 stencil=255",
        ], Taken(), "clears");
        var bad = new CommandBuffer();
        bad.ClearRenderTarget(true, true, new Color(float.NaN, 0, 0, 0));
        Throws<DisunityException>(() => Graphics.ExecuteCommandBuffer(bad), "a clear value that is not finite");
        Taken();
    }

    private static void ViewProjectionIsRecordedColumnByColumn()
    {
        var buffer = new CommandBuffer();
        var view = Matrix4x4.Translate(new Vector3(1, 2, 3));
        var projection = new Matrix4x4(new Vector4(1, 2, 3, 4), new Vector4(5, 6, 7, 8), new Vector4(9, 10, 11, 12), new Vector4(13, 14, 15, 16));
        buffer.SetViewProjectionMatrices(view, projection);
        Expect.Equal(1, buffer.commandCount, "one command is recorded");
        Expect.Equal(0, Taken().Length, "nothing reaches the world before the buffer runs");
        Graphics.ExecuteCommandBuffer(buffer);
        Same(["ViewProjection view=(1 0 0 0 0 1 0 0 0 0 1 0 1 2 3 1) projection=(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16)"], Taken(),
            "the matrices as the world holds them");
        var bad = new CommandBuffer();
        var nan = Matrix4x4.identity;
        nan[2, 3] = float.NaN;
        bad.SetViewProjectionMatrices(Matrix4x4.identity, nan);
        Throws<DisunityException>(() => Graphics.ExecuteCommandBuffer(bad), "a projection that is not finite");
        Expect.Equal(0, Taken().Length, "a refused change records nothing");
        buffer.Release();
        Throws<ObjectDisposedException>(() => buffer.SetViewProjectionMatrices(view, projection), "a released buffer");
    }

    private static void ViewportIsRecordedBetweenTargetAndDraw()
    {
        var target = Target();
        var mesh = new Mesh();
        mesh.vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0)];
        mesh.triangles = [0, 1, 2];
        var material = new Material(Material.SpriteLit);
        var buffer = new CommandBuffer();
        buffer.SetRenderTarget(target);
        buffer.SetViewport(new Rect(2, 3.5f, 8, 4));
        buffer.DrawMesh(mesh, Matrix4x4.identity, material);
        buffer.SetViewport(new Rect(-1, 0, 0, 0));
        Expect.Equal(4, buffer.commandCount, "each call records one command");
        Expect.Equal(0, Taken().Length, "nothing reaches the world before the buffer runs");
        Graphics.ExecuteCommandBuffer(buffer);
        var taken = Taken();
        Same(["SetRenderTarget", "Viewport", "DrawMesh", "Viewport"], taken.Select(line => line.Split(' ')[0]).ToArray(), "the order the buffer recorded");
        Same(["Viewport rect=(2 3.5 8 4)", "Viewport rect=(-1 0 0 0)"], [taken[1], taken[3]], "the rectangles as the world holds them");
        foreach (var rect in new[]
        {
            new Rect(float.NaN, 0, 1, 1), new Rect(0, float.PositiveInfinity, 1, 1), new Rect(0, 0, float.NegativeInfinity, 1),
            new Rect(0, 0, 1, float.NaN), new Rect(0, 0, -1, 1), new Rect(0, 0, 1, -0.5f),
        })
        {
            var bad = new CommandBuffer();
            Throws<ArgumentException>(() => bad.SetViewport(rect), $"the rectangle {rect}", "CommandBuffer.SetViewport");
            Expect.Equal(0, bad.commandCount, "a refused rectangle records nothing");
        }
        buffer.Release();
        Throws<ObjectDisposedException>(() => buffer.SetViewport(new Rect(0, 0, 1, 1)), "a released buffer", "CommandBuffer");
    }

    private static void DrawMeshIsRecordedInOrder()
    {
        var target = Target();
        var mesh = new Mesh();
        mesh.vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0)];
        mesh.triangles = [0, 1, 2];
        mesh.subMeshCount = 2;
        var material = new Material(Material.SpriteLit);
        var buffer = new CommandBuffer();
        buffer.SetRenderTarget(target);
        buffer.ClearRenderTarget(true, true, Color.clear);
        buffer.SetViewProjectionMatrices(Matrix4x4.identity, Matrix4x4.Ortho(0, 1, 0, 1, 0.1f, 100f));
        buffer.DrawMesh(mesh, Matrix4x4.TRS(-Vector3.forward, Quaternion.identity, Vector3.one), material, 0, 0);
        buffer.DrawMesh(mesh, Matrix4x4.identity, material);
        buffer.DrawMesh(mesh, Matrix4x4.identity, material, 1, 3);
        Expect.Equal(0, Taken().Length, "nothing reaches the world before the buffer runs");
        Graphics.ExecuteCommandBuffer(buffer);
        var taken = Taken();
        var (identity, id) = (mesh.RendererIdentity, material.WorldLink.Id);
        Expect.That(identity >= DisunityHost.FirstPlayerMeshIdentity, "reading the identity stores the mesh with the host");
        Same(["SetRenderTarget", "Clear", "ViewProjection", "DrawMesh", "DrawMesh", "DrawMesh"], taken.Select(line => line.Split(' ')[0]).ToArray(),
            "the order the buffer recorded");
        Same([
            $"DrawMesh mesh={identity} matrix=(1 0 0 0 0 1 0 0 0 0 1 0 -0 -0 -1 1) material={id} submesh=0 pass=0 block=[-]",
            $"DrawMesh mesh={identity} matrix=(1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1) material={id} submesh=0 pass=-1 block=[-]",
            $"DrawMesh mesh={identity} matrix=(1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1) material={id} submesh=1 pass=3 block=[-]",
        ], taken[3..], "each draw as the world holds it");
        var bad = new CommandBuffer();
        var nan = Matrix4x4.identity;
        nan[1, 2] = float.PositiveInfinity;
        bad.DrawMesh(mesh, nan, material);
        Throws<DisunityException>(() => Graphics.ExecuteCommandBuffer(bad), "a matrix that is not finite");
        Expect.Equal(0, Taken().Length, "a refused draw records nothing");
    }

    /// <summary>A render graph clears its global bindings by setting plain textures through identifiers, which reach the world as
    /// the texture assets they are.</summary>
    private static void PlainTexturesAreReadThroughAnIdentifier()
    {
        var (plain, target) = (new Texture2D(4, 4), Target());
        var buffer = new CommandBuffer();
        buffer.SetGlobalTexture("_Plain", new RenderTargetIdentifier(plain));
        buffer.Blit(new RenderTargetIdentifier(plain), target);
        buffer.CopyTexture(new RenderTargetIdentifier(plain), 0, 0, target, 0, 0);
        Graphics.ExecuteCommandBuffer(buffer);
        var (identity, idt) = (plain.RendererIdentity, target.WorldId);
        Same([
            $"SetGlobal _Plain=texture asset:{identity} scale=(1 1) offset=(0 0)",
            $"Blit source=1:{identity} target={idt} material=0 pass=-1",
            $"Copy source=1:{identity}[0,0] target={idt}[0,0]",
        ], Taken(), "a plain texture read through an identifier");
        Throws<NotSupportedException>(() => buffer.Blit(target, new RenderTargetIdentifier(plain)), "a blit into a plain texture", "render texture");
        var gone = new Texture2D(2, 2);
        var goneId = new RenderTargetIdentifier(gone);
        UnityEngine.Object.DestroyImmediate(gone);
        Throws<ArgumentException>(() => buffer.SetGlobalTexture("_Plain", goneId), "a texture destroyed before recording", "destroyed");
        var later = new CommandBuffer();
        later.SetGlobalTexture("_Plain", new RenderTargetIdentifier(plain));
        UnityEngine.Object.DestroyImmediate(plain);
        Throws<InvalidOperationException>(() => Graphics.ExecuteCommandBuffer(later), "a plain texture destroyed after recording");
        Taken();
    }

    private static void GlobalsAreRecordedInOrder()
    {
        var texture = Target();
        var id = Shader.PropertyToID("_ByIdFloat");
        var buffer = new CommandBuffer();
        buffer.SetGlobalFloat("_F", 1.5f);
        buffer.SetGlobalFloat(id, -2f);
        buffer.SetGlobalInt("_I", 3);
        buffer.SetGlobalInteger(Shader.PropertyToID("_I2"), 4);
        buffer.SetGlobalVector("_V", new Vector4(1, 2, 3, 4));
        buffer.SetGlobalColor("_C", new Color(0.1f, 0.2f, 0.3f, 0.4f));
        buffer.SetGlobalColor(Shader.PropertyToID("_C2"), new Color(1, 0, 0, 1));
        buffer.SetGlobalMatrix("_M", new Matrix4x4(new Vector4(1, 2, 3, 4), new Vector4(5, 6, 7, 8), new Vector4(9, 10, 11, 12), new Vector4(13, 14, 15, 16)));
        buffer.SetGlobalTexture("_T", texture);
        buffer.SetGlobalTexture(Shader.PropertyToID("_T2"), BuiltinRenderTextureType.None);
        var keyword = new GlobalKeyword("GLOBAL_FOG");
        buffer.EnableKeyword(keyword);
        buffer.DisableKeyword(keyword);
        buffer.SetKeyword(keyword, true);
        buffer.EnableShaderKeyword("BY_NAME");
        buffer.DisableShaderKeyword("BY_NAME");
        Expect.Near(0f, Shader.GetGlobalFloat("_F"), "recording sets no global");
        Graphics.ExecuteCommandBuffer(buffer);
        Expect.Near(1.5f, Shader.GetGlobalFloat("_F"), "executing sets the managed global");
        Expect.That(ReferenceEquals(Shader.GetGlobalTexture("_T"), texture), "and the managed global texture");
        // The world orders each name's last value in front of the next record, by kind and then name; a name set twice with no
        // record between is one record. SetGlobalInt is a float, as Shader.SetGlobalInt makes it, and SetGlobalInteger an int.
        Same([
            "SetGlobal _ByIdFloat=float (-2)",
            "SetGlobal _F=float (1.5)",
            "SetGlobal _I=float (3)",
            "SetGlobal _I2=int 4",
            "SetGlobal _C=vector (0.1 0.2 0.3 0.4)",
            "SetGlobal _C2=vector (1 0 0 1)",
            "SetGlobal _V=vector (1 2 3 4)",
            "SetGlobal _M=matrix (1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16)",
            $"SetGlobal _T=texture render:{texture.WorldId} scale=(1 1) offset=(0 0)",
            "SetGlobal _T2=texture none scale=(1 1) offset=(0 0)",
            "Keyword BY_NAME=False",
            "Keyword GLOBAL_FOG=True",
        ], TakenOrdered(), "globals");
        Throws<ArgumentException>(() => buffer.SetGlobalFloat(unchecked((int)0x7ABCDEF1), 1f), "an id with no name");
        Throws<ArgumentNullException>(() => buffer.EnableShaderKeyword(null!), "a null keyword");
        Throws<ArgumentNullException>(() => buffer.SetGlobalFloat((string)null!, 1f), "a null name");
        var empty = new CommandBuffer();
        empty.SetGlobalFloat("", 1f);
        Throws<ArgumentException>(() => Graphics.ExecuteCommandBuffer(empty), "an empty name is refused when the buffer runs, before a global changes", "1 to 256");
        var longName = new CommandBuffer();
        longName.EnableShaderKeyword(new string('k', 257));
        Throws<ArgumentException>(() => Graphics.ExecuteCommandBuffer(longName), "a keyword over 256 bytes", "1 to 256");
        Expect.That(!Shader.IsKeywordEnabled(new string('k', 257)), "a refused keyword is not stored");
        var wide = new string('g', 257);
        var wideGlobal = new CommandBuffer();
        wideGlobal.SetGlobalFloat(wide, 5f);
        Throws<ArgumentException>(() => Graphics.ExecuteCommandBuffer(wideGlobal), "a 257-byte global name is refused before it enters the store", "1 to 256");
        Expect.That(Shader.GetGlobalFloat(wide) == 0f, "a refused global float is not stored");
        Taken();
    }

    private static void NonFiniteGlobalsAreSentAsZero()
    {
        var buffer = new CommandBuffer();
        buffer.SetGlobalFloat("_F", float.NaN);
        buffer.SetGlobalVector("_V", new Vector4(float.PositiveInfinity, float.NaN, 1, 2));
        var infinite = Matrix4x4.identity;
        infinite[1, 2] = float.NegativeInfinity;
        buffer.SetGlobalMatrix("_M", infinite);
        Graphics.ExecuteCommandBuffer(buffer);
        Same([
            "SetGlobal _F=float (0)",
            "SetGlobal _V=vector (0 0 1 2)",
            "SetGlobal _M=matrix (1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1)",
        ], TakenOrdered(), "non-finite global values");
    }

    private static void TemporariesCarryTheirShape()
    {
        var buffer = new CommandBuffer();
        buffer.GetTemporaryRT(21, new RenderTextureDescriptor(8, 4, RenderTextureFormat.RFloat, 0) { dimension = TextureDimension.Tex2DArray, volumeDepth = 4 });
        buffer.GetTemporaryRT(22, new RenderTextureDescriptor(8, 8, RenderTextureFormat.ARGBFloat, 0) { dimension = TextureDimension.Tex3D, volumeDepth = 6 });
        Graphics.ExecuteCommandBuffer(buffer);
        var taken = Taken();
        Expect.That(taken.Length == 2 && taken[0].Contains(" shape=5x4 ", StringComparison.Ordinal) && taken[1].Contains(" shape=3x6 ", StringComparison.Ordinal),
            $"an array and a volume keep their shape: {string.Join(" | ", taken)}");
        buffer.Clear();
        buffer.GetTemporaryRT(23, new RenderTextureDescriptor(8, 8, RenderTextureFormat.ARGB32, 0) { useMipMap = true, autoGenerateMips = true });
        buffer.GetTemporaryRT(24, new RenderTextureDescriptor(8, 8, RenderTextureFormat.ARGB32, 0) { useMipMap = true, autoGenerateMips = false });
        buffer.GetTemporaryRT(25, new RenderTextureDescriptor(8, 8, RenderTextureFormat.ARGB32, 0) { useMipMap = false, autoGenerateMips = true });
        Graphics.ExecuteCommandBuffer(buffer);
        var mips = Taken();
        Expect.That(mips.Length == 3 && mips[0].Contains(" automips ", StringComparison.Ordinal) && !mips[1].Contains("automips", StringComparison.Ordinal)
            && !mips[2].Contains("automips", StringComparison.Ordinal), $"a temporary asks the host to fill its mips only with mips on and the flag set: {string.Join(" | ", mips)}");
    }

    private static void GenerateMipsIsRecorded()
    {
        Taken();
        var mipped = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32, 3);
        mipped.Create();
        var buffer = new CommandBuffer();
        buffer.GenerateMips(mipped);
        buffer.GenerateMips(new RenderTargetIdentifier(mipped));
        Expect.Equal(2, buffer.commandCount, "two commands are held");
        Expect.Equal(0, Taken().Length, "nothing reaches the world before the buffer runs");
        Graphics.ExecuteCommandBuffer(buffer);
        var line = $"GenerateMips texture={mipped.WorldId}";
        Same([line, line], Taken(), "each call records the texture's mips");
        Throws<NotSupportedException>(() => buffer.GenerateMips(new RenderTargetIdentifier(Shader.PropertyToID("_Named"))), "a temporary render texture", "CommandBuffer.GenerateMips");
        Throws<NotSupportedException>(() => buffer.GenerateMips(BuiltinRenderTextureType.CameraTarget), "the camera target", "CommandBuffer.GenerateMips");
        Throws<NotSupportedException>(() => buffer.GenerateMips(BuiltinRenderTextureType.None), "no target", "CommandBuffer.GenerateMips");
        Expect.Equal(2, buffer.commandCount, "a refused call records nothing");
        var flat = new CommandBuffer();
        flat.GenerateMips(Target());
        Throws<DisunityException>(() => Graphics.ExecuteCommandBuffer(flat), "a texture with one level has no mips to fill");
        Expect.Equal(0, Taken().Length, "the world kept no record of the refused call");
        buffer.Release();
        Throws<ObjectDisposedException>(() => buffer.GenerateMips(mipped), "a released buffer");
    }

    private static void RenderTextureGenerateMipsIsRecorded()
    {
        Taken();
        var texture = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32, 4) { autoGenerateMips = false };
        texture.Create();
        texture.GenerateMips();
        Same([$"GenerateMips texture={texture.WorldId}"], Taken(), "a call sends the record at once, in call order");
        var automatic = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32, 4);
        var flat = new RenderTexture(16, 16, 0);
        using (var log = new LogRecorder())
        {
            automatic.GenerateMips();
            flat.GenerateMips();
            Expect.That(log.Messages.Count == 2 && log.Messages.All(message => message.StartsWith("Error:") && message.Contains("GenerateMips")),
                "a texture that fills its own mips, or has none, logs the error");
        }
        Expect.Equal(0, Taken().Length, "the logged errors record nothing");
        var late = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32, 4) { autoGenerateMips = false };
        late.GenerateMips();
        Expect.That(late.IsCreated(), "the call creates a texture that was not yet created, as a blit does");
        Same([$"GenerateMips texture={late.WorldId}"], Taken(), "the new texture's record");
    }

    private static void TemporariesCarryTheirDescriptions()
    {
        var buffer = new CommandBuffer();
        var expected = new RenderTextureDescriptor(64, 32, RenderTextureFormat.ARGBHalf, 24, UnityEngine.Texture.GenerateAllMips, RenderTextureReadWrite.Linear);
        buffer.GetTemporaryRT(11, 64, 32, 24, FilterMode.Trilinear, RenderTextureFormat.ARGBHalf, RenderTextureReadWrite.Linear);
        buffer.GetTemporaryRT(12, 8, 8);
        buffer.GetTemporaryRT(13, 4, 4, 16, FilterMode.Bilinear, GraphicsFormat.R8G8B8A8_UNorm);
        buffer.GetTemporaryRT(14, new RenderTextureDescriptor(20, 10, GraphicsFormat.R16G16B16A16_SFloat, 0, 3), FilterMode.Bilinear);
        buffer.GetTemporaryRT(15, new RenderTextureDescriptor(6, 6, RenderTextureFormat.ARGB32, 0));
        buffer.GetTemporaryRT(16, -1, 0, 0);
        buffer.ReleaseTemporaryRT(11);
        buffer.ReleaseTemporaryRT(-5);
        Graphics.ExecuteCommandBuffer(buffer);
        var taken = Taken();
        var format = (int)expected.graphicsFormat;
        var defaults = (int)new RenderTextureDescriptor(8, 8, RenderTextureFormat.Default, 0).graphicsFormat;
        var defaultSrgb = new RenderTextureDescriptor(8, 8, RenderTextureFormat.Default, 0).sRGB;
        var rgba = (int)GraphicsFormat.R8G8B8A8_UNorm;
        var half = (int)GraphicsFormat.R16G16B16A16_SFloat;
        var argb = (int)new RenderTextureDescriptor(6, 6, RenderTextureFormat.ARGB32, 0).graphicsFormat;
        var screen = (Screen.width, Screen.height);
        Expect.Equal(8, taken.Length, "eight records");
        Expect.That(taken[0] == $"Allocate 11 64x32 format={format} depth=24 mips=1 srgb=False wrap=111 filter=2 aniso=1 bias=0", $"full allocation, got {taken[0]}");
        Expect.That(taken[1] == $"Allocate 12 8x8 format={defaults} depth=0 mips=1 srgb={defaultSrgb} wrap=111 filter=0 aniso=1 bias=0", $"defaults, got {taken[1]}");
        Expect.That(taken[2].StartsWith($"Allocate 13 4x4 format={rgba} depth=16 mips=1 srgb=False wrap=111 filter=1"), $"graphics format, got {taken[2]}");
        Expect.That(taken[3].StartsWith($"Allocate 14 20x10 format={half} depth=0 mips=3 srgb=False automips wrap=111 filter=1"), $"descriptor with filter, got {taken[3]}");
        Expect.That(taken[4].StartsWith($"Allocate 15 6x6 format={argb} depth=0") && taken[4].Contains("filter=0"), $"descriptor alone is point filtered, got {taken[4]}");
        Expect.That(taken[5].StartsWith($"Allocate 16 {screen.width}x{screen.height} format={defaults} depth=0"), $"a size of zero or below is the screen, got {taken[5]}");
        Expect.That(taken[6] == "Release 11" && taken[7] == "Release -5", "releases keep their ids");
        Throws<ArgumentException>(() => { var bad = new CommandBuffer(); bad.GetTemporaryRT(1, 4, 4, 0, FilterMode.Point, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Default, 3); Graphics.ExecuteCommandBuffer(bad); }, "anti-aliasing the world cannot hold");
        Taken();
    }

    private static void BlitAndCopyRecordRenderTextures()
    {
        var (a, b) = (Target(), Target());
        var mipped = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32, 3);
        mipped.Create();
        var plain = new Texture2D(4, 4);
        var material = new Material(Material.SpriteLit);
        var buffer = new CommandBuffer();
        buffer.Blit(a, b);
        buffer.Blit(a, b, material);
        buffer.Blit(plain, b, material, 1);
        buffer.Blit(new RenderTargetIdentifier(a), new RenderTargetIdentifier(b), material, 0);
        buffer.CopyTexture(a, 0, 0, b, 0, 0);
        buffer.CopyTexture(mipped, 1, 2, b, 3, 0);
        Graphics.ExecuteCommandBuffer(buffer);
        var (ida, idb, mat) = (a.WorldId, b.WorldId, material.WorldLink.Id);
        var taken = Taken();
        Expect.Equal(6, taken.Length, "six records");
        Expect.That(taken[0] == $"Blit source=2:{ida} target={idb} material=0 pass=-1", $"plain blit, got {taken[0]}");
        Expect.That(taken[1] == $"Blit source=2:{ida} target={idb} material={mat} pass=-1", $"blit with material, got {taken[1]}");
        Expect.That(taken[2] == $"Blit source=1:{plain.RendererIdentity} target={idb} material={mat} pass=1", $"blit of a player texture, got {taken[2]}");
        Expect.That(taken[3] == $"Blit source=2:{ida} target={idb} material={mat} pass=0", $"blit by identifier, got {taken[3]}");
        Expect.That(taken[4] == $"Copy source=2:{ida}[0,0] target={idb}[0,0]", $"copy, got {taken[4]}");
        Expect.That(taken[5] == $"Copy source=2:{mipped.WorldId}[1,2] target={idb}[3,0]", $"copy of elements and mip levels, got {taken[5]}");
        Throws<NotSupportedException>(() => buffer.Blit(a, BuiltinRenderTextureType.CameraTarget), "a blit to the camera target", "CommandBuffer.Blit", "render texture");
        Throws<NotSupportedException>(() => buffer.Blit(BuiltinRenderTextureType.CameraTarget, b), "a blit from the camera target", "camera target as a texture");
        Throws<NotSupportedException>(() => buffer.CopyTexture(a, 0, 0, BuiltinRenderTextureType.None, 0, 0), "a copy to nothing", "CommandBuffer.CopyTexture");
        Throws<ArgumentException>(() => buffer.Blit(a, b, material, -2), "a pass below -1");
        Throws<ArgumentException>(() => buffer.CopyTexture(a, -1, 0, b, 0, 0), "a negative element");
    }

    /// <summary>The ambient occlusion pass of a shipped game blits a temporary into itself, copies it into a mip of a render texture
    /// and sets it as a global, all under one property name id.</summary>
    private static void TemporariesAreBlitAndCopyEnds()
    {
        var a = Target();
        var mipped = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32, 3);
        mipped.Create();
        var material = new Material(Material.SpriteLit);
        var id = Shader.PropertyToID("_AO_TemporaryEnds");
        var buffer = new CommandBuffer();
        buffer.GetTemporaryRT(id, 8, 8);
        buffer.Blit(id, id, material, 35);
        buffer.CopyTexture(id, 0, 0, mipped, 0, 2);
        buffer.SetGlobalTexture("_AO_CurrDepthSource", id);
        buffer.Blit(a, id);
        buffer.CopyTexture(a, 0, 0, id, 0, 0);
        buffer.ReleaseTemporaryRT(id);
        Graphics.ExecuteCommandBuffer(buffer);
        var (ida, mat, bits) = (a.WorldId, material.WorldLink.Id, (uint)id);
        var taken = Taken().Where(line => !line.StartsWith("Allocate", StringComparison.Ordinal) && !line.StartsWith("Release", StringComparison.Ordinal)).ToArray();
        Expect.Equal(5, taken.Length, "five records between the allocation and the release");
        Expect.That(taken[0] == $"Blit source=4:{bits} target=temp:{id} material={mat} pass=35", $"blit of a temporary into itself, got {taken[0]}");
        Expect.That(taken[1] == $"Copy source=4:{bits}[0,0] target={mipped.WorldId}[0,2]", $"copy of a temporary into a mip, got {taken[1]}");
        Expect.That(taken[2].StartsWith($"SetGlobal _AO_CurrDepthSource=texture temporary:{id} ", StringComparison.Ordinal), $"global temporary, got {taken[2]}");
        Expect.That(taken[3] == $"Blit source=2:{ida} target=temp:{id} material=0 pass=-1", $"blit into a temporary, got {taken[3]}");
        Expect.That(taken[4] == $"Copy source=2:{ida}[0,0] target=temp:{id}[0,0]", $"copy into a temporary, got {taken[4]}");
    }

    private static void ReleasedAndNullBuffersAreRefused()
    {
        Throws<ArgumentNullException>(() => Graphics.ExecuteCommandBuffer(null!), "a null buffer");
        var buffer = new CommandBuffer();
        buffer.EnableShaderKeyword("K");
        buffer.Release();
        Throws<ObjectDisposedException>(() => Graphics.ExecuteCommandBuffer(buffer), "a released buffer");
        Throws<ObjectDisposedException>(() => new ScriptableRenderContext().ExecuteCommandBuffer(buffer), "a released buffer in a context");
        Throws<ObjectDisposedException>(() => buffer.EnableShaderKeyword("L"), "recording into a released buffer");
        Throws<ObjectDisposedException>(() => buffer.SetRenderTarget(BuiltinRenderTextureType.None), "binding in a released buffer");
        Throws<ObjectDisposedException>(() => buffer.GetTemporaryRT(1, 2, 2), "allocating in a released buffer");
        Expect.Equal(0, Taken().Length, "a refused execution sends nothing");
    }
}
