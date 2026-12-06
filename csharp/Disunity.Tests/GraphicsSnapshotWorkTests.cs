using System.Buffers.Binary;
using System.Text;

internal static class GraphicsSnapshotWorkTests
{
    internal static void Run()
    {
        ReplaysInterleavedBatchListAndInlineWork();
        RejectsUnsupportedDependencyOfConsumedSection();
        RejectsMissingBatchColumn();
        RejectsRetiredCameraUiWork();
        RejectsPositionalSnapshot();
        Console.WriteLine("PASS: managed graphics snapshot work fixtures");
    }

    private static void ReplaysInterleavedBatchListAndInlineWork()
    {
        var frame = Frame(
            Section("DEPS", 1, Dependencies(("BATC", "BLYR"), ("BATC", "BLST"), ("BATC", "BSPL"), ("BATC", "BFLG"))),
            Section("BFLG", 1, Column(4u, 5u)),
            Section("LIST", 1, ListTable()),
            Section("WORK", 3, WorkTable()),
            Section("BSPL", 1, Column(3u, 4u)),
            Section("BATC", 1, BatchTable()),
            Section("BLST", 1, Column(0x1122334455667788UL, 0x8877665544332211UL)),
            Section("BLYR", 1, Column(7u, 8u)));
        var records = CommandWireReader.Work(frame);
        Expect.Equal(6, records.Length, "all inline and table-backed work keeps its original position");
        Expect.That(records[0].Line.StartsWith("DrawProcedural ", StringComparison.Ordinal), "first inline draw");
        Expect.That(records[1].Line.Contains("layer=7", StringComparison.Ordinal)
            && records[1].Line.Contains("split=3", StringComparison.Ordinal)
            && records[1].Line.Contains("flags=4", StringComparison.Ordinal), "batch reads its dense columns");
        Expect.Equal(0x1122334455667788UL, records[1].BatchList, "batch retains the renderer list handle");
        Expect.That(records[1].Line.Contains("buffer=22 window=33+44", StringComparison.Ordinal), "batch base row stays intact");
        Expect.That(records[2].Line.StartsWith("CreateList id=99 ", StringComparison.Ordinal), "list create appears at its work reference");
        Expect.That(records[3].Line == "Keyword X=True", "global write between table references stays ordered");
        Expect.That(records[4].Line.StartsWith("DrawList list=99", StringComparison.Ordinal), "list draw appears at its work reference");
        Expect.That(records[5].Line.StartsWith("DrawMeshBatch mesh=21 material=22 submesh=13 pass=14 ", StringComparison.Ordinal), "batch base record");
    }

    private static void RejectsUnsupportedDependencyOfConsumedSection()
    {
        var frame = Frame(
            Section("DEPS", 1, Dependencies(("WORK", "FUTR"))),
            Section("WORK", 3, new byte[4]), Section("FUTR", 1, []));
        var error = Expect.Catch<SnapshotSectionException>(() => CommandWireReader.Work(frame), "unsupported required section");
        Require(error.Kind == SnapshotSectionError.UnsupportedRequiredSection && error.Tag == "FUTR",
            "unsupported required section identifies the dependency tag");
    }

    private static void RejectsMissingBatchColumn()
    {
        var frame = Frame(
            Section("DEPS", 1, Dependencies(("BATC", "BLYR"), ("BATC", "BLST"), ("BATC", "BSPL"), ("BATC", "BFLG"))),
            Section("WORK", 3, WorkTable()),
            Section("BATC", 1, BatchTable()),
            Section("BLST", 1, Column(0x1122334455667788UL, 0UL)),
            Section("BSPL", 1, Column(3u, 0u)),
            Section("BFLG", 1, Column(4u, 0u)));
        var error = Expect.Catch<SnapshotSectionException>(() => CommandWireReader.Work(frame), "missing required batch column");
        Require(error.Kind == SnapshotSectionError.MissingSection && error.Tag == "BLYR",
            "missing dependent column identifies its tag");
    }

    private static void RejectsRetiredCameraUiWork()
    {
        var deps = Section("DEPS", 1, Dependencies());
        var obsolete = Frame(deps, Section("WORK", 2, new byte[4]));
        var error = Expect.Catch<SnapshotSectionException>(() => CommandWireReader.Work(obsolete), "obsolete work version");
        Require(error.Kind == SnapshotSectionError.UnsupportedSectionVersion && error.Tag == "WORK" && error.FoundVersion == 2,
            "WORK version 2 is rejected before replay");

        var removed = Frame(deps, Section("WORK", 3, [1, 0, 0, 0, 24]));
        var opcodeError = Expect.Catch<InvalidOperationException>(() => CommandWireReader.Work(removed), "retired work opcode");
        Expect.Equal("no command has the tag 24", opcodeError.Message, "camera UI opcode is refused by name");
    }

