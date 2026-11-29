using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public class HexArrayTests
    {
        enum Cell { A = 1, B = 2, C = 5 }
        enum Small : byte { X = 1, Y = 7 }

        [Fact]
        public void EnumsUseTheirUnderlyingSize()
        {
            var cells = (Cell[])BuiltinReaders.HexArray("010000000500000002000000", typeof(Cell));
            Assert.Equal(new[] { Cell.A, Cell.C, Cell.B }, cells);
            var small = (Small[])BuiltinReaders.HexArray("0107", typeof(Small));
            Assert.Equal(new[] { Small.X, Small.Y }, small);
        }

        [Fact]
        public void CharsAreTwoBytes()
        {
            var chars = (char[])BuiltinReaders.HexArray("41004200", typeof(char));
            Assert.Equal(new[] { 'A', 'B' }, chars);
        }

        static YNode Scalar(string s) => new YNode { Kind = YKind.Scalar, Scalar = s };
        static YNode Map(params (string K, YNode V)[] entries)
        {
            var keys = new string[entries.Length];
            var vals = new YNode[entries.Length];
            for (int i = 0; i < entries.Length; i++) (keys[i], vals[i]) = entries[i];
            return new YNode { Kind = YKind.Map, Keys = keys, Values = vals };
        }
        static YNode Seq(params YNode[] items) => new YNode { Kind = YKind.Seq, Items = items };

        [Fact]
        public void HexArrayWithOpsPreservesBaseElementsAcrossGrowShrinkAndNestedEdits()
        {
            // 05df62fb = -77406459 (little-endian int32).
            var node = Map(
                ("__unbound_hex", Scalar("05df62fb")),
                ("ops", Seq(
                    Map(("size", Scalar("2"))),
                    Map(("index", Scalar("1")), ("value", Scalar("456875869"))),
                    Map(("size", Scalar("3"))),
                    Map(("index", Scalar("2")), ("value", Scalar("777")))
                ))
            );
            Assert.True(BuiltinReaders.IsHexOpLog(node));
            var list = BuiltinReaders.HexArrayWithOps(node, typeof(int), v => v.AsInt());
            Assert.Equal(new object[] { -77406459, 456875869, 777 }, list);

            // Shrink to 0 then grow to 2 fills with default(T) (0).
            var zeroThenGrow = Map(
                ("__unbound_hex", Scalar("0100000002000000")),
                ("ops", Seq(
                    Map(("size", Scalar("0"))),
                    Map(("size", Scalar("2"))),
                    Map(("index", Scalar("1")), ("value", Scalar("9")))
                ))
            );
            var list2 = BuiltinReaders.HexArrayWithOps(zeroThenGrow, typeof(int), v => v.AsInt());
            Assert.Equal(new object[] { 0, 9 }, list2);

            // Byte enum array with in-place edit (no size op).
            var enumNode = Map(
                ("__unbound_hex", Scalar("0107")),
                ("ops", Seq(
                    Map(("index", Scalar("0")), ("value", Scalar("7")))
                ))
            );
            var enumList = BuiltinReaders.HexArrayWithOps(enumNode, typeof(Small), v => (Small)(byte)v.AsInt());
            Assert.Equal(new object[] { Small.Y, Small.Y }, enumList);
        }
    }
}
