using System.Buffers.Binary;
using Disunity.Hosting;
using UnityEngine;

namespace PortableFixture;

internal static class FlushRecoveryFixture
{
    internal static void Run()
    {
        var warnings = new List<string>();
        void OnLog(string condition, string stackTrace, LogType type)
        {
            if (type == LogType.Warning && condition.EndsWith("; the call used the contents the CPU holds", StringComparison.Ordinal))
                warnings.Add(condition);
        }

        Application.logMessageReceived += OnLog;
        try
        {
            using var buffer = new ComputeBuffer(1, 4);
            buffer.SetData(new byte[] { 0x12, 0x34, 0x56, 0x78 });
            var shader = DisunityHost.RegisterComputeShader("Fixture/FlushRecovery", "flush-recovery.fixture", 1,
                [("Write", [1u, 1u, 1u])]);
            shader.SetBuffer(0, "_Output", buffer);
            int[] groups = [11, 13, 17, 19, 23, 29];
            var bytes = new byte[4];
            for (var step = 0; step < groups.Length; step++)
            {
                shader.Dispatch(0, groups[step], 2, 1);
                Array.Fill(bytes, (byte)0xee);
                buffer.GetData(bytes);
                // Transport the managed observations through the host's existing object export.
                Report(BinaryPrimitives.ReadUInt16LittleEndian(bytes),
                    BinaryPrimitives.ReadUInt16LittleEndian(bytes.AsSpan(2)), 100 + step);
            }
            Report(warnings.Count(message => message.Contains("portable flush cause A", StringComparison.Ordinal)),
                warnings.Count(message => message.Contains("portable flush cause B", StringComparison.Ordinal)),
                100 + groups.Length);
            Report(warnings.Count, 0, 101 + groups.Length);
        }
        finally { Application.logMessageReceived -= OnLog; }
    }

    private static void Report(int x, int y, int z) =>
        DisunityHost.CreateGameObject().Transform.position = new Vector3(x, y, z);
}
