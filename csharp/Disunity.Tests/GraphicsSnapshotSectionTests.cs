using System.Buffers.Binary;
using System.Text;

internal static class GraphicsSnapshotSectionTests
{
    internal static void Run()
    {
        ReadsReorderedSectionsAndSkipsUnknown();
        RejectsMissingRequiredSection();
        RejectsUnsupportedRequiredVersion();
        RejectsDuplicateSections();
        IndependentColumnsCoexist();
        RejectsTruncatedAndOverflowingSections();
        Console.WriteLine("PASS: managed graphics snapshot section fixtures");
    }

    private static void ReadsReorderedSectionsAndSkipsUnknown()
    {
        var frame = Frame(Section("TEST", 1, [1, 2]), Section("JUNK", 77, [8, 9, 10]), Section("NEXT", 2, [3]));
        var envelope = SnapshotEnvelope.Read(frame);
        Expect.Sequence(new byte[] { 1, 2 }, envelope.Require("TEST", 1).Payload.ToArray(), "section payload");
        Expect.Sequence(new byte[] { 3 }, envelope.Require("NEXT", 2).Payload.ToArray(), "reordered section payload");
    }

    private static void IndependentColumnsCoexist()
    {
        var rows = Section("BASE", 1, [2, 0, 0, 0, 1, 2]);
        var alpha = Section("ALPH", 1, [2, 0, 0, 0, 11, 12]);
        var beta = Section("BETA", 1, [2, 0, 0, 0, 21, 22]);
        foreach (var frame in new[] { Frame(rows, alpha, beta), Frame(rows, beta, alpha) })
        {
            Expect.Sequence(ReadFixtureColumn(Frame(rows, alpha), "ALPH"), ReadFixtureColumn(frame, "ALPH"), "alpha reader skips beta");
            Expect.Sequence(ReadFixtureColumn(Frame(rows, beta), "BETA"), ReadFixtureColumn(frame, "BETA"), "beta reader skips alpha");
            Expect.Sequence(new byte[] { 11, 12, 21, 22 },
                ReadFixtureColumn(frame, "ALPH").Concat(ReadFixtureColumn(frame, "BETA")), "both columns survive in one frame");
        }
        var duplicate = Expect.Catch<SnapshotSectionException>(() => SnapshotEnvelope.Read(Frame(rows, alpha, alpha)), "same-tag collision");
        Require(duplicate.Kind == SnapshotSectionError.DuplicateSection && duplicate.Tag == "ALPH", "collision names the shared tag");
    }

    private static byte[] ReadFixtureColumn(byte[] frame, string tag)
    {
        var envelope = SnapshotEnvelope.Read(frame);
        var rows = envelope.Require("BASE", 1).Payload.Span;
        var column = envelope.Require(tag, 1).Payload.Span;
        uint count = BinaryPrimitives.ReadUInt32LittleEndian(rows);
        Require(count == rows.Length - 4 && count == column.Length - 4
            && count == BinaryPrimitives.ReadUInt32LittleEndian(column), $"{tag} must have one value per row");
        return column[4..].ToArray();
    }

    private static void RejectsMissingRequiredSection()
    {
        var envelope = SnapshotEnvelope.Read(Frame(Section("TEST", 1, [])));
        var error = Expect.Catch<SnapshotSectionException>(() => envelope.Require("WORK", 1), "missing required section");
        Require(error.Kind == SnapshotSectionError.MissingSection && error.Tag == "WORK", "missing section error identifies its tag");
    }

    private static void RejectsUnsupportedRequiredVersion()
    {
        var envelope = SnapshotEnvelope.Read(Frame(Section("WORK", 2, [])));
        var error = Expect.Catch<SnapshotSectionException>(() => envelope.Require("WORK", 1), "unsupported required version");
        Require(error.Kind == SnapshotSectionError.UnsupportedSectionVersion && error.Tag == "WORK" && error.FoundVersion == 2,
            "unsupported version error carries the section and version");
    }

    private static void RejectsDuplicateSections()
    {
        var error = Expect.Catch<SnapshotSectionException>(
            () => SnapshotEnvelope.Read(Frame(Section("WORK", 1, []), Section("WORK", 1, []))), "duplicate tags");
        Require(error.Kind == SnapshotSectionError.DuplicateSection && error.Tag == "WORK", "duplicate error identifies its tag");
    }

    private static void RejectsTruncatedAndOverflowingSections()
    {
        var complete = Frame(Section("WORK", 1, [7]));
        var truncated = complete[..^1];
        AssertFrameError(truncated, SnapshotSectionError.TruncatedFrame, "truncated payload");
        var overflow = complete.ToArray();
        BinaryPrimitives.WriteUInt32LittleEndian(overflow.AsSpan(18, 4), uint.MaxValue);
        AssertFrameError(overflow, SnapshotSectionError.TruncatedFrame, "section length overflow");
    }

    private static void AssertFrameError(byte[] frame, SnapshotSectionError expected, string context)
    {
        var error = Expect.Catch<SnapshotSectionException>(() => SnapshotEnvelope.Read(frame), context);
        Require(error.Kind == expected, $"{context}: expected {expected}, got {error.Kind}");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    private static byte[] Frame(params byte[][] sections)
    {
        var body = sections.SelectMany(section => section).ToArray();
        var frame = new byte[12 + body.Length];
        Encoding.ASCII.GetBytes("DGSN").CopyTo(frame, 0);
        BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(4, 4), SnapshotEnvelope.FramingVersion);
        BinaryPrimitives.WriteUInt32LittleEndian(frame.AsSpan(8, 4), checked((uint)body.Length));
        body.CopyTo(frame, 12);
        return frame;
    }

    private static byte[] Section(string tag, ushort version, byte[] payload)
    {
        var result = new byte[10 + payload.Length];
        Encoding.ASCII.GetBytes(tag).CopyTo(result, 0);
        BinaryPrimitives.WriteUInt16LittleEndian(result.AsSpan(4, 2), version);
        BinaryPrimitives.WriteUInt32LittleEndian(result.AsSpan(6, 4), checked((uint)payload.Length));
        payload.CopyTo(result, 10);
        return result;
    }
}
