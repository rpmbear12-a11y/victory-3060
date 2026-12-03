//! SSE4a's `extrq` / `insertq` with immediate field lengths and positions, as plain SSE2 code
//! that a jump at the instruction's place runs instead: the same XMM registers out as the
//! emulation in `console_insn.rs` gives (`decode::extrq` / `decode::insertq` on the low
//! quadword, the high one zeroed), and no general register, flag or byte of memory changed
//! (the one scratch XMM register `insertq` needs is kept below the stack pointer and put back).
//!
//! Kept apart from the Windows code so that the generated stubs can be run and compared, bit
//! for bit, with the emulation on any x86-64 host.

/// `jmp rel32` at `at` to `to`, if it reaches.
pub(crate) fn jump(at: usize, to: usize) -> Option<[u8; 5]> {
    let rel = i32::try_from(to as i64 - (at as i64 + 5)).ok()?;
    let [a, b, c, d] = rel.to_le_bytes();
    Some([0xe9, a, b, c, d])
}

/// An SSE4a instruction with its field in immediates, which a stub can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    /// `extrq xmm(dst), len, idx`
    Extract { dst: u8, len: u8, idx: u8 },
    /// `insertq xmm(dst), xmm(src), len, idx`
    Insert { dst: u8, src: u8, len: u8, idx: u8 },
}

/// The ones of a field `len` long (SSE4a's six bits: 0 is 64).
fn ones(len: u8) -> u64 {
    match len & 63 {
        0 => u64::MAX,
        n => (1u64 << n) - 1,
    }
}

/// An SSE instruction between two XMM registers (or an XMM register and `rm` 0-7 as a
/// ModRM extension): `prefix [REX] 0F op ModRM(11, reg, rm)`.
fn reg_reg(code: &mut Vec<u8>, prefix: u8, op: u8, reg: u8, rm: u8) {
    code.push(prefix);
    let rex = 0x40 | (reg & 8) >> 1 | (rm & 8) >> 3;
    if rex != 0x40 {
        code.push(rex);
    }
    code.extend([0x0f, op, 0xc0 | (reg & 7) << 3 | (rm & 7)]);
}

/// `prefix [REX] 0F op ModRM(00, reg, 101) disp32`: an operand at `[rip + disp32]`. Returns
/// where the displacement is, for [`fix`].
fn reg_rip(code: &mut Vec<u8>, prefix: u8, op: u8, reg: u8) -> usize {
    code.push(prefix);
    if reg & 8 != 0 {
        code.push(0x44);
    }
    code.extend([0x0f, op, (reg & 7) << 3 | 5]);
    code.extend([0; 4]);
    code.len() - 4
}

/// `psrlq` (`/2`) or `psllq` (`/6`) of an XMM register by `n` bits.
fn shift(code: &mut Vec<u8>, ext: u8, xmm: u8, n: u8) {
    reg_reg(code, 0x66, 0x73, ext, xmm);
    code.push(n);
}

