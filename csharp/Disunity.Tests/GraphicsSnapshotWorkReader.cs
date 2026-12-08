using Disunity.Hosting;
using Disunity.Native;

internal static unsafe partial class CommandWireReader
{
    private const ushort WorkSectionVersion = 3;
    private const byte SectionReference = byte.MaxValue;

    internal static WorkRecord[] Work(ReadOnlyMemory<byte> frame)
    {
        var envelope = SnapshotEnvelope.Read(frame);
        var dependencies = ReadDependencies(envelope);
        RequireDependencies(envelope, dependencies, "DEPS");
        RequireDependencies(envelope, dependencies, "WORK");
        var work = new Cursor(envelope.Require("WORK", WorkSectionVersion).Payload);
        var records = new WorkRecord[work.Count()];
        var tables = new WorkTables(envelope, dependencies);
        for (var index = 0; index < records.Length; index++)
        {
            var kind = work.U8();
            records[index] = kind switch
            {
                SectionReference => tables.Read(work.Tag(), work.U32()),
                13 or 14 or 23 => SectionRowError("WORK", (uint)index),
                _ => Read(kind, work),
            };
        }
        work.Finish();
        tables.Finish();
        return records;
    }

    internal static byte[] Snapshot(ulong world)
    {
        uint length;
        DisunityHost.ThrowIfError(NativeBindings.disunity_graphics_snapshot(world, 0, null, 0, &length));
        var bytes = new byte[length];
        fixed (byte* pointer = bytes)
            DisunityHost.ThrowIfError(NativeBindings.disunity_graphics_snapshot(world, 0, pointer, length, &length));
        return bytes;
    }

    internal static int Count(byte[] frame, string tag, ReadOnlySpan<byte> value)
    {
        var section = SnapshotEnvelope.Read(frame).Require(tag, SectionVersion(tag)).Payload.Span;
        var count = 0;
        for (var offset = 0; offset + value.Length <= section.Length; offset++)
            if (section.Slice(offset, value.Length).SequenceEqual(value)) count++;
        return count;
    }

    internal static byte[] SectionBytes(byte[] frame, string tag) => SnapshotEnvelope.Read(frame).Require(tag, SectionVersion(tag)).Payload.ToArray();

    private sealed class WorkTables(SnapshotEnvelope envelope, (string Owner, string Required)[] dependencies)
    {
        private Table? _batches, _lists;
        private BatchColumns? _columns;

        internal WorkRecord Read(string tag, uint row) => tag switch
        {
            "BATC" => Batch(row),
            "LIST" => List(row),
            _ => throw SectionError(SnapshotSectionError.UnsupportedRequiredSection, tag, $"unsupported work provider {tag}"),
        };

        private WorkRecord Batch(uint row)
        {
            if (_batches is null)
            {
                _batches = Open("BATC");
                _columns = ReadBatchColumns(envelope, _batches.Length);
            }
            return BatchWithColumns(ReadBatch(_batches.Next(row)), _columns!, (int)row);
        }

        private WorkRecord List(uint row)
        {
            _lists ??= Open("LIST");
            var input = _lists.Next(row);
            var opcode = input.U8();
            return opcode is 13 or 14 ? CommandWireReader.Read(opcode, input) : SectionRowError("LIST", row);
        }

        private Table Open(string tag)
        {
            var section = envelope.Require(tag, SectionVersion(tag));
            RequireDependencies(envelope, dependencies, tag);
            return new Table(tag, new Cursor(section.Payload));
        }

        internal void Finish()
        {
            _batches?.Finish();
            _lists?.Finish();
        }
    }

    private sealed class Table(string tag, Cursor input)
    {
        internal int Length { get; } = input.Count();
        private uint _next;

        internal Cursor Next(uint row)
        {
            if (row != _next || row >= Length) SectionRowError(tag, row);
            _next++;
            return input;
        }

        internal void Finish()
        {
            if (_next != Length) SectionRowError(tag, _next);
            input.Finish();
        }
    }

    private static WorkRecord SectionRowError(string tag, uint row) =>
        throw SectionError(SnapshotSectionError.InvalidSectionRow, tag, $"invalid section row {row}");

