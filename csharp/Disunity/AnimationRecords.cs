// The nested records of the animation ABI. csbindgen emits only the records an
// export signature names, so the key and component-curve records the managed
// side builds by address are declared here, matching crates/disunity-ffi/src/animation.rs.
using System.Runtime.InteropServices;

namespace Disunity.Native;

[StructLayout(LayoutKind.Sequential)]
internal unsafe struct DisunityKey
{
    public float time;
    public float value;
    public float in_slope;
    public float out_slope;
    public float in_weight;
    public float out_weight;
    public uint weighted_mode;
}

[StructLayout(LayoutKind.Sequential)]
internal unsafe struct DisunityCurve
{
    public uint channel;
    public uint count;
    public ulong keys;
}