/// The stub for `field`, whose instruction is the `len` bytes at `at`, as code at `stub`
/// (16-byte aligned): the SSE2 forms, a jump back to the instruction after, and the 16-byte
/// masks they read. `None` where the jump back does not reach.
pub(crate) fn sse4a_stub(field: Field, at: usize, len: usize, stub: usize) -> Option<Vec<u8>> {
    let mut code = Vec::with_capacity(96);
    // (where a rip-relative displacement is, the mask it is for)
    let mut masks: Vec<(usize, u64)> = Vec::new();
    match field {
        Field::Extract { dst, len: l, idx } => {
            let (d, idx) = (dst & 15, idx & 63);
            reg_reg(&mut code, 0xf3, 0x7e, d, d); // movq xd, xd: the high quadword zeroed
            if idx != 0 {
                shift(&mut code, 2, d, idx); // psrlq xd, idx
            }
            if ones(l) != u64::MAX {
                masks.push((reg_rip(&mut code, 0x66, 0xdb, d), ones(l))); // pand xd, [ones]
            }
        }
        Field::Insert { dst, src, len: l, idx } => {
            let (d, s, idx) = (dst & 15, src & 15, idx & 63);
            let t = (0..8).find(|&t| t != d && t != s)?;
            let field = ones(l).checked_shl(idx as u32).unwrap_or(0);
            code.extend([0x48, 0x8d, 0x64, 0x24, 0xf0]); // lea rsp, [rsp - 16]
            code.extend([0xf3, 0x0f, 0x7f, 0x04 | t << 3, 0x24]); // movdqu [rsp], xt
            reg_reg(&mut code, 0xf3, 0x7e, t, s); // movq xt, xs (the source read first)
            if ones(l) != u64::MAX {
                masks.push((reg_rip(&mut code, 0x66, 0xdb, t), ones(l))); // pand xt, [ones]
            }
            if idx != 0 {
                shift(&mut code, 6, t, idx); // psllq xt, idx: bits past 63 go
            }
            // pand xd, [!field]: the field cleared, and the high quadword (the mask's is zero)
            masks.push((reg_rip(&mut code, 0x66, 0xdb, d), !field));
            reg_reg(&mut code, 0x66, 0xeb, d, t); // por xd, xt
            code.extend([0xf3, 0x0f, 0x6f, 0x04 | t << 3, 0x24]); // movdqu xt, [rsp]
            code.extend([0x48, 0x8d, 0x64, 0x24, 0x10]); // lea rsp, [rsp + 16]
        }
    }
    let back = jump(stub + code.len(), at + len)?;
    code.extend(back);
    // The masks, 16 bytes each and aligned (`pand` of memory asks for it): the low quadword
    // the mask, the high one zero.
    for (disp, mask) in masks {
        code.resize(code.len().next_multiple_of(16), 0xcc);
        let there = stub + code.len();
        code.extend(mask.to_le_bytes());
        code.extend([0; 8]);
        let rel = i32::try_from(there as i64 - (stub + disp + 4) as i64).ok()?;
        code[disp..disp + 4].copy_from_slice(&rel.to_le_bytes());
    }
    Some(code)
}

/// What takes the `len` bytes of the instruction at `at`: a jump to `stub` and `nop`s.
pub(crate) fn sse4a_site(at: usize, len: usize, stub: usize) -> Option<Vec<u8>> {
    if !(5..=16).contains(&len) {
        return None;
    }
    let mut site = jump(at, stub)?.to_vec();
    site.resize(len, 0x90);
    Some(site)
}

/// Every stub run against the emulation: each register (and pair), field length and index,
/// with random registers, all ones and all zeros. The XMM registers come out as the
/// emulation's, and the general registers, the flags and the stack pointer as they went in.
#[cfg(all(test, windows))]
mod tests {
    use super::super::decode;
    use super::*;
    use std::arch::asm;

    /// `movdqu` of XMM `i` and `[rdi + 16 i]` (`op` 6F loads, 7F stores).
    fn xmm_rdi(code: &mut Vec<u8>, op: u8, i: u8) {
        code.push(0xf3);
        if i >= 8 {
            code.push(0x44);
        }
        code.extend([0x0f, op, 0x87 | (i & 7) << 3]);
        code.extend((i as u32 * 16).to_le_bytes());
    }

    /// `pushfq; pop [rdi + at]; mov [rdi + at + 16], rsp`.
    fn flags_rsp(code: &mut Vec<u8>, at: u32) {
        code.extend([0x9c, 0x8f, 0x87]);
        code.extend(at.to_le_bytes());
        code.extend([0x48, 0x89, 0xa7]);
        code.extend((at + 16).to_le_bytes());
    }

