//! AAPCS64 scalar kernels. x0 is a 256-slot register file and w1 is the
//! batch length. Preserve d8..d15, x18 (platform), and all callee-saved GPRs.
use super::{operands, remainder, Instruction, Operator, Plan, Registers, Step};
use crate::runtime::numeric::map::REGISTERS;
use dynasmrt::{aarch64::Aarch64Relocation, DynasmApi, DynasmLabelApi, VecAssembler};
type Asm = VecAssembler<Aarch64Relocation>;

macro_rules! arm {
    ($asm:ident; $($op:tt)*) => {
        dynasmrt::dynasm!($asm; .arch aarch64; $($op)*)
    };
}

fn offset(slot: u8) -> u32 {
    8 * u32::from(slot)
}
impl Registers {
    fn read(&self, b: &mut Asm, slot: u8, scratch: u8) -> u8 {
        self.get(slot).unwrap_or_else(|| {
            arm!(b; ldr D(scratch),[x0,#offset(slot)]);
            scratch
        })
    }
    fn write(&self, b: &mut Asm, slot: u8, from: u8) {
        match self.get(slot) {
            Some(d) if d != from => arm!(b; fmov D(d),D(from)),
            None => arm!(b; str D(from),[x0,#offset(slot)]),
            _ => (),
        }
    }
    fn load(&self, b: &mut Asm) {
        for &(slot, d) in &self.live {
            arm!(b; ldr D(d),[x0,#offset(slot)]);
        }
    }
    fn save(&self, b: &mut Asm) {
        for &(slot, d) in &self.live {
            arm!(b; str D(d),[x0,#offset(slot)]);
        }
    }
    fn emit(&self, b: &mut Asm, s: Step) {
        use Instruction::*;
        let (d, [x, y, z]) = operands(s.op).unwrap();
        let dst = self.get(d).unwrap_or(0);
        if matches!(s.op, Rem(..)) && !s.unsigned_mod {
            self.save(b);
            // The helper may overwrite all our live SIMD registers. Maintain
            // a 16-byte aligned stack and frame chain across its call.
            arm!(b; stp x29,x30,[sp,#-32]!; mov x29,sp
                ; stp x0,x1,[sp,#16]
                ; ldr d0,[x0,#offset(x)]; ldr d1,[x0,#offset(y)]
                ; ldr x16, ->remainder; blr x16
                ; ldp x0,x1,[sp,#16]; ldp x29,x30,[sp],#32);
            self.load(b);
            self.write(b, d, 0);
            return;
        }
        let a = self.read(b, x, 0);
        if matches!(s.op, Copy(..)) {
            self.write(b, d, a);
            return;
        }
        if matches!(s.op, Neg(..)) {
            arm!(b; fneg D(dst),D(a));
            self.write(b, d, dst);
            return;
        }
        if matches!(s.op, Select(..)) {
            // Keep NZCV across the following loads. For NaN, VC fails and
            // CCMP supplies Z=1, selecting the false arm as for signed zero.
            arm!(b; fcmp D(a),#0.0; cset w2,ne; ccmp w2,wzr,#4,vc);
            let yes = self.read(b, y, 0);
            let no = self.read(b, z, 1);
            arm!(b; fcsel D(dst),D(yes),D(no),ne);
            self.write(b, d, dst);
            return;
        }
        let rhs = self.read(b, y, 1);
        match s.op {
            Add(..) => arm!(b; fadd D(dst),D(a),D(rhs)),
            Sub(..) => arm!(b; fsub D(dst),D(a),D(rhs)),
            Mul(..) => arm!(b; fmul D(dst),D(a),D(rhs)),
            Div(..) => arm!(b; fdiv D(dst),D(a),D(rhs)),
            Rem(..) => arm!(b; fcvtzu w2,D(a); fcvtzu w3,D(rhs)
                ; udiv w4,w2,w3; msub w2,w4,w3,w2; ucvtf D(dst),w2),
            Binary(op, ..) => {
                use Operator::*;
                // FCMP sets NZCV=0011 for unordered. Of these conditions
                // only NE should accept it.
                arm!(b; fcmp D(a),D(rhs));
                match op {
                    Lt => arm!(b; cset w2,mi),
                    Le => arm!(b; cset w2,ls),
                    Gt => arm!(b; cset w2,gt),
                    Ge => arm!(b; cset w2,ge),
                    Eq => arm!(b; cset w2,eq),
                    Ne => arm!(b; cset w2,ne),
                    _ => unreachable!(),
                }
                arm!(b; ucvtf D(dst),w2);
            }
            _ => unreachable!(),
        }
        self.write(b, d, dst);
    }
}

pub(super) fn emit(plan: &Plan) -> Option<Vec<u8>> {
    let mut b = Asm::new(0);
    // d0 and d1 serve as scratch registers and f64 helper arguments.
    let mut r = Registers::assign(plan, (2..8).chain(16..32));
    for step in plan.0.iter().filter(|s| s.coalesce) {
        let Instruction::Copy(d, x) = step.op else {
            unreachable!()
        };
        if let (Some(_), Some(src)) = (r.get(d), r.get(x)) {
            r.physical[d as usize] = Some(src);
            r.live.iter_mut().find(|v| v.0 == d).unwrap().1 = src;
        }
    }
    arm!(b; cbz w1, ->done);
    r.load(&mut b);
    arm!(b; ->again:);
    for &s in &plan.0 {
        r.emit(&mut b, s);
    }
    arm!(b; fmov d1,#1.0; fadd d2,d2,d1; subs w1,w1,#1; b.ne ->again);
    r.save(&mut b);
    arm!(b; ->done:; ret; .align 8; ->remainder:; .u64 remainder as *const () as u64);
    b.finalize().ok()
}

// v0/v1 are scratch for spilled reads. Preserve v8..v15.
// A slot without a register always has an up-to-date backing column.
#[derive(Clone, Copy)]
struct Vectors {
    slots: [Option<u8>; REGISTERS],
    free: u32,
}

impl Vectors {
    fn pin(&mut self, slot: u8) -> Option<u8> {
        if self.free == 0 {
            return None;
        }
        let reg = self.free.trailing_zeros() as u8;
        self.free &= self.free - 1;
        self.slots[slot as usize] = Some(reg);
        Some(reg)
    }

    fn release(&mut self, slot: u8) {
        if let Some(reg) = self.slots[slot as usize].take() {
            self.free |= 1 << reg;
        }
    }
}

/// Two lanes per NEON instruction. Preserve the scratch and descriptor
/// pointers across exact VELA helper calls, respecting the frame chain.
pub(super) fn emit_map(ops: &[super::Operation]) -> Option<Vec<u8>> {
    use crate::runtime::numeric::map::{Kernel::*, LANES};
    use vela_stdlib::number::Function::Sqrt;
    use Operator::{Add, Div, Mul, Sub};
    let mut b = Asm::new(0);
    arm!(b; stp x29,x30,[sp,#-32]!; mov x29,sp; stp x19,x20,[sp,#16]
        ; mov x19,x0; mov x20,x1);
    let mut index = 0;
    while index < ops.len() {
        let start = index;
        while index < ops.len() && ops[index].vector() {
            index += 1;
        }
        if start == index {
            let offset = (index * size_of::<super::Operation>()) as u32;
            arm!(b; mov x0,x19; add x1,x20,#offset; ldr x16, ->helper; blr x16);
            index += 1;
            continue;
        }
        // A helper clobbers all volatile vectors. Pin broadcasts only
        // across this stripe's loop, loading the current page on each call.
        // Leave at least eight registers for varying inputs and intermediates.
        let stripe = &ops[start..index];
        let mut last = [0; REGISTERS];
        let mut fixed = Vectors {
            slots: [None; REGISTERS],
            free: 0xffff_00fc,
        };
        let disp = |slot: u8, lane: usize| ((slot as usize * LANES + lane) * 8) as u32;
        for (i, op) in stripe.iter().enumerate() {
            for (slot, uniform) in [op.x, op.y].into_iter().zip(op.uniform) {
                last[slot as usize] = i;
                if uniform && fixed.slots[slot as usize].is_none() && fixed.free.count_ones() > 8 {
                    let r = fixed.pin(slot)?;
                    arm!(b; ldr Q(r),[x19,#disp(slot,0)]);
                }
            }
        }
        arm!(b; mov x9,x19; mov w10,#(LANES/8) as u32; stripe:);
        for lane in (0..8).step_by(2) {
            let mut regs = fixed;
            for (i, op) in stripe.iter().enumerate() {
                let mut read = |slot: u8, scratch: u8| {
                    let n = slot as usize;
                    if let Some(r) = regs.slots[n] {
                        return r;
                    }
                    let r = if last[n] > i {
                        regs.pin(slot).unwrap_or(scratch)
                    } else {
                        scratch
                    };
                    arm!(b; ldr Q(r),[x9,#disp(slot,lane)]);
                    r
                };
                let x = read(op.x, 0);
                let y = if op.x == op.y { x } else { read(op.y, 1) };
                // Resolve both operands before reusing either last-use
                // register. NEON reads both sources before writing d.
                for slot in [op.x, op.y] {
                    let n = slot as usize;
                    if last[n] == i && fixed.slots[n].is_none() {
                        regs.release(slot);
                    }
                }
                regs.release(op.target);
                let dst = if last[op.target as usize] > i {
                    regs.pin(op.target)
                } else {
                    None
                };
                let d = dst.unwrap_or(0);
                match op.op {
                    Binary(Add) => arm!(b;fadd V(d).d2,V(x).d2,V(y).d2),
                    Binary(Sub) => arm!(b;fsub V(d).d2,V(x).d2,V(y).d2),
                    Binary(Mul) => arm!(b;fmul V(d).d2,V(x).d2,V(y).d2),
                    Binary(Div) => arm!(b;fdiv V(d).d2,V(x).d2,V(y).d2),
                    Math(Sqrt) => arm!(b;fsqrt V(d).d2,V(x).d2),
                    _ => unreachable!(),
                }
                if !op.temporary || dst.is_none() {
                    arm!(b; str Q(d),[x9,#disp(op.target,lane)]);
                }
            }
        }
        arm!(b; add x9,x9,#64; subs w10,w10,#1; b.ne <stripe);
    }
    arm!(b; ldp x19,x20,[sp,#16]; ldp x29,x30,[sp],#32; ret
         ; .align 8; ->helper:; .u64 super::evaluate_column as *const () as u64);
    b.finalize().ok()
}
