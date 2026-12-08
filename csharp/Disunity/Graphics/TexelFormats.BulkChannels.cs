using System.Buffers.Binary;
using System.Runtime.CompilerServices;

namespace UnityEngine;

internal static partial class TexelFormats
{
    private interface IChannels
    {
        static abstract int Count { get; }
        static abstract int Red { get; }
        static abstract int Green { get; }
        static abstract int Blue { get; }
        static abstract int Alpha { get; }
    }

    private readonly struct R : IChannels
    {
        public static int Count => 1;
        public static int Red => 0;
        public static int Green => -1;
        public static int Blue => -1;
        public static int Alpha => -1;
    }

    private readonly struct Rg : IChannels
    {
        public static int Count => 2;
        public static int Red => 0;
        public static int Green => 1;
        public static int Blue => -1;
        public static int Alpha => -1;
    }

    private readonly struct Rgb : IChannels
    {
        public static int Count => 3;
        public static int Red => 0;
        public static int Green => 1;
        public static int Blue => 2;
        public static int Alpha => -1;
    }

    private readonly struct Rgba : IChannels
    {
        public static int Count => 4;
        public static int Red => 0;
        public static int Green => 1;
        public static int Blue => 2;
        public static int Alpha => 3;
    }

    private readonly struct Bgra : IChannels
    {
        public static int Count => 4;
        public static int Red => 2;
        public static int Green => 1;
        public static int Blue => 0;
        public static int Alpha => 3;
    }

    private readonly struct Argb : IChannels
    {
        public static int Count => 4;
        public static int Red => 1;
        public static int Green => 2;
        public static int Blue => 3;
        public static int Alpha => 0;
    }

    private readonly struct AlphaOnly : IChannels
    {
        public static int Count => 1;
        public static int Red => -1;
        public static int Green => -1;
        public static int Blue => -1;
        public static int Alpha => 0;
    }

    private static readonly float[] ByteColors = MakeByteColors();

    private static float[] MakeByteColors()
    {
        var colors = new float[256];
        for (var i = 0; i < colors.Length; i++) colors[i] = Unorm8((byte)i);
        return colors;
    }

    private readonly struct Bytes<T> : IPixel where T : struct, IChannels
    {
        public static int Size => T.Count;

        public static Color Read(ref byte p)
        {
            var c = Read32(ref p);
            return new(ByteColors[c.r], ByteColors[c.g], ByteColors[c.b], ByteColors[c.a]);
        }

        public static Color32 Read32(ref byte p) => new(
            Get(ref p, T.Red, T.Red < 0 ? (byte)255 : (byte)0),
            Get(ref p, T.Green, T.Red < 0 ? (byte)255 : (byte)0),
            Get(ref p, T.Blue, T.Red < 0 ? (byte)255 : (byte)0), Get(ref p, T.Alpha, 255));

        private static byte Get(ref byte p, int channel, byte missing) => channel < 0 ? missing : Unsafe.Add(ref p, channel);

        public static void Write(ref byte p, Color c)
        {
            Put(ref p, T.Red, c.r);
            Put(ref p, T.Green, c.g);
            Put(ref p, T.Blue, c.b);
            Put(ref p, T.Alpha, c.a);
        }

        private static void Put(ref byte p, int channel, float value)
        {
            if (channel >= 0) Unsafe.Add(ref p, channel) = ToUnorm8(value);
        }
    }

    private interface IWord
    {
        static abstract int Size { get; }
        static abstract float Read(ref byte p);
        static abstract void Write(ref byte p, float value);
    }

    private readonly struct Wide<TWord, T> : IPixel where TWord : struct, IWord where T : struct, IChannels
    {
        public static int Size => TWord.Size * T.Count;
        public static Color Read(ref byte p) => new(Get(ref p, T.Red, 0), Get(ref p, T.Green, 0), Get(ref p, T.Blue, 0), Get(ref p, T.Alpha, 1));
        public static Color32 Read32(ref byte p) => Read(ref p);
        private static float Get(ref byte p, int channel, float missing) => channel < 0 ? missing : TWord.Read(ref Unsafe.Add(ref p, channel * TWord.Size));

        public static void Write(ref byte p, Color c)
        {
            Put(ref p, T.Red, c.r);
            Put(ref p, T.Green, c.g);
            Put(ref p, T.Blue, c.b);
            Put(ref p, T.Alpha, c.a);
        }

        private static void Put(ref byte p, int channel, float value)
        {
            if (channel >= 0) TWord.Write(ref Unsafe.Add(ref p, channel * TWord.Size), value);
        }
    }