    private static void RejectsPositionalSnapshot()
    {
        // The empty v30 positional snapshot has thirteen empty counts and three absent options.
        var frame = new byte[12 + 13 * sizeof(uint) + 3];
        "DGSN"u8.CopyTo(frame);
        BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(4), 30);
        BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(8), (uint)(frame.Length - 12));
        var error = Expect.Catch<SnapshotSectionException>(() => CommandWireReader.Work(frame), "positional snapshot");
        Require(error.Kind == SnapshotSectionError.UnsupportedFramingVersion, "positional v30 is rejected before reading sections");
    }

    private static byte[] WorkTable()
    {
        using var stream = new MemoryStream();
        using var writer = new BinaryWriter(stream);
        writer.Write(6u);
        writer.Write((byte)17); WriteProcedural(writer);
        WriteReference(writer, "BATC", 0);
        WriteReference(writer, "LIST", 0);
        writer.Write((byte)7); writer.Write(1u); writer.Write((byte)'X'); writer.Write(true);
        WriteReference(writer, "LIST", 1);
        WriteReference(writer, "BATC", 1);
        return stream.ToArray();
    }

    private static void WriteProcedural(BinaryWriter writer)
    {
        for (var index = 0; index < 16; index++) writer.Write(index == 0 || index == 5 || index == 10 || index == 15 ? 1f : 0f);
        writer.Write(8UL);
        writer.Write(2);
        writer.Write((byte)0);
        writer.Write(3u);
        writer.Write(4u);
    }

    private static byte[] BatchTable()
    {
        using var stream = new MemoryStream();
        using var writer = new BinaryWriter(stream);
        writer.Write(2u);
        WriteBatch(writer, 11);
        WriteBatch(writer, 21);
        return stream.ToArray();
    }

    private static void WriteBatch(BinaryWriter writer, ulong mesh)
    {
        writer.Write(mesh);
        writer.Write(mesh + 1);
        writer.Write(13u);
        writer.Write(14);
        writer.Write(22UL);
        writer.Write(33UL);
        writer.Write(44UL);
        writer.Write(0u);
        writer.Write(0u);
        writer.Write(0u);
    }

    private static byte[] ListTable()
    {
        using var stream = new MemoryStream();
        using var writer = new BinaryWriter(stream);
        writer.Write(2u);
        writer.Write((byte)13);
        writer.Write(99UL);
        writer.Write((byte)0);
        writer.Write(77UL);
        writer.Write(0u);
        writer.Write(-1);
        writer.Write(1);
        writer.Write(0u);
        writer.Write(0u);
        writer.Write(0u);
        writer.Write(0u);
        writer.Write((byte)0);
        writer.Write(0);
        writer.Write((byte)14); writer.Write(99UL);
        return stream.ToArray();
    }

    private static byte[] Dependencies(params (string Owner, string Required)[] pairs)
    {
        using var stream = new MemoryStream();
        using var writer = new BinaryWriter(stream);
        writer.Write((uint)pairs.Length);
        foreach (var (owner, required) in pairs)
        {
            writer.Write(Encoding.ASCII.GetBytes(owner));
            writer.Write(Encoding.ASCII.GetBytes(required));
        }
        return stream.ToArray();
    }

    private static byte[] Column<T>(params T[] values) where T : struct
    {
        using var stream = new MemoryStream();
        using var writer = new BinaryWriter(stream);
        writer.Write(checked((uint)values.Length));
        foreach (var value in values)
        {
            switch (value)
            {
                case uint u32: writer.Write(u32); break;
                case ulong u64: writer.Write(u64); break;
                default: throw new InvalidOperationException($"unsupported column value {typeof(T)}");
            }
        }
        return stream.ToArray();
    }

    private static void WriteReference(BinaryWriter writer, string tag, uint row)
    {
        writer.Write(byte.MaxValue);
        writer.Write(Encoding.ASCII.GetBytes(tag));
        writer.Write(row);
    }

    private static byte[] Frame(params byte[][] sections)
    {
        var body = sections.SelectMany(section => section).ToArray();
        var frame = new byte[12 + body.Length];
        Encoding.ASCII.GetBytes("DGSN").CopyTo(frame, 0);
        BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(4), SnapshotEnvelope.FramingVersion);
        BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(8), checked((uint)body.Length));
        body.CopyTo(frame, 12);
        return frame;
    }

    private static byte[] Section(string tag, ushort version, byte[] payload)
    {
        var result = new byte[10 + payload.Length];
        Encoding.ASCII.GetBytes(tag).CopyTo(result, 0);
        BinaryPrimitives.WriteUInt16LittleEndian(result.AsSpan(4), version);
        BinaryPrimitives.WriteUInt32LittleEndian(result.AsSpan(6), checked((uint)payload.Length));
        payload.CopyTo(result, 10);
        return result;
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
