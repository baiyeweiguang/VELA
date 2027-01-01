//! SysV kernels for x86-64. SSE2, no fast math. rdi points to
//! 256 binary64 slots, esi holds the size of a precharged execution batch.
use super::{operands, remainder, Instruction, Operator, Plan, Registers, Step};
use dynasmrt::{x64::X64Relocation, DynasmApi, DynasmLabelApi, VecAssembler};
type Asm = VecAssembler<X64Relocation>;

// dynasm's default target is the proc macro host. Set the emitted ISA
// explicitly in every expansion for cross compilation.
macro_rules! x64 {
    ($asm:ident; $($op:tt)*) => {
        dynasmrt::dynasm!($asm; .arch x64; $($op)*)
    };
}

fn offset(slot: u8) -> i32 {
    8 * i32::from(slot)
}
impl Registers {
    fn read(&self, b: &mut Asm, to: u8, slot: u8) {
        match self.get(slot) {
            Some(r) if r != to => x64!(b; movapd Rx(to),Rx(r)),
            None => x64!(b;movsd Rx(to),QWORD [rdi+offset(slot)]),
            _ => (),
        }
    }
    fn write(&self, b: &mut Asm, slot: u8, from: u8) {
        match self.get(slot) {
            Some(r) if r != from => x64!(b;movapd Rx(r),Rx(from)),
            None => x64!(b;movsd QWORD [rdi+offset(slot)],Rx(from)),
            _ => (),
        }
    }
    fn load(&self, b: &mut Asm) {
        for &(slot, r) in &self.live {
            x64!(b;movsd Rx(r),QWORD [rdi+offset(slot)]);
        }
    }
    fn save(&self, b: &mut Asm) {
        for &(slot, r) in &self.live {
            x64!(b;movsd QWORD [rdi+offset(slot)],Rx(r));
        }
    }
    fn emit(&self, b: &mut Asm, s: Step) {
        use Instruction::*;
        let (d, [x, y, z]) = operands(s.op).unwrap();
        // Preserve a right operand that aliases the destination.
        let dst = if d == y && x != y {
            0
        } else {
            self.get(d).unwrap_or(0)
        };
        if matches!(s.op, Rem(..)) && !s.unsigned_mod {
            // XMMs are caller-saved. Preserve the two arguments and align rsp.
            self.save(b);
            self.read(b, 0, x);
            self.read(b, 1, y);
            x64!(b; push rdi; push rsi; sub rsp,8
                ; mov rax,QWORD remainder as *const () as i64
                ; call rax; add rsp,8; pop rsi; pop rdi);
            self.load(b);
            self.write(b, d, 0);
            return;
        }
        if let Select(..) = s.op {
            // UCOMISD sets ZF for both zero and unordered (NaN) inputs.
            self.read(b, 0, x);
            x64!(b; xorpd xmm1,xmm1; ucomisd xmm0,xmm1; je >falsy);
            self.read(b, dst, y);
            x64!(b; jmp >end; falsy:);
            self.read(b, dst, z);
            x64!(b; end:);
            self.write(b, d, dst);
            return;
        }
        if let Binary(op, ..) = s.op {
            self.read(b, 0, x);
            self.read(b, 1, y);
            // "Above" and "above or equal" both reject unordered operands.
            use Operator::*;
            match op {
                Lt => x64!(b; ucomisd xmm1,xmm0; seta al),
                Le => x64!(b; ucomisd xmm1,xmm0; setae al),
                Gt => x64!(b; ucomisd xmm0,xmm1; seta al),
                Ge => x64!(b; ucomisd xmm0,xmm1; setae al),
                Eq => x64!(b; ucomisd xmm0,xmm1; sete al; setnp dl; and al,dl),
                Ne => x64!(b; ucomisd xmm0,xmm1; setne al; setp dl; or al,dl),
                _ => unreachable!(),
            }
            x64!(b; movzx eax,al; cvtsi2sd Rx(dst),eax);
            self.write(b, d, dst);
            return;
        }
        self.read(b, dst, x);
        macro_rules! binary {
            ($instruction:ident) => {match self.get(y) {
                Some(r) => x64!(b; $instruction Rx(dst),Rx(r)),
                None => x64!(b; $instruction Rx(dst),QWORD [rdi+offset(y)]),
            }}
        }
        match s.op {
            Add(..) => binary!(addsd),
            Sub(..) => binary!(subsd),
            Mul(..) => binary!(mulsd),
            Div(..) => binary!(divsd),
            Rem(..) => {
                // Both inputs fit u32; the divisor is positive and invariant.
                x64!(b; cvttsd2si rax,Rx(dst)
                    ; cvttsd2si rcx,QWORD [rdi+offset(y)]
                    ; xor edx,edx; div ecx; mov eax,edx; cvtsi2sd Rx(dst),rax);
            }
            Neg(..) => x64!(b; movq rax,Rx(dst); btc rax,63; movq Rx(dst),rax),
            Copy(..) => (),
            _ => unreachable!(),
        }
        self.write(b, d, dst);
    }
}

