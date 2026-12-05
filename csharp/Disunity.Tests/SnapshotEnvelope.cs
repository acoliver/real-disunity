using System.Buffers.Binary;
using System.Text;

internal enum SnapshotSectionError
{
    InvalidHeader,
    UnsupportedFramingVersion,
    TruncatedFrame,
    DuplicateSection,
    MissingSection,
    UnsupportedSectionVersion,
    UnsupportedRequiredSection,
    ColumnCountMismatch,
    InvalidSectionRow,
}

internal sealed class SnapshotSectionException(
    SnapshotSectionError kind, string? tag, uint foundVersion, string message) : Exception(message)
{
    internal SnapshotSectionError Kind { get; } = kind;
    internal string? Tag { get; } = tag;
    internal uint FoundVersion { get; } = foundVersion;
}

internal sealed class SnapshotSection(string tag, ushort version, ReadOnlyMemory<byte> payload)
{
    internal string Tag { get; } = tag;
    internal ushort Version { get; } = version;
    internal ReadOnlyMemory<byte> Payload { get; } = payload;
}

internal sealed class SnapshotEnvelope
{
    internal const uint FramingVersion = 30;
    private const int HeaderBytes = 12;
    private const int SectionHeaderBytes = 10;
    private readonly Dictionary<string, SnapshotSection> _sections;

    private SnapshotEnvelope(Dictionary<string, SnapshotSection> sections) => _sections = sections;

    internal SnapshotSection Require(string tag, ushort supportedVersion)
    {
        if (!_sections.TryGetValue(tag, out var section))
            throw new SnapshotSectionException(SnapshotSectionError.MissingSection, tag, 0, $"required section {tag} is missing");
        if (section.Version != supportedVersion)
            throw new SnapshotSectionException(SnapshotSectionError.UnsupportedSectionVersion, tag, section.Version,
                $"section {tag} has version {section.Version}, supported version is {supportedVersion}");
        return section;
    }

    internal static SnapshotEnvelope Read(ReadOnlyMemory<byte> frame)
    {
        var bytes = frame.Span;
        if (bytes.Length < HeaderBytes || !bytes[..4].SequenceEqual("DGSN"u8))
            throw Error(SnapshotSectionError.InvalidHeader, null, "snapshot header is truncated or has an invalid marker");
        var version = BinaryPrimitives.ReadUInt32LittleEndian(bytes.Slice(4, 4));
        if (version != FramingVersion)
            throw Error(SnapshotSectionError.UnsupportedFramingVersion, null, $"snapshot framing version {version} is unsupported");
        var bodyLength = BinaryPrimitives.ReadUInt32LittleEndian(bytes.Slice(8, 4));
        if (bodyLength != bytes.Length - HeaderBytes)
            throw Error(SnapshotSectionError.TruncatedFrame, null, "snapshot body length does not match its frame");
        return ReadSections(frame[HeaderBytes..]);
    }

    private static SnapshotEnvelope ReadSections(ReadOnlyMemory<byte> body)
    {
        var sections = new Dictionary<string, SnapshotSection>(StringComparer.Ordinal);
        var offset = 0;
        while (offset < body.Length)
        {
            if (sections.Count >= 1024 || body.Length - offset < SectionHeaderBytes)
                throw Error(SnapshotSectionError.TruncatedFrame, null, "section header exceeds the snapshot body");
            var header = body.Span.Slice(offset, SectionHeaderBytes);
            var tag = Encoding.Latin1.GetString(header[..4]);
            var version = BinaryPrimitives.ReadUInt16LittleEndian(header.Slice(4, 2));
            var length = BinaryPrimitives.ReadUInt32LittleEndian(header.Slice(6, 4));
            offset += SectionHeaderBytes;
            if (length > body.Length - offset)
                throw Error(SnapshotSectionError.TruncatedFrame, tag, $"section {tag} exceeds the snapshot body");
            var payloadLength = checked((int)length);
            if (!sections.TryAdd(tag, new SnapshotSection(tag, version, body.Slice(offset, payloadLength))))
                throw new SnapshotSectionException(SnapshotSectionError.DuplicateSection, tag, version, $"section {tag} appears more than once");
            offset += payloadLength;
        }
        return new SnapshotEnvelope(sections);
    }

    private static SnapshotSectionException Error(SnapshotSectionError kind, string? tag, string message) =>
        new(kind, tag, 0, message);
}
