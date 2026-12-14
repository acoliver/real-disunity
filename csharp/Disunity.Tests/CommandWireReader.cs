using System.Buffers.Binary;
using System.Globalization;
using System.Text;

// Reader for the synthetic section compatibility fixtures only.
internal sealed record WireFixtureWork(byte Tag, string Line, ulong BatchList = 0);

internal static partial class CommandWireReader
{
    /// <summary>Reads one record of the work list, whose tag is the first byte.</summary>
    private static WireFixtureWork Read(byte tag, Cursor input) => new(tag, Command(tag, input));

    /// <summary>The text of a command record whose tag has been read.</summary>
    private static string Command(byte tag, Cursor input)
    {
        var text = tag switch
        {
            4 => $"SetRenderTarget colors=[{string.Join(",", input.List(input.Target))}] depth={input.Optional(input.Target)} mip={input.U32()} face={input.I32()} slice={input.I32()}",
            5 => $"Clear flags={(input.Bool() ? "C" : "")}{(input.Bool() ? "D" : "")}{(input.Bool() ? "S" : "")} color={input.Floats(4)} depth={input.F32()} stencil={input.U32()}",
            6 => $"SetGlobal {input.Property()}",
            7 => $"Keyword {input.Text()}={input.Bool()}",
            8 => $"Allocate {input.I32()} {input.Texture()}",
            9 => $"Release {input.I32()}",
            11 => SetupCamera(input),
            10 => $"Cull id={input.U64()} camera={input.Component()} mask={input.U32()} planes=[{string.Join(",", input.List(() => input.Floats(4)))}] options={input.U32()}",
            13 => $"CreateList id={input.U64()} {input.RendererList()}",
            14 => $"DrawList list={input.U64()}",
            15 => $"ViewProjection view={input.Floats(16)} projection={input.Floats(16)}",
            16 => $"DrawMesh mesh={input.U64()} matrix={input.Floats(16)} material={input.U64()} submesh={input.U32()} pass={input.I32()}{Instances(input.U32())} block=[{input.Optional(input.Block)}]",
            17 => $"DrawProcedural matrix={input.Floats(16)} material={input.U64()} pass={input.I32()} topology={input.U8()} vertices={input.U32()} instances={input.U32()}",
            18 => $"Viewport rect={input.Floats(4)}",
            19 => $"GenerateMips texture={input.U64()}",
            20 => $"Scissor rect={input.Floats(4)}",
            21 => "ScissorOff",
            22 => $"DepthBias bias={input.F32().ToString("R", CultureInfo.InvariantCulture)} slope={input.F32().ToString("R", CultureInfo.InvariantCulture)}",
            var other => throw new InvalidOperationException($"no command has the tag {other}"),
        };
        return text;
    }

    private static string SetupCamera(Cursor input)
    {
        var values = $"camera={input.Component()} view={input.Floats(16)} projection={input.Floats(16)} target={input.Target()} buffers={input.Optional(input.Buffers)}";
        return $"SetupCamera bind={input.Bool()} {values}";
    }

    /// <summary>A mesh draw's instance count, written only when it is not the one instance of a plain draw.</summary>
    private static string Instances(uint count) => count == 1 ? "" : $" instances={count}";

    private sealed class Cursor(ReadOnlyMemory<byte> memory)
    {
        private const uint MaximumCount = 1 << 22;
        private int _at;

        public byte U8() => Take(1)[0];
        public bool Bool() => U8() == 1;
        public string Component() { U64(); var slot = U32(); return $"{slot}.{U32()}"; }
        public uint U32() => BinaryPrimitives.ReadUInt32LittleEndian(Take(4));
        public int I32() => BinaryPrimitives.ReadInt32LittleEndian(Take(4));
        public ulong U64() => BinaryPrimitives.ReadUInt64LittleEndian(Take(8));
        public float F32() => BitConverter.Int32BitsToSingle(I32());
        public float[] Raw(int n) => Enumerable.Range(0, n).Select(_ => F32()).ToArray();
        public string Floats(int n) => "(" + string.Join(" ", Enumerable.Range(0, n).Select(_ => F32().ToString("R", CultureInfo.InvariantCulture))) + ")";
        public string Text() => Encoding.UTF8.GetString(Take(Count()));
        public string Tag() => Encoding.Latin1.GetString(Take(4));
        public IEnumerable<T> List<T>(Func<T> read) => Enumerable.Range(0, Count()).Select(_ => read()).ToArray();
        public void Finish()
        {
            if (_at != memory.Length) throw new SnapshotSectionException(SnapshotSectionError.TruncatedFrame, null, 0, "section payload has trailing bytes");
        }

        public int Count()
        {
            var count = U32();
            if (count > MaximumCount || count > memory.Length - _at) throw new SnapshotSectionException(SnapshotSectionError.TruncatedFrame, null, count, "section count exceeds the fixture limit");
            return (int)count;
        }

