use iced_x86::{Decoder, DecoderOptions, Formatter, IntelFormatter};
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub struct PeImage {
    pub image_base: u64,
    pub bytes: Vec<u8>,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub va: u32,
    pub vsize: u32,
    pub raw: u32,
    pub rsize: u32,
}

impl PeImage {
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let lfanew = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
        let num_sec = u16::from_le_bytes(bytes[lfanew + 6..lfanew + 8].try_into().unwrap()) as usize;
        let opt_sz = u16::from_le_bytes(bytes[lfanew + 20..lfanew + 22].try_into().unwrap()) as usize;
        let opt = lfanew + 24;
        let image_base = u64::from_le_bytes(bytes[opt + 24..opt + 32].try_into().unwrap());
        let sec_off = opt + opt_sz;
        let mut sections = Vec::with_capacity(num_sec);
        for i in 0..num_sec {
            let s = &bytes[sec_off + i * 40..sec_off + (i + 1) * 40];
            let name = String::from_utf8_lossy(s[..8].split(|&b| b == 0).next().unwrap_or(&[])).into_owned();
            let u = |o: usize| u32::from_le_bytes(s[o..o + 4].try_into().unwrap());
            sections.push(Section { name, vsize: u(8), va: u(12), rsize: u(16), raw: u(20) });
        }
        Ok(PeImage { image_base, bytes, sections })
    }

    pub fn rva_to_off(&self, rva: u64) -> Option<usize> {
        for s in &self.sections {
            let va = s.va as u64;
            let sz = s.rsize.min(s.vsize) as u64;
            if rva >= va && rva < va + sz {
                return Some((s.raw as u64 + (rva - va)) as usize);
            }
        }
        None
    }

    pub fn read_cstr(&self, rva: u64) -> Option<String> {
        let off = self.rva_to_off(rva)?;
        let slice = self.bytes.get(off..)?;
        let len = slice.iter().take(120).position(|&b| b == 0)?;
        if len >= 2 && slice[..len].iter().all(|&b| (0x20..0x7F).contains(&b)) {
            Some(String::from_utf8_lossy(&slice[..len]).into_owned())
        } else {
            None
        }
    }

    pub fn disasm(&self, rva: u64, len: usize) -> Vec<String> {
        let Some(off) = self.rva_to_off(rva) else {
            return vec![format!("RVA {rva:#x} unmapped")];
        };
        let end = (off + len).min(self.bytes.len());
        let code = &self.bytes[off..end];
        let mut decoder = Decoder::with_ip(64, code, rva, DecoderOptions::NONE);
        let mut fmt = IntelFormatter::new();
        let mut out = Vec::new();
        let mut line = String::new();
        for instr in &mut decoder {
            line.clear();
            fmt.format(&instr, &mut line);
            let mut note = String::new();
            if instr.is_ip_rel_memory_operand() {
                let target = instr.ip_rel_memory_address();
                note = format!(" ; [rva {target:#x}]");
                if let Some(s) = self.read_cstr(target) {
                    note.push_str(&format!(" \"{s}\""));
                }
            } else if instr.is_call_near() || instr.is_jmp_near() || instr.is_jcc_short_or_near() {
                let target = instr.near_branch_target();
                note = format!(" ; -> {target:#x}");
            }
            out.push(format!("{:08x}: {:<42}{}", instr.ip(), line, note));
        }
        out
    }

    /// Decodes `.text` linearly and lists instructions whose register-based memory operand has displacement `disp`.
    pub fn find_disp(&self, disp: u64) -> Vec<String> {
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let mut decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let mut fmt = IntelFormatter::new();
        let mut out = Vec::new();
        let mut line = String::new();
        for instr in &mut decoder {
            if instr.memory_displacement64() != disp
                || instr.is_ip_rel_memory_operand()
                || instr.memory_base() == iced_x86::Register::None
            {
                continue;
            }
            line.clear();
            fmt.format(&instr, &mut line);
            out.push(format!("{:08x}: {line}", instr.ip()));
        }
        out
    }

    /// Decodes `.text` linearly and lists instructions whose RIP-relative operand or near branch lands in `[from, to)`.
    pub fn find_refs(&self, from: u64, to: u64) -> Vec<String> {
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let mut decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let mut fmt = IntelFormatter::new();
        let mut out = Vec::new();
        let mut line = String::new();
        for instr in &mut decoder {
            let target = if instr.is_ip_rel_memory_operand() {
                instr.ip_rel_memory_address()
            } else if instr.is_call_near() || instr.is_jmp_near() {
                instr.near_branch_target()
            } else {
                continue;
            };
            if !(from..to).contains(&target) {
                continue;
            }
            line.clear();
            fmt.format(&instr, &mut line);
            out.push(format!("{:08x}: {line}", instr.ip()));
        }
        out
    }

    /// For each vector load of `[reg+disp]`, the next `after` instructions, so recurring conversions of that field show up.
    pub fn field_uses(&self, disp: u64, after: usize) -> Vec<(u64, Vec<String>)> {
        use iced_x86::Mnemonic::*;
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let instrs: Vec<_> = decoder.into_iter().collect();
        let mut fmt = IntelFormatter::new();
        let mut out = Vec::new();
        for (i, instr) in instrs.iter().enumerate() {
            if instr.memory_displacement64() != disp
                || instr.is_ip_rel_memory_operand()
                || instr.memory_base() == iced_x86::Register::None
                || !matches!(instr.mnemonic(), Vmovaps | Vmovups | Movaps | Movups)
                || instr.op0_kind() != iced_x86::OpKind::Register
            {
                continue;
            }
            let lines = instrs[i..(i + 1 + after).min(instrs.len())]
                .iter()
                .map(|x| {
                    let mut s = String::new();
                    fmt.format(x, &mut s);
                    s
                })
                .collect();
            out.push((instr.ip(), lines));
        }
        out
    }

    /// Counts, per target, packed float add/sub instructions whose RIP-relative operand lies in a writable section.
    pub fn writable_vector_arith(&self) -> Vec<(u64, usize, u64)> {
        use iced_x86::Mnemonic::*;
        let writable: Vec<(u64, u64)> = self
            .sections
            .iter()
            .filter(|s| s.name != ".text" && s.name != ".rdata" && !s.name.starts_with(".pdata"))
            .map(|s| (s.va as u64, s.va as u64 + s.vsize as u64))
            .collect();
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let mut decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let mut hits: std::collections::BTreeMap<u64, (usize, u64)> = Default::default();
        for instr in &mut decoder {
            if !instr.is_ip_rel_memory_operand() || !matches!(instr.mnemonic(), Vaddps | Vsubps | Addps | Subps) {
                continue;
            }
            let target = instr.ip_rel_memory_address();
            if writable.iter().any(|&(a, b)| (a..b).contains(&target)) {
                let e = hits.entry(target).or_insert((0, instr.ip()));
                e.0 += 1;
            }
        }
        let mut out: Vec<_> = hits.into_iter().map(|(t, (n, first))| (t, n, first)).collect();
        out.sort_by_key(|&(_, n, _)| std::cmp::Reverse(n));
        out
    }

    /// RVAs in the non-code sections holding the absolute address of `rva` (image base + rva), as a vtable or a
    /// function-pointer table would.
    pub fn data_pointers_to(&self, rva: u64) -> Vec<u64> {
        let want = (self.image_base + rva).to_le_bytes();
        let mut out = Vec::new();
        for s in self.sections.iter().filter(|s| matches!(s.name.as_str(), ".rdata" | ".data")) {
            let data = &self.bytes[s.raw as usize..(s.raw + s.rsize) as usize];
            for (i, c) in data.as_chunks::<8>().0.iter().enumerate() {
                if *c == want {
                    out.push(s.va as u64 + i as u64 * 8);
                }
            }
        }
        out
    }

    /// How the handler at `begin` reads its argument slots: for each 8-byte slot it touches (`[args + 8*i]`, args
    /// being `[ctx]`, ctx the incoming `rcx`), a letter per access: `f` float load, `v` vector load, `p` the slot
    /// used as a pointer (loaded then dereferenced), `i` integer load; then `r` if it writes through the return
    /// pointer `[ctx+8]`. Linear and branch-blind: a register stays tracked until it is overwritten.
    pub fn handler_signature(&self, begin: u64) -> String {
        use iced_x86::{Mnemonic, OpKind, Register};
        let Some((b, e)) = self.function_of(begin) else { return String::new() };
        let Some(off) = self.rva_to_off(b) else { return String::new() };
        let code = &self.bytes[off..off + (e - b) as usize];
        let mut ctx: Vec<Register> = vec![Register::RCX];
        let mut args: Vec<Register> = Vec::new();
        let mut ret_ptr: Vec<Register> = Vec::new();
        let mut slot_reg: Vec<(Register, u64)> = Vec::new();
        let mut slots: std::collections::BTreeMap<u64, String> = Default::default();
        let mut writes_ret = false;
        for ins in Decoder::with_ip(64, code, b, DecoderOptions::NONE) {
            let base = ins.memory_base();
            let disp = ins.memory_displacement64();
            let has_mem = (0..ins.op_count()).any(|i| ins.op_kind(i) == OpKind::Memory);
            if has_mem && args.contains(&base) && disp % 8 == 0 && disp < 0x200 {
                let kind = match ins.mnemonic() {
                    Mnemonic::Vmovss
                    | Mnemonic::Movss
                    | Mnemonic::Vcvtss2sd
                    | Mnemonic::Vmulss
                    | Mnemonic::Vaddss
                    | Mnemonic::Vsubss
                    | Mnemonic::Vcomiss
                    | Mnemonic::Vucomiss => 'f',
                    Mnemonic::Vmovups
                    | Mnemonic::Vmovaps
                    | Mnemonic::Vmovsd
                    | Mnemonic::Vinsertps
                    | Mnemonic::Vmovq
                    | Mnemonic::Vbroadcastss => 'v',
                    _ => 'i',
                };
                slots.entry(disp / 8).or_default().push(kind);
                if kind == 'i' && ins.op0_kind() == OpKind::Register && ins.op0_register().size() == 8 {
                    slot_reg.push((ins.op0_register(), disp / 8));
                }
            } else if has_mem && let Some(&(_, s)) = slot_reg.iter().find(|(r, _)| *r == base) {
                let e = slots.entry(s).or_default();
                if !e.ends_with('p') {
                    e.push('p');
                }
            }
            if has_mem && ret_ptr.contains(&base) && ins.op0_kind() == OpKind::Memory {
                writes_ret = true;
            }
            if ins.op_count() >= 1 && ins.op0_kind() == OpKind::Register {
                let dst = ins.op0_register().full_register();
                let src_reg = (ins.op_count() > 1 && ins.op1_kind() == OpKind::Register)
                    .then(|| ins.op1_register().full_register());
                let mem_src = ins.op_count() > 1 && ins.op1_kind() == OpKind::Memory;
                let is_mov = ins.mnemonic() == Mnemonic::Mov;
                let from_ctx_mem = is_mov && mem_src && ctx.contains(&base);
                for set in [&mut ctx, &mut args, &mut ret_ptr] {
                    set.retain(|r| *r != dst);
                }
                slot_reg.retain(|(r, _)| *r != dst);
                if is_mov && let Some(s) = src_reg {
                    if ctx.contains(&s) {
                        ctx.push(dst);
                    }
                    if args.contains(&s) {
                        args.push(dst);
                    }
                }
                if from_ctx_mem && disp == 0 {
                    args.push(dst);
                }
                if from_ctx_mem && disp == 8 {
                    ret_ptr.push(dst);
                }
            }
            if ins.is_call_near() || ins.is_call_far_indirect() || ins.is_call_near_indirect() {
                for set in [&mut ctx, &mut args, &mut ret_ptr] {
                    set.retain(|r| {
                        matches!(
                            r,
                            Register::RBX
                                | Register::RSI
                                | Register::RDI
                                | Register::RBP
                                | Register::R12
                                | Register::R13
                                | Register::R14
                                | Register::R15
                        )
                    });
                }
                slot_reg.retain(|(r, _)| {
                    matches!(
                        r,
                        Register::RBX
                            | Register::RSI
                            | Register::RDI
                            | Register::RBP
                            | Register::R12
                            | Register::R13
                            | Register::R14
                            | Register::R15
                    )
                });
            }
        }
        let mut s: Vec<String> = slots.iter().map(|(i, k)| format!("{i}{k}")).collect();
        if writes_ret {
            s.push("r".into());
        }
        s.join(" ")
    }

    /// Direct call and tail-jump targets of the `.pdata` function starting at `begin`, and the RIP-relative
    /// addresses it reads or writes (callers that walk the result skip those that are not functions).
    pub fn callees(&self, begin: u64) -> Vec<u64> {
        let Some((b, e)) = self.function_of(begin) else { return Vec::new() };
        let Some(off) = self.rva_to_off(b) else { return Vec::new() };
        let code = &self.bytes[off..off + (e - b) as usize];
        let mut out: Vec<u64> = Decoder::with_ip(64, code, b, DecoderOptions::NONE)
            .into_iter()
            .filter_map(|i| {
                if i.is_call_near() || (i.is_jmp_near() && !(b..e).contains(&i.near_branch_target())) {
                    Some(i.near_branch_target())
                } else if i.is_ip_rel_memory_operand() {
                    Some(i.ip_rel_memory_address())
                } else {
                    None
                }
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Script command handlers: every function that references `lock_rva` (the script command lock) and stores a
    /// 64-bit immediate through `[ctx.args]` when called with a negative argument count. Per handler: its RVA,
    /// that immediate, and the near calls it makes.
    pub fn native_handlers(&self, lock_rva: u64) -> Vec<(u64, Option<u64>, Vec<u64>)> {
        use iced_x86::{Mnemonic, OpKind};
        let mut starts: Vec<(u64, u64)> = Vec::new();
        for line in self.find_refs(lock_rva, lock_rva + 1) {
            let ip = u64::from_str_radix(&line[..8], 16).unwrap();
            if let Some(f) = self.function_of(ip)
                && starts.last() != Some(&f)
            {
                starts.push(f);
            }
        }
        starts.dedup();
        let mut out = Vec::new();
        for (b, e) in starts {
            let Some(off) = self.rva_to_off(b) else { continue };
            let code = &self.bytes[off..off + (e - b) as usize];
            let instrs: Vec<_> = Decoder::with_ip(64, code, b, DecoderOptions::NONE).into_iter().collect();
            let mut id = None;
            let mut calls = Vec::new();
            for (i, ins) in instrs.iter().enumerate() {
                if ins.is_call_near() {
                    calls.push(ins.near_branch_target());
                }
                if ins.mnemonic() == Mnemonic::Mov
                    && ins.op1_kind() == OpKind::Immediate64
                    && let Some(next) = instrs.get(i + 1)
                    && next.mnemonic() == Mnemonic::Mov
                    && next.op0_kind() == OpKind::Memory
                    && next.memory_displacement64() == 0
                    && next.op1_register() == ins.op0_register()
                {
                    id = Some(ins.immediate64());
                }
            }
            out.push((b, id, calls));
        }
        out
    }

    /// The `.pdata` function (begin, end) holding `rva`, chained unwind entries followed back to the primary one.
    pub fn function_of(&self, rva: u64) -> Option<(u64, u64)> {
        let pdata = self.sections.iter().find(|s| s.name == ".pdata")?;
        let rows = &self.bytes[pdata.raw as usize..(pdata.raw + pdata.rsize.min(pdata.vsize)) as usize];
        let entries: Vec<[u32; 3]> = rows
            .as_chunks::<12>()
            .0
            .iter()
            .map(|c| {
                let u = |i: usize| u32::from_le_bytes(c[i..i + 4].try_into().unwrap());
                [u(0), u(4), u(8)]
            })
            .take_while(|e| e[0] != 0)
            .collect();
        let i = entries.partition_point(|e| e[0] as u64 <= rva).checked_sub(1)?;
        let [mut begin, end, mut unwind] = entries[i];
        if rva >= end as u64 {
            return None;
        }
        while let Some(off) = self.rva_to_off(unwind as u64 & !3) {
            let flags = self.bytes[off] >> 3;
            if flags & 4 == 0 {
                break;
            }
            let codes = self.bytes[off + 2] as usize;
            let chain = off + 4 + ((codes + 1) & !1) * 2;
            begin = u32::from_le_bytes(self.bytes[chain..chain + 4].try_into().unwrap());
            unwind = u32::from_le_bytes(self.bytes[chain + 8..chain + 12].try_into().unwrap());
        }
        Some((begin as u64, end as u64))
    }

    /// Indirect `jmp reg` switches: the `cmp reg, N` bound checked in the eight instructions before, and the jump
    /// table (the `[base+idx*4+disp]` displacement or the RIP-relative `lea` before the dispatch, else 0). Sorted
    /// by case count.
    pub fn switches(&self) -> Vec<(u64, u64, u64)> {
        use iced_x86::{Mnemonic, OpKind};
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let mut window: std::collections::VecDeque<iced_x86::Instruction> = Default::default();
        let mut out = Vec::new();
        for instr in decoder {
            if instr.mnemonic() == Mnemonic::Jmp && instr.op0_kind() == OpKind::Register {
                let mut bound = None;
                let mut table = 0;
                for w in &window {
                    if w.mnemonic() == Mnemonic::Cmp
                        && matches!(
                            w.op1_kind(),
                            OpKind::Immediate32
                                | OpKind::Immediate8to32
                                | OpKind::Immediate8to64
                                | OpKind::Immediate32to64
                        )
                    {
                        bound = Some(w.immediate(1));
                    }
                    if w.memory_index_scale() == 4
                        && w.memory_displacement64() > 0x1000
                        && !w.is_ip_rel_memory_operand()
                    {
                        table = w.memory_displacement64();
                    }
                    if w.mnemonic() == Mnemonic::Lea && w.is_ip_rel_memory_operand() {
                        table = w.ip_rel_memory_address();
                    }
                }
                if let Some(b) = bound {
                    out.push((instr.ip(), b + 1, table));
                }
            }
            window.push_back(instr);
            if window.len() > 8 {
                window.pop_front();
            }
        }
        out.sort_by_key(|&(_, n, _)| std::cmp::Reverse(n));
        out
    }

    /// Scans `.text` for RIP-relative memory references (`disp32`) or `E8`/`E9` near branches to `target_rva`.
    pub fn find_xrefs(&self, target_rva: u64) -> Vec<(u64, &'static str)> {
        let text = &self.sections[0];
        let base_off = text.raw as usize;
        let base_rva = text.va as u64;
        let slice = &self.bytes[base_off..base_off + text.rsize as usize];
        let mut hits = Vec::new();
        // Fast scan: check every 4-byte aligned/unaligned slot where (instr_end_rva + i32) == target_rva
        for pos in 0..slice.len().saturating_sub(4) {
            let disp = i32::from_le_bytes(slice[pos..pos + 4].try_into().unwrap()) as i64;
            let next_rva = base_rva + pos as u64 + 4;
            if (next_rva as i64 + disp) as u64 != target_rva {
                continue;
            }
            // Check 1-2 bytes before `pos` for opcode clues
            let b1 = pos.checked_sub(1).map_or(0, |i| slice[i]);
            let b2 = pos.checked_sub(2).map_or(0, |i| slice[i]);
            let kind = if b1 == 0xE8 {
                "CALL"
            } else if b1 == 0xE9 {
                "JMP"
            } else if b2 == 0x0F && (0x80..=0x8F).contains(&b1) {
                "JCC"
            } else if b2 == 0x8D && (b1 & 0xC7) == 0x05 {
                "LEA"
            } else if matches!(b2, 0x8B | 0x89 | 0x8A | 0x88 | 0x01 | 0x03 | 0x39 | 0x3B | 0xF3 | 0xF2)
                && (b1 & 0xC7) == 0x05
            {
                "MEM"
            } else {
                continue;
            };
            let instr_rva = base_rva + pos as u64 - if matches!(kind, "CALL" | "JMP") { 1 } else { 2 };
            hits.push((instr_rva, kind));
        }
        hits
    }

    pub fn find_rdata_strings(&self, substr: &str) -> Vec<(u64, String)> {
        let needle = substr.to_ascii_lowercase();
        let Some(rdata) = self.sections.iter().find(|s| s.name == ".rdata") else { return Vec::new() };
        let base_off = rdata.raw as usize;
        let slice = &self.bytes[base_off..base_off + rdata.rsize as usize];
        let mut out = Vec::new();
        let mut i = 0;
        while i < slice.len() {
            if (0x20..0x7F).contains(&slice[i]) {
                let mut j = i;
                while j < slice.len() && (0x20..0x7F).contains(&slice[j]) {
                    j += 1;
                }
                if j < slice.len() && slice[j] == 0 && j - i >= 3 {
                    let s = String::from_utf8_lossy(&slice[i..j]);
                    if s.to_ascii_lowercase().contains(&needle) {
                        out.push((rdata.va as u64 + i as u64, s.into_owned()));
                    }
                }
                i = j + 1;
            } else {
                i += 1;
            }
        }
        out
    }
}