    #[test]
    fn sse4a_stubs_give_what_the_emulation_gives() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};
        // SAFETY: memory of our own, written and run inside it.
        let page = unsafe { VirtualAlloc(std::ptr::null(), 1 << 16, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        assert_ne!(page, 0);
        let (entry, site, at_stub) = (page, page + 0x400, page + 0x800);
        // In: the XMM registers from [rdi], the flags and rsp kept, on to the site.
        let mut head = Vec::new();
        for i in 0..16 {
            xmm_rdi(&mut head, 0x6f, i);
        }
        flags_rsp(&mut head, 256);
        head.extend(jump(entry + head.len(), site).unwrap());
        // SAFETY: inside the page.
        unsafe { std::ptr::copy_nonoverlapping(head.as_ptr(), entry as *mut u8, head.len()) };
        let mut fields = Vec::new();
        for len in 0..64 {
            for idx in 0..64 {
                for dst in 0..16 {
                    fields.push(Field::Extract { dst, len, idx });
                    for src in 0..16 {
                        fields.push(Field::Insert { dst, src, len, idx });
                    }
                }
            }
        }
        // The immediates' top bits, which the CPU leaves out.
        fields.extend([Field::Extract { dst: 3, len: 0xc5, idx: 0x7f }, Field::Insert { dst: 1, src: 9, len: 0xff, idx: 0x41 }]);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for (n, &field) in fields.iter().enumerate() {
            let len = 5 + n % 4;
            let body = sse4a_stub(field, site, len, at_stub).unwrap();
            let jump_there = sse4a_site(site, len, at_stub).unwrap();
            // Out (after the instruction): the flags and rsp, the XMM registers to [rdi].
            let mut tail = Vec::new();
            flags_rsp(&mut tail, 264);
            for i in 0..16 {
                xmm_rdi(&mut tail, 0x7f, i);
            }
            tail.push(0xc3);
            // SAFETY: inside the page, which nothing runs meanwhile.
            unsafe {
                std::ptr::copy_nonoverlapping(jump_there.as_ptr(), site as *mut u8, len);
                std::ptr::copy_nonoverlapping(tail.as_ptr(), (site + len) as *mut u8, tail.len());
                std::ptr::copy_nonoverlapping(body.as_ptr(), at_stub as *mut u8, body.len());
            }
            for round in 0..3 {
                let mut regs = [0u64; 36];
                for r in &mut regs[..32] {
                    *r = [random(), u64::MAX, 0][round];
                }
                let before = regs;
                let mut gprs = [1u64, 2, 3, 4, 5, 8, 9, 10, 11, 12, 13, 14, 15];
                let [a, c, d, s, di_, r8, r9, r10, r11, r12, r13, r14, r15] = &mut gprs;
                *di_ = regs.as_mut_ptr() as u64;
                let rdi = *di_;
                // SAFETY: the code in the page reads and writes `regs` alone and returns.
                unsafe {
                    asm!(
                        "call {entry}",
                        entry = in(reg) entry,
                        inout("rdi") *di_, inout("rax") *a, inout("rcx") *c, inout("rdx") *d, inout("rsi") *s,
                        inout("r8") *r8, inout("r9") *r9, inout("r10") *r10, inout("r11") *r11,
                        inout("r12") *r12, inout("r13") *r13, inout("r14") *r14, inout("r15") *r15,
                        out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _, out("xmm6") _, out("xmm7") _,
                        out("xmm8") _, out("xmm9") _, out("xmm10") _, out("xmm11") _, out("xmm12") _, out("xmm13") _, out("xmm14") _, out("xmm15") _,
                    );
                }
                assert_eq!(gprs, [1, 2, 3, 4, rdi, 8, 9, 10, 11, 12, 13, 14, 15], "{field:?}: general registers");
                // CF PF AF ZF SF DF OF
                assert_eq!(regs[32] & 0xcd5, regs[33] & 0xcd5, "{field:?}: flags");
                assert_eq!(regs[34], regs[35], "{field:?}: stack pointer");
                let mut want = before;
                match field {
                    Field::Extract { dst, len, idx } => {
                        let d = 2 * (dst as usize & 15);
                        want[d] = decode::extrq(before[d], len, idx);
                        want[d + 1] = 0;
                    }
                    Field::Insert { dst, src, len, idx } => {
                        let (d, s) = (2 * (dst as usize & 15), 2 * (src as usize & 15));
                        want[d] = decode::insertq(before[d], before[s], len, idx);
                        want[d + 1] = 0;
                    }
                }
                assert_eq!(regs[..32], want[..32], "{field:?}, round {round}: XMM registers");
            }
        }
        // SAFETY: ours, nothing runs in it now.
        unsafe { VirtualFree(page as *mut _, 0, MEM_RELEASE) };
    }
}
