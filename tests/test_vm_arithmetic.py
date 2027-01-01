"""Cross-check scalar arithmetic and conversion costs with numeric execution toggled."""

import unittest

from vela import Compiler


class ArithmeticParityTests(unittest.TestCase):
    def compare(self, body):
        def run(numeric):
            vm = Compiler("vela! 0.3;" + body, numeric=numeric)
            out = vm.compile()
            return out, vm.steps, vm.allocated

        self.assertEqual(run(False), run(True))

    def test_binary64_and_shift_boundaries(self):
        # Reciprocal results expose signed zeros that SVG would serialize as 0.
        self.compare("""
            const values=[-0,0,1,-1,-3.9,5e-324,1.7976931348623157e308,
                2147483648,-2147483649,4294967297,-4294967297,9007199254740991,
                9223372036854775808,NaN,Infinity,-Infinity,null,undefined,true,false];
            const rows=[];
            for(const a of values){
                rows.push([!a,+a,-a,~a,1/a,1/(-a),a===a]);
                for(const b of [-0,0,1,-1,31,32,33,NaN,Infinity,false,null,undefined]){
                    rows.push([a+b,a-b,a*b,a/b,a%b,1/(a%b),a**b,
                        a|b,a&b,a^b,a<<b,a>>b,a>>>b,
                        a<b,a>b,a<=b,a>=b,a===b,a!==b]);
                }
            }
            svg! results=$(rows.join("|"));
        """)

    def test_shared_conversions_identity_and_utf16(self):
        self.compare(r"""
            const xs=[], obj={}, rows=[];
            for(const x of [xs,[],obj,{},[42],true,0,""," 0x21 ","\u{1f600}","\ue000"]){
                rows.push([!x,x===xs,x===obj,typeof (x||0),x+"!",+x,~x,
                    x-1,x>>>1,x<"\ue000",x>0,x===0]);
            }
            svg! results=$(rows.join("|"));
        """)