    private static WorkRecord ReadBatch(Cursor input)
    {
        var mesh = input.U64();
        var material = input.U64();
        var submesh = input.U32();
        var pass = input.I32();
        var buffer = input.U64();
        var offset = input.U64();
        var size = input.U64();
        var metadata = string.Join(",", input.List(() => $"{input.Text()}={input.U32()}"));
        var visible = string.Join(",", input.List(input.U32));
        var tags = string.Join(",", input.List(input.Text));
        var line = $"DrawMeshBatch mesh={mesh} material={material} submesh={submesh} pass={pass} buffer={buffer} window={offset}+{size} metadata=[{metadata}] visible=[{visible}] tags=[{tags}]";
        return new WorkRecord { Tag = 23, Line = line };
    }

    private static BatchColumns ReadBatchColumns(SnapshotEnvelope envelope, int rows)
    {
        var columns = new BatchColumns(
            ReadColumn32(envelope.Require("BLYR", 1), rows),
            ReadColumn64(envelope.Require("BLST", 1), rows),
            ReadColumn32(envelope.Require("BSPL", 1), rows),
            ReadColumn32(envelope.Require("BFLG", 1), rows));
        return columns;
    }

    private static uint[] ReadColumn32(SnapshotSection section, int expected)
    {
        var input = new Cursor(section.Payload);
        var count = input.U32();
        if (count != expected) throw SectionError(SnapshotSectionError.ColumnCountMismatch, section.Tag, "batch column count does not match BATC");
        var values = new uint[count];
        for (var index = 0; index < values.Length; index++) values[index] = input.U32();
        input.Finish();
        return values;
    }

    private static ulong[] ReadColumn64(SnapshotSection section, int expected)
    {
        var input = new Cursor(section.Payload);
        var count = input.U32();
        if (count != expected) throw SectionError(SnapshotSectionError.ColumnCountMismatch, section.Tag, "batch column count does not match BATC");
        var values = new ulong[count];
        for (var index = 0; index < values.Length; index++) values[index] = input.U64();
        input.Finish();
        return values;
    }

    private static WorkRecord BatchWithColumns(WorkRecord batch, BatchColumns columns, int row) => new()
    {
        Tag = batch.Tag,
        BatchList = columns.Lists[row],
        Line = $"{batch.Line} layer={columns.Layers[row]} split={columns.SplitVisibility[row]} flags={columns.Flags[row]}"
    };

    private static (string Owner, string Required)[] ReadDependencies(SnapshotEnvelope envelope)
    {
        var input = new Cursor(envelope.Require("DEPS", 1).Payload);
        var count = input.Count();
        if (count > 1024) throw SectionError(SnapshotSectionError.TruncatedFrame, "DEPS", "dependency count exceeds its limit");
        var result = new (string, string)[count];
        for (var index = 0; index < count; index++) result[index] = (input.Tag(), input.Tag());
        input.Finish();
        return result;
    }

    private static void RequireDependencies(SnapshotEnvelope envelope, (string Owner, string Required)[] dependencies, string owner)
    {
        var visited = new HashSet<string>(StringComparer.Ordinal) { owner };
        var pending = new Stack<string>();
        pending.Push(owner);
        while (pending.TryPop(out var tag))
        {
            foreach (var (source, required) in dependencies)
            {
                if (source != tag || !visited.Add(required)) continue;
                if (required is not ("WORK" or "LIST" or "BATC" or "BLST" or "BLYR" or "BSPL" or "BFLG" or "DEPS"))
                    throw SectionError(SnapshotSectionError.UnsupportedRequiredSection, required, $"section {tag} requires unsupported section {required}");
                envelope.Require(required, SectionVersion(required));
                pending.Push(required);
            }
        }
    }

    private static ushort SectionVersion(string tag) => tag == "WORK" ? WorkSectionVersion : (ushort)1;

    private static SnapshotSectionException SectionError(SnapshotSectionError kind, string tag, string message) =>
        new(kind, tag, 0, message);

    private sealed record BatchColumns(uint[] Layers, ulong[] Lists, uint[] SplitVisibility, uint[] Flags);
}