pub(super) fn emit(plan: &Plan) -> Option<Vec<u8>> {
    let mut b = Asm::new(0);
    // XMM0 and XMM1 are reserved for scratch and for the floating % helper.
    let r = Registers::assign(plan, 2..16);
    x64!(b; test esi,esi; jz ->done);
    r.load(&mut b);
    x64!(b; ->again:);
    for &s in &plan.0 {
        r.emit(&mut b, s);
    }
    x64!(b; addsd xmm2,QWORD [->one]; dec esi; jnz ->again);
    r.save(&mut b);
    x64!(b; ->done:; ret; ->one:; .u64 1.0f64.to_bits());
    b.finalize().ok()
}

/// The packed ABI takes a scratch frame and immutable operation descriptors.
/// Keep both pointers callee-saved. The stack is 16-byte aligned for helpers.
pub(super) fn emit_map(ops: &[super::Operation]) -> Option<Vec<u8>> {
    let code = emit_stripes(ops, 8)?;
    if code.len() <= super::MAX_CODE {
        return Some(code);
    }
    // Long maps can exceed the executable budget with four unrolled
    // SSE2 pairs. Keep the same operations and halve the loop body.
    emit_stripes(ops, 4)
}

fn emit_stripes(ops: &[super::Operation], lanes: usize) -> Option<Vec<u8>> {
    use crate::runtime::numeric::map::{Kernel::*, LANES};
    use vela_stdlib::number::Function::Sqrt;
    use Operator::{Add, Div, Mul, Sub};
    let mut b = Asm::new(0);
    x64!(b; push r12; push r13; sub rsp,8; mov r12,rdi; mov r13,rsi);
    for (index, op) in ops.iter().enumerate() {
        if !matches!(op.op, Binary(Add | Sub | Mul | Div) | Math(Sqrt)) {
            let offset = (index * size_of::<super::Operation>()) as i32;
            x64!(b; mov rdi,r12; lea rsi,[r13+offset]
                ; mov rax,QWORD super::evaluate_column as *const () as i64
                ; call rax);
            continue;
        }
        x64!(b; xor eax,eax; stripe:);
        for lane in (0..lanes).step_by(2) {
            let disp = |slot: u8| ((slot as usize * LANES + lane) * 8) as i32;
            x64!(b; movupd xmm0,[r12+rax+disp(op.x)]);
            if op.op != Math(Sqrt) {
                x64!(b; movupd xmm1,[r12+rax+disp(op.y)]);
            }
            match op.op {
                Binary(Add) => x64!(b;addpd xmm0,xmm1),
                Binary(Sub) => x64!(b;subpd xmm0,xmm1),
                Binary(Mul) => x64!(b;mulpd xmm0,xmm1),
                Binary(Div) => x64!(b;divpd xmm0,xmm1),
                Math(Sqrt) => x64!(b;sqrtpd xmm0,xmm0),
                _ => unreachable!(),
            }
            x64!(b; movupd [r12+rax+disp(op.target)],xmm0);
        }
        x64!(b; add eax,BYTE (lanes * 8) as i8; cmp eax,(LANES * 8) as i32; jb <stripe);
    }
    x64!(b; add rsp,8; pop r13; pop r12; ret);
    b.finalize().ok()
}
