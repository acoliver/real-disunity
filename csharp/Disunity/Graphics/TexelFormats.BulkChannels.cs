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

    private readonly struct Bytes<T> : IPixel where T : struct, IChannels
    {
        public static int Size => T.Count;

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
        static abstract void Write(ref byte p, float value);
    }

    private readonly struct Wide<TWord, T> : IPixel where TWord : struct, IWord where T : struct, IChannels
    {
        public static int Size => TWord.Size * T.Count;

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
        public static void Write(ref byte p, float value) => Store16(ref p, ToUnorm16(value));
    }

    private readonly struct HalfWord : IWord
    {
        public static int Size => 2;
        public static void Write(ref byte p, float value) => Store16(ref p, BitConverter.HalfToUInt16Bits((Half)value));
    }

    private readonly struct FloatWord : IWord
    {
        public static int Size => 4;
        public static void Write(ref byte p, float value) => Unsafe.WriteUnaligned(ref p, LittleEndian(BitConverter.SingleToInt32Bits(value)));
        private static int LittleEndian(int value) => BitConverter.IsLittleEndian ? value : BinaryPrimitives.ReverseEndianness(value);
    }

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