        private ReadOnlySpan<byte> Take(int count)
        {
            if (count < 0 || count > memory.Length - _at)
                throw new SnapshotSectionException(SnapshotSectionError.TruncatedFrame, null, 0, "section read exceeds its bounded payload");
            var bytes = memory.Span.Slice(_at, count);
            _at += count;
            return bytes;
        }
        public string RendererList() => U8() switch
        {
            0 => DrawList(),
            1 => ShadowList(),
            var other => throw new InvalidOperationException($"no renderer list has the tag {other}"),
        };

        private string DrawList()
        {
            var cull = U64();
            var tags = string.Join(",", List(Text));
            var (queueMin, queueMax) = (I32(), I32());
            var (layers, renderingLayers, sorting, perObject) = (U32(), U32(), U32(), U32());
            var material = Optional(() => U64().ToString());
            return $"draw cull={cull} tags=[{tags}] queue={queueMin}..{queueMax} layers={layers} renderingLayers={renderingLayers} sorting={sorting} perObject={perObject} material={material} pass={I32()}";
        }

        private string ShadowList()
        {
            var (cull, light) = (U64(), I32());
            var planes = string.Join(",", List(() => Floats(4)));
            return $"shadow cull={cull} light={light} planes=[{planes}] sphere={Floats(4)} filter={U32()} projection={U32()} layerTest={U8()}";
        }

        public string Optional(Func<string> read) => U8() == 0 ? "-" : read();

        /// <summary>A camera's target buffers: the color render textures in order, then the depth render texture or <c>-</c>.</summary>
        public string Buffers()
        {
            var colors = List(U64);
            return $"[{string.Join(",", colors)}]/{Optional(() => U64().ToString())}";
        }

        public string Target() => U8() switch
        {
            0 => $"Render:{U64()}",
            1 => $"Temp:{I32()}",
            2 => "Camera",
            3 => "None",
            var other => throw new InvalidOperationException($"no target has the tag {other}"),
        };

        public string Property()
        {
            var tag = U8();
            var name = Text();
            return tag switch
            {
                0 => $"{name}=float {Floats(1)}",
                1 => $"{name}=int {I32()}",
                2 => $"{name}=vector {Floats(4)}",
                3 => $"{name}=matrix {Floats(16)}",
                4 => $"{name}=texture {Slot()}",
                5 => $"{name}=vectors {Elements(4)}",
                6 => $"{name}=matrices {Elements(16)}",
                var other => throw new InvalidOperationException($"no property has the tag {other}"),
            };
        }

        /// <summary>A property block as the world writes one: floats, ints, vectors, matrices, textures, then vector and matrix
        /// arrays, each list sorted by name. Values print as <c>name=kind value</c>, joined by ", ".</summary>
        public string Block()
        {
            var parts = new List<string>();
            parts.AddRange(List(() => $"{Text()}=float {Floats(1)}"));
            parts.AddRange(List(() => $"{Text()}=int {I32()}"));
            parts.AddRange(List(() => $"{Text()}=vector {Floats(4)}"));
            parts.AddRange(List(() => $"{Text()}=matrix {Floats(16)}"));
            parts.AddRange(List(() => $"{Text()}=texture {Slot()}"));
            parts.AddRange(List(() => $"{Text()}=vectors {Elements(4)}"));
            parts.AddRange(List(() => $"{Text()}=matrices {Elements(16)}"));
            return string.Join(", ", parts);
        }

        /// <summary>The count of an array and its elements of <paramref name="width"/> floats each.</summary>
        private string Elements(int width)
        {
            var count = (int)U32();
            return $"[{count}] " + string.Join(" ", Enumerable.Range(0, count).Select(_ => Floats(width)));
        }

        private string Slot()
        {
            var kind = U8();
            var texture = kind switch { 0 => $"asset:{U64()}", 1 => $"render:{U64()}", 2 => $"global:{Text()}", 4 => $"temporary:{I32()}", _ => "none" };
            return $"{texture} scale={Floats(2)} offset={Floats(2)}";
        }

        public string Texture()
        {
            var (w, h, format, depth, _, mips) = (U32(), U32(), U32(), U32(), U32(), U32());
            var srgb = Bool();
            var (dimension, volumeDepth) = (U32(), U32());
            var autoMips = Bool() ? " automips" : "";
            var (wu, wv, ww, filter, aniso, bias) = (U32(), U32(), U32(), U32(), U32(), F32());
            U64();
            var shape = dimension == 2 && volumeDepth == 1 ? "" : $" shape={dimension}x{volumeDepth}";
            return $"{w}x{h} format={format} depth={depth} mips={mips} srgb={srgb}{shape}{autoMips} wrap={wu}{wv}{ww} filter={filter} aniso={aniso} bias={bias}";
        }
    }
}