    private readonly struct UNorm16 : IWord
    {
        public static int Size => 2;
        public static float Read(ref byte p) => Load16(ref p) / 65535f;
        public static void Write(ref byte p, float value) => Store16(ref p, ToUnorm16(value));
    }

    private readonly struct HalfWord : IWord
    {
        public static int Size => 2;
        public static float Read(ref byte p) => (float)BitConverter.UInt16BitsToHalf(Load16(ref p));
        public static void Write(ref byte p, float value) => Store16(ref p, BitConverter.HalfToUInt16Bits((Half)value));
    }

    private readonly struct FloatWord : IWord
    {
        public static int Size => 4;
        public static float Read(ref byte p) => BitConverter.Int32BitsToSingle(LittleEndian(Unsafe.ReadUnaligned<int>(ref p)));
        public static void Write(ref byte p, float value) => Unsafe.WriteUnaligned(ref p, LittleEndian(BitConverter.SingleToInt32Bits(value)));
        private static int LittleEndian(int value) => BitConverter.IsLittleEndian ? value : BinaryPrimitives.ReverseEndianness(value);
    }

    private static ushort Load16(ref byte p) => LittleEndian16(Unsafe.ReadUnaligned<ushort>(ref p));
    private static void Store16(ref byte p, ushort value) => Unsafe.WriteUnaligned(ref p, LittleEndian16(value));
    private static ushort LittleEndian16(ushort value) => BitConverter.IsLittleEndian ? value : BinaryPrimitives.ReverseEndianness(value);

    private interface IPacked
    {
        static abstract int RedShift { get; }
        static abstract int GreenShift { get; }
        static abstract int BlueShift { get; }
        static abstract int AlphaShift { get; }
        static abstract int RedMax { get; }
        static abstract int GreenMax { get; }
        static abstract int BlueMax { get; }
    }

    private readonly struct Packed<T> : IPixel where T : struct, IPacked
    {
        public static int Size => 2;
        public static Color Read(ref byte p)
        {
            var v = Load16(ref p);
            return new(Channel(v, T.RedShift, T.RedMax), Channel(v, T.GreenShift, T.GreenMax),
                Channel(v, T.BlueShift, T.BlueMax), T.AlphaShift < 0 ? 1 : Channel(v, T.AlphaShift, 15));
        }
        private static float Channel(ushort value, int shift, int max) => ((value >> shift) & max) / (float)max;
        public static Color32 Read32(ref byte pixel) => Read(ref pixel);
        public static void Write(ref byte p, Color c) => Store16(ref p, (ushort)(
            (Bits(c.r, T.RedMax) << T.RedShift) | (Bits(c.g, T.GreenMax) << T.GreenShift) |
            (Bits(c.b, T.BlueMax) << T.BlueShift) | (T.AlphaShift < 0 ? 0 : Bits(c.a, 15) << T.AlphaShift)));
    }

    private readonly struct Rgb565 : IPacked
    {
        public static int RedShift => 11;
        public static int GreenShift => 5;
        public static int BlueShift => 0;
        public static int AlphaShift => -1;
        public static int RedMax => 31;
        public static int GreenMax => 63;
        public static int BlueMax => 31;
    }

    private readonly struct Rgba4444 : IPacked
    {
        public static int RedShift => 12;
        public static int GreenShift => 8;
        public static int BlueShift => 4;
        public static int AlphaShift => 0;
        public static int RedMax => 15;
        public static int GreenMax => 15;
        public static int BlueMax => 15;
    }

    private readonly struct Argb4444 : IPacked
    {
        public static int RedShift => 8;
        public static int GreenShift => 4;
        public static int BlueShift => 0;
        public static int AlphaShift => 12;
        public static int RedMax => 15;
        public static int GreenMax => 15;
        public static int BlueMax => 15;
    }
}
