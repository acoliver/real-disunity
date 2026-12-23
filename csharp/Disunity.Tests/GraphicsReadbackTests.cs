using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

internal static unsafe class GraphicsReadbackTests
{
    private static int _receiverStatus;

    [ManagedTest("--verify-graphics-readback", Early = true)]
    internal static void Run()
    {
        var original = GraphicsProbe.TakeFromHost;
        _receiverStatus = 0;
        GraphicsProbe.TakeFromHost = &InvalidRow;
        try
        {
            var error = Expect.Catch<InvalidOperationException>(
                () => GraphicsProbe.Observe(GraphicsProbe.Sections.Work, world: 0),
                "readback must surface a receiver failure after returning from the host");
            Expect.Equal(1, _receiverStatus, "receiver reported failure across the native boundary");
            Expect.Equal("unknown typed work observation 4294967295", error.InnerException?.Message,
                "readback preserves the receiver diagnostic");
            Console.WriteLine("PASS: typed readback reports receiver exceptions after the native call returns");
        }
        finally { GraphicsProbe.TakeFromHost = original; }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int InvalidRow(ulong world, uint sections, nint context,
        delegate* unmanaged[Cdecl]<nint, uint, void*, int> receive)
    {
        _receiverStatus = receive(context, uint.MaxValue, null);
        // Even a host that reports success must not hide the receiver's error.
        return 0;
    }
}
