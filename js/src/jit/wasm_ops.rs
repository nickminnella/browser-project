//! Translates WebAssembly functions to Cranelift's intermediate form.
use super::wasm::*;
use super::*;
use cranelift_codegen::isa::CallConv;
use cranelift_frontend::{FunctionBuilder, Variable};
use ir::condcodes::{FloatCC, IntCC};
use ir::types::*;
use ir::{AbiParam, AtomicRmwOp, BlockArg, InstBuilder, MemFlagsData, Signature, StackSlotData, StackSlotKind, Value};
use wasmparser::{BinaryReader, BlockType, FunctionBody, MemArg, Operator as O};

#[derive(Clone, Copy)]
pub enum Glue {
    Enter,
    Lazy,
    Host,
}
const OWN: MemFlagsData = MemFlagsData::trusted();
const FIXED: MemFlagsData = MemFlagsData::trusted().with_readonly(true).with_can_move(true);
const HEAP: MemFlagsData = MemFlagsData::new().with_endianness(ir::Endianness::Little);

fn signature(t: &FnTy) -> Signature {
    let mut s = Signature::new(CallConv::Tail);
    s.params.push(AbiParam::new(I64));
    s.params.extend(t.params.iter().map(|v| AbiParam::new(v.ir())));
    s.returns.extend(t.results.iter().map(|v| AbiParam::new(v.ir())));
    s
}
/// Calls a function of this program.
pub fn call_rust(b: &mut FunctionBuilder, f: usize, args: &[Value], ret: Option<ir::Type>) -> Option<Value> {
    let mut s = Signature::new(RUST);
    s.params.extend(args.iter().map(|a| AbiParam::new(b.func.dfg.value_type(*a))));
    s.returns.extend(ret.map(AbiParam::new));
    let s = b.import_signature(s);
    let f = b.ins().iconst(I64, f as i64);
    let i = b.ins().call_indirect(s, f, args);
    b.inst_results(i).first().copied()
}
/// How functions of this program take their arguments.
pub const RUST: CallConv = if cfg!(all(target_vendor = "apple", target_arch = "aarch64")) {
    CallConv::AppleAarch64
} else if cfg!(windows) {
    CallConv::WindowsFastcall
} else {
    CallConv::SystemV
};
fn args(v: &[Value]) -> Vec<BlockArg> {
    v.iter().map(|v| BlockArg::Value(*v)).collect()
}

/// The code between functions and the outside.
pub fn glue(j: &mut Jit, t: &FnTy, g: Glue) -> Result<*const u8, String> {
    let s = signature(t);
    let conf = j.isa.frontend_config();
    j.ctx.func.signature = s.clone();
    if let Glue::Enter = g {
        let mut o = Signature::new(RUST);
        o.params = vec![AbiParam::new(I64); 2];
        j.ctx.func.signature = o;
    }
    let mut b = FunctionBuilder::new(&mut j.ctx.func, &mut j.fctx);
    let e = b.create_block();
    b.append_block_params_for_function_params(e);
    b.switch_to_block(e);
    b.seal_block(e);
    let p = b.block_params(e).to_vec();
    let at = |i: usize| i as i32 * 16;
    match g {
        Glue::Enter => {
            let mut a = vec![p[0]];
            for (i, v) in t.params.iter().enumerate() {
                a.push(b.ins().load(v.ir(), OWN, p[1], at(i)));
            }
            let code = b.ins().load(I64, OWN, p[0], 0);
            let s = b.import_signature(s);
            let c = b.ins().call_indirect(s, code, &a);
            for (i, v) in b.inst_results(c).to_vec().into_iter().enumerate() {
                b.ins().store(OWN, v, p[1], at(i));
            }
            b.ins().return_(&[]);
        }
        Glue::Lazy => {
            let code = call_rust(&mut b, h_compile as *const () as usize, &p[..1], Some(I64)).unwrap();
            let s = b.import_signature(s);
            b.ins().return_call_indirect(s, code, &p);
        }
        Glue::Host => {
            let n = t.params.len().max(t.results.len()).max(1) as u32 * 16;
            let slot = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, n, 4));
            let buf = b.ins().stack_addr(I64, slot, 0);
            for i in 1..p.len() {
                b.ins().store(OWN, p[i], buf, at(i - 1));
            }
            call_rust(&mut b, h_host as *const () as usize, &[p[0], buf], None);
            let r: Vec<_> = t.results.iter().enumerate().map(|(i, v)| b.ins().load(v.ir(), OWN, buf, at(i))).collect();
            b.ins().return_(&r);
        }
    }
    b.finalize(conf);
    j.finish()
}

/// An open block, loop or if.
struct Open {
    is_loop: bool,
    /// Where a branch to it goes.
    to: ir::Block,
    end: ir::Block,
    /// Where an `if` goes when its condition is false, until `else` is seen.
    els: Option<(ir::Block, Vec<Value>)>,
    base: usize,
    params: usize,
    results: usize,
    /// Whether the block itself can be reached.
    live: bool,
}
struct Tr<'a, 'b> {
    b: FunctionBuilder<'b>,
    m: &'a Module,
    st: Vec<Value>,
    open: Vec<Open>,
    vars: Vec<Variable>,
    ctx: Value,
    /// Code that cannot be reached is skipped, not translated.
    dead: bool,
    nested: usize,
    traps: Vec<(ir::Block, usize)>,
}

pub fn function(j: &mut Jit, m: &Module, idx: usize) -> Result<*const u8, String> {
    let conf = j.isa.frontend_config();
    let t = &m.types[m.funcs[idx] as usize];
    j.ctx.func.signature = signature(t);
    let mut b = FunctionBuilder::new(&mut j.ctx.func, &mut j.fctx);
    let e = b.create_block();
    b.append_block_params_for_function_params(e);
    b.switch_to_block(e);
    b.seal_block(e);
    let p = b.block_params(e).to_vec();
    let mut vars = vec![];
    for (i, t) in t.params.iter().enumerate() {
        let v = b.declare_var(t.ir());
        b.def_var(v, p[i + 1]);
        vars.push(v);
    }
    let r = m.bodies[idx - m.nfi].clone();
    let body = FunctionBody::new(BinaryReader::new(&m.bytes[r.clone()], r.start as u64));
    let er = |e: wasmparser::BinaryReaderError| e.to_string();
    for l in body.get_locals_reader().map_err(er)? {
        let (n, ty) = l.map_err(er)?;
        let (ty, null) = match ty {
            wasmparser::ValType::I32 => (Vt::I32, 0),
            wasmparser::ValType::I64 => (Vt::I64, 0),
            wasmparser::ValType::F32 => (Vt::F32, 0),
            wasmparser::ValType::F64 => (Vt::F64, 0),
            wasmparser::ValType::V128 => (Vt::V128, 0),
            wasmparser::ValType::Ref(r) if r.is_extern_ref() => (Vt::Extern, Vt::Extern.null()),
            _ => (Vt::Func, 0),
        };
        let z = zero(&mut b, ty, null);
        for _ in 0..n {
            let v = b.declare_var(ty.ir());
            b.def_var(v, z);
            vars.push(v);
        }
    }
    let ctx = b.ins().load(I64, FIXED, p[0], 8);
    let ret = b.create_block();
    for t in &t.results {
        b.append_block_param(ret, t.ir());
    }
    let mut t = Tr {
        b,
        m,
        st: vec![],
        open: vec![Open {
            is_loop: false,
            to: ret,
            end: ret,
            els: None,
            base: 0,
            params: 0,
            results: t.results.len(),
            live: true,
        }],
        vars,
        ctx,
        dead: false,
        nested: 0,
        traps: vec![],
    };
    let limit = t.b.ins().load(I64, FIXED, ctx, 0);
    let sp = t.b.ins().get_stack_pointer(I64);
    let over = t.b.ins().icmp(IntCC::UnsignedLessThan, sp, limit);
    t.trap_if(over, T_STACK);
    for op in body.get_operators_reader().map_err(er)? {
        t.op(op.map_err(er)?)?;
    }
    t.b.seal_all_blocks();
    t.b.finalize(conf);
    j.finish()
}
fn zero(b: &mut FunctionBuilder, t: Vt, null: u64) -> Value {
    match t {
        Vt::I32 => b.ins().iconst(I32, 0),
        Vt::F32 => b.ins().f32const(0.0),
        Vt::F64 => b.ins().f64const(0.0),
        Vt::V128 => {
            let c = b.func.dfg.constants.insert(vec![0u8; 16].into());
            b.ins().vconst(I8X16, c)
        }
        _ => b.ins().iconst(I64, null as i64),
    }
}

macro_rules! bin {
    ($t:ident, $f:ident) => {{
        let (y, x) = ($t.pop(), $t.pop());
        let v = $t.b.ins().$f(x, y);
        $t.st.push(v);
    }};
}
macro_rules! un {
    ($t:ident, $f:ident) => {{
        let x = $t.pop();
        let v = $t.b.ins().$f(x);
        $t.st.push(v);
    }};
}
macro_rules! conv {
    ($t:ident, $f:ident, $ty:expr) => {{
        let x = $t.pop();
        let v = $t.b.ins().$f($ty, x);
        $t.st.push(v);
    }};
}
/// The same for vectors: `$ty` is how the lanes are looked at.
macro_rules! vbin {
    ($t:ident, $f:ident, $ty:expr) => {{
        let (y, x) = ($t.vpop($ty), $t.vpop($ty));
        let v = $t.b.ins().$f(x, y);
        $t.vpush(v);
    }};
}
macro_rules! vun {
    ($t:ident, $f:ident, $ty:expr) => {{
        let x = $t.vpop($ty);
        let v = $t.b.ins().$f(x);
        $t.vpush(v);
    }};
}
macro_rules! vconv {
    ($t:ident, $f:ident, $ty:expr, $to:expr) => {{
        let x = $t.vpop($ty);
        let v = $t.b.ins().$f($to, x);
        $t.vpush(v);
    }};
}

impl Tr<'_, '_> {
    fn pop(&mut self) -> Value {
        self.st.pop().unwrap()
    }
    fn vpop(&mut self, t: ir::Type) -> Value {
        let v = self.pop();
        self.look(v, t)
    }
    /// The same 128 bits with other lanes.
    fn look(&mut self, v: Value, t: ir::Type) -> Value {
        if self.b.func.dfg.value_type(v) == t {
            return v;
        }
        self.b.ins().bitcast(t, MemFlagsData::new().with_endianness(ir::Endianness::Little), v)
    }
    fn vpush(&mut self, v: Value) {
        let v = self.look(v, I8X16);
        self.st.push(v);
    }
    fn take(&mut self, n: usize) -> Vec<Value> {
        self.st.split_off(self.st.len() - n)
    }
    fn trap_block(&mut self, code: usize) -> ir::Block {
        if let Some(t) = self.traps.iter().find(|t| t.1 == code) {
            return t.0;
        }
        let t = self.b.create_block();
        self.b.set_cold_block(t);
        self.traps.push((t, code));
        t
    }
    fn trap_if(&mut self, c: Value, code: usize) {
        let (t, n) = (self.trap_block(code), self.b.create_block());
        self.b.ins().brif(c, t, &[], n, &[]);
        self.b.switch_to_block(n);
    }
    fn kill(&mut self) {
        self.dead = true;
        self.nested = 0;
        let base = self.open.last().map_or(0, |o| o.base);
        self.st.truncate(base);
    }
    fn block_type(&self, t: BlockType) -> (Vec<Vt>, Vec<Vt>) {
        match t {
            BlockType::Empty => (vec![], vec![]),
            BlockType::Type(v) => (vec![], vec![val(v)]),
            BlockType::FuncType(i) => {
                let t = &self.m.types[i as usize];
                (t.params.clone(), t.results.clone())
            }
        }
    }
    fn block(&mut self, t: &[Vt]) -> ir::Block {
        let b = self.b.create_block();
        for t in t {
            self.b.append_block_param(b, t.ir());
        }
        b
    }
    fn arity(&self, d: u32) -> (ir::Block, usize) {
        let o = &self.open[self.open.len() - 1 - d as usize];
        (o.to, if o.is_loop { o.params } else { o.results })
    }
    /// The address of a memory access and the offset left for the instruction.
    fn addr(&mut self, a: &MemArg, size: u32) -> (Value, i32) {
        let i = self.pop();
        let i = self.b.ins().uextend(I64, i);
        if !GUARDS {
            let h = self.b.ins().load(I64, FIXED, self.ctx, 24);
            let len = self.b.ins().load(I64, OWN, h, 8);
            let end = self.b.ins().iadd_imm_s(i, a.offset as i64 + size as i64);
            let c = self.b.ins().icmp(IntCC::UnsignedGreaterThan, end, len);
            self.trap_if(c, OUTSIDE);
        }
        let base = self.b.ins().load(I64, FIXED, self.ctx, 16);
        let p = self.b.ins().iadd(base, i);
        match i32::try_from(a.offset) {
            Ok(o) => (p, o),
            Err(_) => (self.b.ins().iadd_imm_s(p, a.offset as i64), 0),
        }
    }
    fn load(&mut self, a: &MemArg, t: ir::Type) {
        let (p, o) = self.addr(a, t.bytes());
        let v = self.b.ins().load(t, HEAP, p, o);
        self.st.push(v);
    }
    /// A load that widens to `to`.
    fn loadx(&mut self, a: &MemArg, t: ir::Type, to: ir::Type, signed: bool) {
        self.load(a, t);
        let x = self.pop();
        let v = if signed { self.b.ins().sextend(to, x) } else { self.b.ins().uextend(to, x) };
        self.st.push(v);
    }
    fn store(&mut self, a: &MemArg, t: ir::Type) {
        let mut v = self.pop();
        let have = self.b.func.dfg.value_type(v);
        if have != t {
            v = self.b.ins().ireduce(t, v);
        }
        let (p, o) = self.addr(a, t.bytes());
        self.b.ins().store(HEAP, v, p, o);
    }
    fn cmp(&mut self, c: IntCC) {
        let (y, x) = (self.pop(), self.pop());
        let v = self.b.ins().icmp(c, x, y);
        self.flag(v);
    }
    fn fcmp(&mut self, c: FloatCC) {
        let (y, x) = (self.pop(), self.pop());
        let v = self.b.ins().fcmp(c, x, y);
        self.flag(v);
    }
    fn flag(&mut self, v: Value) {
        let v = self.b.ins().uextend(I32, v);
        self.st.push(v);
    }
    fn div(&mut self, signed: bool, rem: bool) {
        let (y, x) = (self.pop(), self.pop());
        let t = self.b.func.dfg.value_type(x);
        let z = self.b.ins().icmp_imm_s(IntCC::Equal, y, 0);
        self.trap_if(z, T_DIV);
        let v = match (signed, rem) {
            (false, false) => self.b.ins().udiv(x, y),
            (false, true) => self.b.ins().urem(x, y),
            (true, false) => {
                let min = if t == I32 { i32::MIN as i64 } else { i64::MIN };
                let a = self.b.ins().icmp_imm_s(IntCC::Equal, x, min);
                let b = self.b.ins().icmp_imm_s(IntCC::Equal, y, -1);
                let c = self.b.ins().band(a, b);
                self.trap_if(c, T_OVERFLOW);
                self.b.ins().sdiv(x, y)
            }
            (true, true) => self.b.ins().srem(x, y),
        };
        self.st.push(v);
    }
    fn trunc(&mut self, to: ir::Type, signed: bool) {
        let x = self.pop();
        let f32_ = self.b.func.dfg.value_type(x) == F32;
        // Exclusive bounds: what lies between them truncates into range.
        let (lo, hi) = match (to == I32, signed) {
            (true, true) => (-2147483649.0, 2147483648.0),
            (true, false) => (-1.0, 4294967296.0),
            (false, true) => (-9223372036854775808.0, 9223372036854775808.0),
            (false, false) => (-1.0, 18446744073709551616.0),
        };
        // The lower bound itself is allowed where the next lower number of
        // the type is already the next integer.
        let open = !(signed && (f32_ || to == I64));
        let lo = if to == I32 && signed && f32_ { -2147483648.0 } else { lo };
        let (l, h) = if f32_ {
            (self.b.ins().f32const(lo as f32), self.b.ins().f32const(hi as f32))
        } else {
            (self.b.ins().f64const(lo), self.b.ins().f64const(hi))
        };
        let a = self.b.ins().fcmp(if open { FloatCC::GreaterThan } else { FloatCC::GreaterThanOrEqual }, x, l);
        let c = self.b.ins().fcmp(FloatCC::LessThan, x, h);
        let ok = self.b.ins().band(a, c);
        let bad = self.b.ins().icmp_imm_s(IntCC::Equal, ok, 0);
        self.trap_if(bad, T_FLOAT);
        let v = if signed { self.b.ins().fcvt_to_sint_sat(to, x) } else { self.b.ins().fcvt_to_uint_sat(to, x) };
        self.st.push(v);
    }
    fn rust(&mut self, f: usize, a: &[Value], r: Option<ir::Type>) -> Option<Value> {
        call_rust(&mut self.b, f, a, r)
    }
    fn num(&mut self, n: u32) -> Value {
        self.b.ins().iconst(I32, n as i64)
    }
    /// Where a global lives.
    fn global(&mut self, i: u32) -> (Value, i32, ir::Type) {
        let o = (GLOBALS + i as usize * 16) as i32;
        let t = self.m.globals[i as usize].0.ir();
        if (i as usize) < self.m.ngi {
            (self.b.ins().load(I64, FIXED, self.ctx, o), 0, t)
        } else {
            (self.ctx, o, t)
        }
    }
    fn table(&mut self, t: u32) -> Value {
        let h = self.b.ins().load(I64, FIXED, self.ctx, 32);
        self.b.ins().load(I64, FIXED, h, t as i32 * 8)
    }
    /// The address of a table entry, checked.
    fn entry(&mut self, t: u32, i: Value) -> Value {
        let h = self.table(t);
        let n = self.b.ins().load(I64, OWN, h, 8);
        let i = self.b.ins().uextend(I64, i);
        let c = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, n);
        self.trap_if(c, T_TABLE);
        let p = self.b.ins().load(I64, OWN, h, 0);
        let o = self.b.ins().ishl_imm_s(i, 3);
        self.b.ins().iadd(p, o)
    }
    fn call(&mut self, f: Value, ty: u32, tail: bool) {
        let t = &self.m.types[ty as usize];
        let s = self.b.import_signature(signature(t));
        let mut a = self.take(t.params.len());
        a.insert(0, f);
        let code = self.b.ins().load(I64, OWN, f, 0);
        if tail {
            self.b.ins().return_call_indirect(s, code, &a);
            self.kill();
        } else {
            let c = self.b.ins().call_indirect(s, code, &a);
            self.st.extend(self.b.inst_results(c).to_vec());
        }
    }
    fn direct(&mut self, i: u32) -> Value {
        let f = self.b.ins().load(I64, FIXED, self.ctx, 8);
        self.b.ins().iadd_imm_s(f, i as i64 * FUNC)
    }
    fn through(&mut self, ty: u32, table: u32, tail: bool) {
        let i = self.pop();
        let p = self.entry(table, i);
        let f = self.b.ins().load(I64, OWN, p, 0);
        let z = self.b.ins().icmp_imm_s(IntCC::Equal, f, 0);
        self.trap_if(z, T_SIG);
        let s = self.b.ins().load(I32, FIXED.with_can_move(false), f, 16);
        let c = self.b.ins().icmp_imm_s(IntCC::NotEqual, s, self.m.sigs[ty as usize] as i64);
        self.trap_if(c, T_SIG);
        self.call(f, ty, tail);
    }
    fn end(&mut self) {
        let o = self.open.pop().unwrap();
        if !self.dead {
            let a = args(&self.st[o.base..]);
            self.b.ins().jump(o.end, &a);
        }
        if let Some((e, p)) = o.els {
            // An `if` without `else` passes its parameters through.
            self.b.switch_to_block(e);
            self.b.ins().jump(o.end, &args(&p));
        }
        self.st.truncate(o.base);
        self.dead = !o.live;
        self.b.switch_to_block(o.end);
        let r = self.b.block_params(o.end).to_vec();
        if self.open.is_empty() {
            self.b.ins().return_(&r);
            for (t, code) in std::mem::take(&mut self.traps) {
                self.b.switch_to_block(t);
                let c = self.b.ins().iconst(I64, code as i64);
                call_rust(&mut self.b, h_trap as *const () as usize, &[c], None);
                self.b.ins().trap(ir::TrapCode::unwrap_user(1));
            }
        } else if o.live {
            self.st.extend(r);
        }
    }

    fn op(&mut self, op: O) -> Result<(), String> {
        if self.dead {
            match op {
                O::Block { .. } | O::Loop { .. } | O::If { .. } => self.nested += 1,
                O::End if self.nested > 0 => self.nested -= 1,
                O::End => self.end(),
                O::Else if self.nested == 0 => self.other(),
                _ => {}
            }
            return Ok(());
        }
        match op {
            O::Nop | O::AtomicFence { .. } => {}
            O::Unreachable => {
                let t = self.trap_block(T_UNREACHABLE);
                self.b.ins().jump(t, &[]);
                self.kill();
            }
            O::Block { blockty } | O::Loop { blockty } | O::If { blockty } => {
                let cond = if let O::If { .. } = op { Some(self.pop()) } else { None };
                let is_loop = matches!(op, O::Loop { .. });
                let (p, r) = self.block_type(blockty);
                let end = self.block(&r);
                let base = self.st.len() - p.len();
                let mut to = end;
                let mut els = None;
                if is_loop {
                    to = self.block(&p);
                    let a = args(&self.st[base..]);
                    self.b.ins().jump(to, &a);
                    self.b.switch_to_block(to);
                    self.st.truncate(base);
                    self.st.extend(self.b.block_params(to).to_vec());
                } else if let Some(c) = cond {
                    let (y, n) = (self.b.create_block(), self.b.create_block());
                    self.b.ins().brif(c, y, &[], n, &[]);
                    self.b.switch_to_block(y);
                    els = Some((n, self.st[base..].to_vec()));
                }
                self.open.push(Open { is_loop, to, end, els, base, params: p.len(), results: r.len(), live: true });
            }
            O::Else => self.other(),
            O::End => self.end(),
            O::Br { relative_depth } => {
                let (to, n) = self.arity(relative_depth);
                let a = args(&self.st[self.st.len() - n..]);
                self.b.ins().jump(to, &a);
                self.kill();
            }
            O::BrIf { relative_depth } => {
                let c = self.pop();
                let (to, n) = self.arity(relative_depth);
                let a = args(&self.st[self.st.len() - n..]);
                let next = self.b.create_block();
                self.b.ins().brif(c, to, &a, next, &[]);
                self.b.switch_to_block(next);
            }
            O::BrTable { targets } => {
                let c = self.pop();
                let mut v = vec![];
                let all: Result<Vec<u32>, _> = targets.targets().collect();
                for d in all.map_err(|e| e.to_string())?.into_iter().chain([targets.default()]) {
                    let (to, n) = self.arity(d);
                    let a = args(&self.st[self.st.len() - n..]);
                    v.push(self.b.func.dfg.block_call(to, &a));
                }
                let d = v.pop().unwrap();
                let t = self.b.create_jump_table(ir::JumpTableData::new(d, &v));
                self.b.ins().br_table(c, t);
                self.kill();
            }
            O::Return => {
                let n = self.open[0].results;
                let a = args(&self.st[self.st.len() - n..]);
                let to = self.open[0].to;
                self.b.ins().jump(to, &a);
                self.kill();
            }
            O::Call { function_index: i } | O::ReturnCall { function_index: i } => {
                let f = self.direct(i);
                self.call(f, self.m.funcs[i as usize], matches!(op, O::ReturnCall { .. }));
            }
            O::CallIndirect { type_index, table_index } => self.through(type_index, table_index, false),
            O::ReturnCallIndirect { type_index, table_index } => self.through(type_index, table_index, true),
            O::Drop => {
                self.pop();
            }
            O::Select | O::TypedSelect { .. } => {
                let (c, y, x) = (self.pop(), self.pop(), self.pop());
                let v = self.b.ins().select(c, x, y);
                self.st.push(v);
            }
            O::LocalGet { local_index: i } => {
                let v = self.b.use_var(self.vars[i as usize]);
                self.st.push(v);
            }
            O::LocalSet { local_index: i } => {
                let v = self.pop();
                self.b.def_var(self.vars[i as usize], v);
            }
            O::LocalTee { local_index: i } => {
                let v = *self.st.last().unwrap();
                self.b.def_var(self.vars[i as usize], v);
            }
            O::GlobalGet { global_index } => {
                let (p, o, t) = self.global(global_index);
                let v = self.b.ins().load(t, OWN, p, o);
                self.st.push(v);
            }
            O::GlobalSet { global_index } => {
                let v = self.pop();
                let (p, o, _) = self.global(global_index);
                self.b.ins().store(OWN, v, p, o);
            }
            O::I32Load { memarg: a } => self.load(&a, I32),
            O::I64Load { memarg: a } => self.load(&a, I64),
            O::F32Load { memarg: a } => self.load(&a, F32),
            O::F64Load { memarg: a } => self.load(&a, F64),
            O::I32Load8S { memarg: a } => self.loadx(&a, I8, I32, true),
            O::I32Load8U { memarg: a } => self.loadx(&a, I8, I32, false),
            O::I32Load16S { memarg: a } => self.loadx(&a, I16, I32, true),
            O::I32Load16U { memarg: a } => self.loadx(&a, I16, I32, false),
            O::I64Load8S { memarg: a } => self.loadx(&a, I8, I64, true),
            O::I64Load8U { memarg: a } => self.loadx(&a, I8, I64, false),
            O::I64Load16S { memarg: a } => self.loadx(&a, I16, I64, true),
            O::I64Load16U { memarg: a } => self.loadx(&a, I16, I64, false),
            O::I64Load32S { memarg: a } => self.loadx(&a, I32, I64, true),
            O::I64Load32U { memarg: a } => self.loadx(&a, I32, I64, false),
            O::I32Store { memarg: a } => self.store(&a, I32),
            O::I64Store { memarg: a } => self.store(&a, I64),
            O::F32Store { memarg: a } => self.store(&a, F32),
            O::F64Store { memarg: a } => self.store(&a, F64),
            O::I32Store8 { memarg: a } | O::I64Store8 { memarg: a } => self.store(&a, I8),
            O::I32Store16 { memarg: a } | O::I64Store16 { memarg: a } => self.store(&a, I16),
            O::I64Store32 { memarg: a } => self.store(&a, I32),
            O::MemorySize { .. } => {
                let h = self.b.ins().load(I64, FIXED, self.ctx, 24);
                let n = self.b.ins().load(I64, OWN, h, 8);
                let n = self.b.ins().ushr_imm_s(n, 16);
                let n = self.b.ins().ireduce(I32, n);
                self.st.push(n);
            }
            O::MemoryGrow { .. } => {
                let n = self.pop();
                let v = self.rust(h_grow as *const () as usize, &[self.ctx, n], Some(I32));
                self.st.extend(v);
            }
            O::MemoryCopy { .. } => {
                let a = self.take(3);
                self.rust(h_copy as *const () as usize, &[self.ctx, a[0], a[1], a[2]], None);
            }
            O::MemoryFill { .. } => {
                let a = self.take(3);
                self.rust(h_fill as *const () as usize, &[self.ctx, a[0], a[1], a[2]], None);
            }
            O::MemoryInit { data_index, .. } => {
                let (a, s) = (self.take(3), self.num(data_index));
                self.rust(h_init as *const () as usize, &[self.ctx, s, a[0], a[1], a[2]], None);
            }
            O::DataDrop { data_index } => {
                let s = self.num(data_index);
                self.rust(h_drop as *const () as usize, &[self.ctx, s], None);
            }
            O::TableInit { elem_index, table } => {
                let (a, t, s) = (self.take(3), self.num(table), self.num(elem_index));
                self.rust(h_tinit as *const () as usize, &[self.ctx, t, s, a[0], a[1], a[2]], None);
            }
            O::ElemDrop { elem_index } => {
                let s = self.num(elem_index);
                self.rust(h_edrop as *const () as usize, &[self.ctx, s], None);
            }
            O::TableCopy { dst_table, src_table } => {
                let (a, t, s) = (self.take(3), self.num(dst_table), self.num(src_table));
                self.rust(h_tcopy as *const () as usize, &[self.ctx, t, s, a[0], a[1], a[2]], None);
            }
            O::TableFill { table } => {
                let (a, t) = (self.take(3), self.num(table));
                self.rust(h_tfill as *const () as usize, &[self.ctx, t, a[0], a[1], a[2]], None);
            }
            O::TableGrow { table } => {
                let (a, t) = (self.take(2), self.num(table));
                let v = self.rust(h_tgrow as *const () as usize, &[self.ctx, t, a[1], a[0]], Some(I32));
                self.st.extend(v);
            }
            O::TableSize { table } => {
                let h = self.table(table);
                let n = self.b.ins().load(I32, OWN, h, 8);
                self.st.push(n);
            }
            O::TableGet { table } => {
                let i = self.pop();
                let p = self.entry(table, i);
                let v = self.b.ins().load(I64, OWN, p, 0);
                self.st.push(v);
            }
            O::TableSet { table } => {
                let (v, i) = (self.pop(), self.pop());
                let p = self.entry(table, i);
                self.b.ins().store(OWN, v, p, 0);
            }
            O::RefNull { hty } => {
                let ext = wasmparser::RefType::new(true, hty).is_some_and(|r| r.is_extern_ref());
                let n = if ext { Vt::Extern } else { Vt::Func }.null();
                let v = self.b.ins().iconst(I64, n as i64);
                self.st.push(v);
            }
            O::RefIsNull => {
                // Both kinds of null; no external reference is all zeros.
                let x = self.pop();
                let a = self.b.ins().icmp_imm_s(IntCC::Equal, x, 0);
                let b = self.b.ins().icmp_imm_s(IntCC::Equal, x, Vt::Extern.null() as i64);
                let f = self.b.ins().bor(a, b);
                self.flag(f);
            }
            O::RefFunc { function_index } => {
                let f = self.direct(function_index);
                self.st.push(f);
            }

            O::I32Const { value } => {
                let v = self.num(value as u32);
                self.st.push(v);
            }
            O::I64Const { value } => {
                let v = self.b.ins().iconst(I64, value);
                self.st.push(v);
            }
            O::F32Const { value } => {
                let v = self.b.ins().f32const(ir::immediates::Ieee32::with_bits(value.bits()));
                self.st.push(v);
            }
            O::F64Const { value } => {
                let v = self.b.ins().f64const(ir::immediates::Ieee64::with_bits(value.bits()));
                self.st.push(v);
            }
            O::I32Eqz | O::I64Eqz => {
                let x = self.pop();
                let v = self.b.ins().icmp_imm_s(IntCC::Equal, x, 0);
                self.flag(v);
            }
            O::I32Eq | O::I64Eq => self.cmp(IntCC::Equal),
            O::I32Ne | O::I64Ne => self.cmp(IntCC::NotEqual),
            O::I32LtS | O::I64LtS => self.cmp(IntCC::SignedLessThan),
            O::I32LtU | O::I64LtU => self.cmp(IntCC::UnsignedLessThan),
            O::I32GtS | O::I64GtS => self.cmp(IntCC::SignedGreaterThan),
            O::I32GtU | O::I64GtU => self.cmp(IntCC::UnsignedGreaterThan),
            O::I32LeS | O::I64LeS => self.cmp(IntCC::SignedLessThanOrEqual),
            O::I32LeU | O::I64LeU => self.cmp(IntCC::UnsignedLessThanOrEqual),
            O::I32GeS | O::I64GeS => self.cmp(IntCC::SignedGreaterThanOrEqual),
            O::I32GeU | O::I64GeU => self.cmp(IntCC::UnsignedGreaterThanOrEqual),
            O::F32Eq | O::F64Eq => self.fcmp(FloatCC::Equal),
            O::F32Ne | O::F64Ne => self.fcmp(FloatCC::NotEqual),
            O::F32Lt | O::F64Lt => self.fcmp(FloatCC::LessThan),
            O::F32Gt | O::F64Gt => self.fcmp(FloatCC::GreaterThan),
            O::F32Le | O::F64Le => self.fcmp(FloatCC::LessThanOrEqual),
            O::F32Ge | O::F64Ge => self.fcmp(FloatCC::GreaterThanOrEqual),
            O::I32Clz | O::I64Clz => un!(self, clz),
            O::I32Ctz | O::I64Ctz => un!(self, ctz),
            O::I32Popcnt | O::I64Popcnt => un!(self, popcnt),
            O::I32Add | O::I64Add => bin!(self, iadd),
            O::I32Sub | O::I64Sub => bin!(self, isub),
            O::I32Mul | O::I64Mul => bin!(self, imul),
            O::I32DivS | O::I64DivS => self.div(true, false),
            O::I32DivU | O::I64DivU => self.div(false, false),
            O::I32RemS | O::I64RemS => self.div(true, true),
            O::I32RemU | O::I64RemU => self.div(false, true),
            O::I32And | O::I64And => bin!(self, band),
            O::I32Or | O::I64Or => bin!(self, bor),
            O::I32Xor | O::I64Xor => bin!(self, bxor),
            O::I32Shl | O::I64Shl => bin!(self, ishl),
            O::I32ShrS | O::I64ShrS => bin!(self, sshr),
            O::I32ShrU | O::I64ShrU => bin!(self, ushr),
            O::I32Rotl | O::I64Rotl => bin!(self, rotl),
            O::I32Rotr | O::I64Rotr => bin!(self, rotr),
            O::F32Abs | O::F64Abs => un!(self, fabs),
            O::F32Neg | O::F64Neg => un!(self, fneg),
            O::F32Ceil | O::F64Ceil => un!(self, ceil),
            O::F32Floor | O::F64Floor => un!(self, floor),
            O::F32Trunc | O::F64Trunc => un!(self, trunc),
            O::F32Nearest | O::F64Nearest => un!(self, nearest),
            O::F32Sqrt | O::F64Sqrt => un!(self, sqrt),
            O::F32Add | O::F64Add => bin!(self, fadd),
            O::F32Sub | O::F64Sub => bin!(self, fsub),
            O::F32Mul | O::F64Mul => bin!(self, fmul),
            O::F32Div | O::F64Div => bin!(self, fdiv),
            O::F32Min | O::F64Min => bin!(self, fmin),
            O::F32Max | O::F64Max => bin!(self, fmax),
            O::F32Copysign | O::F64Copysign => bin!(self, fcopysign),
            O::I32WrapI64 => conv!(self, ireduce, I32),
            O::I32TruncF32S | O::I32TruncF64S => self.trunc(I32, true),
            O::I32TruncF32U | O::I32TruncF64U => self.trunc(I32, false),
            O::I64TruncF32S | O::I64TruncF64S => self.trunc(I64, true),
            O::I64TruncF32U | O::I64TruncF64U => self.trunc(I64, false),
            O::I32TruncSatF32S | O::I32TruncSatF64S => conv!(self, fcvt_to_sint_sat, I32),
            O::I32TruncSatF32U | O::I32TruncSatF64U => conv!(self, fcvt_to_uint_sat, I32),
            O::I64TruncSatF32S | O::I64TruncSatF64S => conv!(self, fcvt_to_sint_sat, I64),
            O::I64TruncSatF32U | O::I64TruncSatF64U => conv!(self, fcvt_to_uint_sat, I64),
            O::I64ExtendI32S => conv!(self, sextend, I64),
            O::I64ExtendI32U => conv!(self, uextend, I64),
            O::F32ConvertI32S | O::F32ConvertI64S => conv!(self, fcvt_from_sint, F32),
            O::F32ConvertI32U | O::F32ConvertI64U => conv!(self, fcvt_from_uint, F32),
            O::F64ConvertI32S | O::F64ConvertI64S => conv!(self, fcvt_from_sint, F64),
            O::F64ConvertI32U | O::F64ConvertI64U => conv!(self, fcvt_from_uint, F64),
            O::F32DemoteF64 => conv!(self, fdemote, F32),
            O::F64PromoteF32 => conv!(self, fpromote, F64),
            O::I32ReinterpretF32 => self.cast(I32),
            O::I64ReinterpretF64 => self.cast(I64),
            O::F32ReinterpretI32 => self.cast(F32),
            O::F64ReinterpretI64 => self.cast(F64),
            O::I32Extend8S => self.narrow(I8, I32),
            O::I32Extend16S => self.narrow(I16, I32),
            O::I64Extend8S => self.narrow(I8, I64),
            O::I64Extend16S => self.narrow(I16, I64),
            O::I64Extend32S => self.narrow(I32, I64),
            op => {
                if self.atomic(&op)? {
                    return Ok(());
                }
                return self.simd(op);
            }
        }
        Ok(())
    }
    fn other(&mut self) {
        let o = self.open.last_mut().unwrap();
        let (base, end) = (o.base, o.end);
        let e = o.els.take();
        if !self.dead {
            let a = args(&self.st[base..]);
            self.b.ins().jump(end, &a);
        }
        self.st.truncate(base);
        if let Some((e, p)) = e {
            self.b.switch_to_block(e);
            self.st.extend(p);
            self.dead = false;
        }
    }
    fn cast(&mut self, t: ir::Type) {
        let x = self.pop();
        let v = self.b.ins().bitcast(t, MemFlagsData::new(), x);
        self.st.push(v);
    }
    fn narrow(&mut self, t: ir::Type, to: ir::Type) {
        let x = self.pop();
        let x = self.b.ins().ireduce(t, x);
        let v = self.b.ins().sextend(to, x);
        self.st.push(v);
    }

    // ---- atomics ----
    fn atomic_addr(&mut self, a: &MemArg, size: u32) -> Value {
        let (p, o) = self.addr(a, size);
        let p = self.b.ins().iadd_imm_s(p, o as i64);
        if size > 1 {
            let c = self.b.ins().band_imm_s(p, size as i64 - 1);
            self.trap_if(c, T_ALIGN);
        }
        p
    }
    fn atomic(&mut self, op: &O) -> Result<bool, String> {
        use AtomicRmwOp as R;
        // Name, width in memory and width on the stack.
        macro_rules! table {
            ($($k:ident($($n:ident $t:ident $s:ident),*))*) => {
                match op { $($(O::$n { memarg } => (Op::$k, memarg, $t, $s),)*)* _ => return Ok(false) }
            };
        }
        enum Op {
            Load,
            Store,
            Add,
            Sub,
            And,
            Or,
            Xor,
            Xchg,
            Cas,
            Notify,
            Wait,
        }
        let (k, a, t, s) = table! {
            Load(I32AtomicLoad I32 I32, I64AtomicLoad I64 I64, I32AtomicLoad8U I8 I32, I32AtomicLoad16U I16 I32, I64AtomicLoad8U I8 I64, I64AtomicLoad16U I16 I64, I64AtomicLoad32U I32 I64)
            Store(I32AtomicStore I32 I32, I64AtomicStore I64 I64, I32AtomicStore8 I8 I32, I32AtomicStore16 I16 I32, I64AtomicStore8 I8 I64, I64AtomicStore16 I16 I64, I64AtomicStore32 I32 I64)
            Add(I32AtomicRmwAdd I32 I32, I64AtomicRmwAdd I64 I64, I32AtomicRmw8AddU I8 I32, I32AtomicRmw16AddU I16 I32, I64AtomicRmw8AddU I8 I64, I64AtomicRmw16AddU I16 I64, I64AtomicRmw32AddU I32 I64)
            Sub(I32AtomicRmwSub I32 I32, I64AtomicRmwSub I64 I64, I32AtomicRmw8SubU I8 I32, I32AtomicRmw16SubU I16 I32, I64AtomicRmw8SubU I8 I64, I64AtomicRmw16SubU I16 I64, I64AtomicRmw32SubU I32 I64)
            And(I32AtomicRmwAnd I32 I32, I64AtomicRmwAnd I64 I64, I32AtomicRmw8AndU I8 I32, I32AtomicRmw16AndU I16 I32, I64AtomicRmw8AndU I8 I64, I64AtomicRmw16AndU I16 I64, I64AtomicRmw32AndU I32 I64)
            Or(I32AtomicRmwOr I32 I32, I64AtomicRmwOr I64 I64, I32AtomicRmw8OrU I8 I32, I32AtomicRmw16OrU I16 I32, I64AtomicRmw8OrU I8 I64, I64AtomicRmw16OrU I16 I64, I64AtomicRmw32OrU I32 I64)
            Xor(I32AtomicRmwXor I32 I32, I64AtomicRmwXor I64 I64, I32AtomicRmw8XorU I8 I32, I32AtomicRmw16XorU I16 I32, I64AtomicRmw8XorU I8 I64, I64AtomicRmw16XorU I16 I64, I64AtomicRmw32XorU I32 I64)
            Xchg(I32AtomicRmwXchg I32 I32, I64AtomicRmwXchg I64 I64, I32AtomicRmw8XchgU I8 I32, I32AtomicRmw16XchgU I16 I32, I64AtomicRmw8XchgU I8 I64, I64AtomicRmw16XchgU I16 I64, I64AtomicRmw32XchgU I32 I64)
            Cas(I32AtomicRmwCmpxchg I32 I32, I64AtomicRmwCmpxchg I64 I64, I32AtomicRmw8CmpxchgU I8 I32, I32AtomicRmw16CmpxchgU I16 I32, I64AtomicRmw8CmpxchgU I8 I64, I64AtomicRmw16CmpxchgU I16 I64, I64AtomicRmw32CmpxchgU I32 I64)
            Notify(MemoryAtomicNotify I32 I32)
            Wait(MemoryAtomicWait32 I32 I32, MemoryAtomicWait64 I64 I64)
        };
        let cut = |b: &mut FunctionBuilder, v: Value| if t == s { v } else { b.ins().ireduce(t, v) };
        let r = match k {
            Op::Load => {
                let p = self.atomic_addr(a, t.bytes());
                self.b.ins().atomic_load(t, HEAP, p)
            }
            Op::Store => {
                let v = self.pop();
                let v = cut(&mut self.b, v);
                let p = self.atomic_addr(a, t.bytes());
                self.b.ins().atomic_store(HEAP, v, p);
                return Ok(true);
            }
            Op::Cas => {
                let (y, x) = (self.pop(), self.pop());
                let (x, y) = (cut(&mut self.b, x), cut(&mut self.b, y));
                let p = self.atomic_addr(a, t.bytes());
                self.b.ins().atomic_cas(HEAP, p, x, y)
            }
            Op::Notify => {
                self.pop();
                let p = self.atomic_addr(a, 4);
                self.b.ins().load(I32, HEAP, p, 0);
                let z = self.num(0);
                self.st.push(z);
                return Ok(true);
            }
            Op::Wait => {
                let (ns, x) = (self.pop(), self.pop());
                let p = self.atomic_addr(a, t.bytes());
                let v = self.b.ins().atomic_load(t, HEAP, p);
                let e = self.b.ins().icmp(IntCC::Equal, v, x);
                let e = self.b.ins().uextend(I32, e);
                let r = self.rust(h_wait as *const () as usize, &[e, ns], Some(I32));
                self.st.extend(r);
                return Ok(true);
            }
            k => {
                let o = match k {
                    Op::Add => R::Add,
                    Op::Sub => R::Sub,
                    Op::And => R::And,
                    Op::Or => R::Or,
                    Op::Xor => R::Xor,
                    _ => R::Xchg,
                };
                let v = self.pop();
                let v = cut(&mut self.b, v);
                let p = self.atomic_addr(a, t.bytes());
                self.b.ins().atomic_rmw(t, HEAP, o, p, v)
            }
        };
        let r = if t == s { r } else { self.b.ins().uextend(s, r) };
        self.st.push(r);
        Ok(true)
    }

    // ---- vectors ----
    fn vcmp(&mut self, c: IntCC, t: ir::Type) {
        let (y, x) = (self.vpop(t), self.vpop(t));
        let v = self.b.ins().icmp(c, x, y);
        self.vpush(v);
    }
    fn vfcmp(&mut self, c: FloatCC, t: ir::Type) {
        let (y, x) = (self.vpop(t), self.vpop(t));
        let v = self.b.ins().fcmp(c, x, y);
        self.vpush(v);
    }
    fn lane(&mut self, t: ir::Type, i: u8) {
        let x = self.vpop(t);
        let v = self.b.ins().extractlane(x, i);
        self.st.push(v);
    }
    fn lanex(&mut self, t: ir::Type, i: u8, signed: bool) {
        self.lane(t, i);
        let x = self.pop();
        let v = if signed { self.b.ins().sextend(I32, x) } else { self.b.ins().uextend(I32, x) };
        self.st.push(v);
    }
    fn set_lane(&mut self, t: ir::Type, i: u8) {
        let mut y = self.pop();
        if self.b.func.dfg.value_type(y) != t.lane_type() {
            y = self.b.ins().ireduce(t.lane_type(), y);
        }
        let x = self.vpop(t);
        let v = self.b.ins().insertlane(x, y, i);
        self.vpush(v);
    }
    fn splat(&mut self, t: ir::Type) {
        let mut x = self.pop();
        if self.b.func.dfg.value_type(x) != t.lane_type() {
            x = self.b.ins().ireduce(t.lane_type(), x);
        }
        let v = self.b.ins().splat(t, x);
        self.vpush(v);
    }
    fn vshift(&mut self, t: ir::Type, k: u8) {
        let n = self.pop();
        let x = self.vpop(t);
        let v = match k {
            0 => self.b.ins().ishl(x, n),
            1 => self.b.ins().sshr(x, n),
            _ => self.b.ins().ushr(x, n),
        };
        self.vpush(v);
    }
    /// The lower or upper half of the lanes at twice the width.
    fn wide(&mut self, x: Value, hi: bool, signed: bool) -> Value {
        let b = self.b.ins();
        match (hi, signed) {
            (false, true) => b.swiden_low(x),
            (true, true) => b.swiden_high(x),
            (false, false) => b.uwiden_low(x),
            (true, false) => b.uwiden_high(x),
        }
    }
    fn widen(&mut self, t: ir::Type, hi: bool, signed: bool) {
        let x = self.vpop(t);
        let v = self.wide(x, hi, signed);
        self.vpush(v);
    }
    fn ext_mul(&mut self, t: ir::Type, hi: bool, signed: bool) {
        let (y, x) = (self.vpop(t), self.vpop(t));
        let (x, y) = (self.wide(x, hi, signed), self.wide(y, hi, signed));
        let v = self.b.ins().imul(x, y);
        self.vpush(v);
    }
    fn pairwise(&mut self, t: ir::Type, signed: bool) {
        let x = self.vpop(t);
        let (l, h) = (self.wide(x, false, signed), self.wide(x, true, signed));
        let v = self.b.ins().iadd_pairwise(l, h);
        self.vpush(v);
    }
    fn dot(&mut self, t: ir::Type) -> Value {
        let (y, x) = (self.vpop(t), self.vpop(t));
        let (xl, yl) = (self.wide(x, false, true), self.wide(y, false, true));
        let (xh, yh) = (self.wide(x, true, true), self.wide(y, true, true));
        let (l, h) = (self.b.ins().imul(xl, yl), self.b.ins().imul(xh, yh));
        self.b.ins().iadd_pairwise(l, h)
    }
    fn narrow2(&mut self, t: ir::Type, signed: bool) {
        let (y, x) = (self.vpop(t), self.vpop(t));
        let v = if signed { self.b.ins().snarrow(x, y) } else { self.b.ins().unarrow(x, y) };
        self.vpush(v);
    }
    fn bits(&mut self, v: Value) {
        self.st.push(v);
    }
    /// `b < a ? b : a` and its mirror image, bit for bit.
    fn pminmax(&mut self, t: ir::Type, max: bool) {
        let (y, x) = (self.vpop(t), self.vpop(t));
        let c =
            if max { self.b.ins().fcmp(FloatCC::LessThan, x, y) } else { self.b.ins().fcmp(FloatCC::LessThan, y, x) };
        let c = self.look(c, t);
        let v = self.b.ins().bitselect(c, y, x);
        self.vpush(v);
    }
    fn select_bits(&mut self) {
        let (c, y, x) = (self.pop(), self.pop(), self.pop());
        let v = self.b.ins().bitselect(c, x, y);
        self.st.push(v);
    }
    fn madd(&mut self, t: ir::Type, neg: bool) {
        let (c, y, mut x) = (self.vpop(t), self.vpop(t), self.vpop(t));
        if neg {
            x = self.b.ins().fneg(x);
        }
        let p = self.b.ins().fmul(x, y);
        let v = self.b.ins().fadd(p, c);
        self.vpush(v);
    }
    fn vloadx(&mut self, a: &MemArg, k: u8, signed: bool) {
        let (p, o) = self.addr(a, 8);
        let b = self.b.ins();
        let v = match (k, signed) {
            (8, true) => b.sload8x8(HEAP, p, o),
            (8, false) => b.uload8x8(HEAP, p, o),
            (16, true) => b.sload16x4(HEAP, p, o),
            (16, false) => b.uload16x4(HEAP, p, o),
            (_, true) => b.sload32x2(HEAP, p, o),
            (_, false) => b.uload32x2(HEAP, p, o),
        };
        self.vpush(v);
    }
    fn load_splat(&mut self, a: &MemArg, t: ir::Type) {
        self.load(a, t.lane_type());
        self.splat(t);
    }
    fn load_zero(&mut self, a: &MemArg, t: ir::Type) {
        self.load(a, t.lane_type());
        let x = self.pop();
        let v = self.b.ins().scalar_to_vector(t, x);
        self.vpush(v);
    }
    fn load_lane(&mut self, a: &MemArg, t: ir::Type, i: u8) {
        let x = self.vpop(t);
        self.load(a, t.lane_type());
        let y = self.pop();
        let v = self.b.ins().insertlane(x, y, i);
        self.vpush(v);
    }
    fn store_lane(&mut self, a: &MemArg, t: ir::Type, i: u8) {
        self.lane(t, i);
        self.store(a, t.lane_type());
    }
    /// Two doubles to two integers, with zeros after them.
    fn trunc2(&mut self, signed: bool) {
        let x = self.vpop(F64X2);
        // The compiler only knows this narrowing beside a plain zero.
        let c = self.b.func.dfg.constants.insert(vec![0; 16].into());
        let z = self.b.ins().vconst(I64X2, c);
        let v = if signed {
            let y = self.b.ins().fcvt_to_sint_sat(I64X2, x);
            self.b.ins().snarrow(y, z)
        } else {
            let y = self.b.ins().fcvt_to_uint_sat(I64X2, x);
            self.b.ins().uunarrow(y, z)
        };
        self.vpush(v);
    }
    fn simd(&mut self, op: O) -> Result<(), String> {
        use FloatCC as F;
        use IntCC as I;
        match op {
            O::V128Const { value } => {
                let c = self.b.func.dfg.constants.insert(value.bytes().to_vec().into());
                let v = self.b.ins().vconst(I8X16, c);
                self.st.push(v);
            }
            O::V128Load { memarg: a } => self.load(&a, I8X16),
            O::V128Store { memarg: a } => self.store(&a, I8X16),
            O::V128Load8x8S { memarg: a } => self.vloadx(&a, 8, true),
            O::V128Load8x8U { memarg: a } => self.vloadx(&a, 8, false),
            O::V128Load16x4S { memarg: a } => self.vloadx(&a, 16, true),
            O::V128Load16x4U { memarg: a } => self.vloadx(&a, 16, false),
            O::V128Load32x2S { memarg: a } => self.vloadx(&a, 32, true),
            O::V128Load32x2U { memarg: a } => self.vloadx(&a, 32, false),
            O::V128Load8Splat { memarg: a } => self.load_splat(&a, I8X16),
            O::V128Load16Splat { memarg: a } => self.load_splat(&a, I16X8),
            O::V128Load32Splat { memarg: a } => self.load_splat(&a, I32X4),
            O::V128Load64Splat { memarg: a } => self.load_splat(&a, I64X2),
            O::V128Load32Zero { memarg: a } => self.load_zero(&a, I32X4),
            O::V128Load64Zero { memarg: a } => self.load_zero(&a, I64X2),
            O::V128Load8Lane { memarg: a, lane } => self.load_lane(&a, I8X16, lane),
            O::V128Load16Lane { memarg: a, lane } => self.load_lane(&a, I16X8, lane),
            O::V128Load32Lane { memarg: a, lane } => self.load_lane(&a, I32X4, lane),
            O::V128Load64Lane { memarg: a, lane } => self.load_lane(&a, I64X2, lane),
            O::V128Store8Lane { memarg: a, lane } => self.store_lane(&a, I8X16, lane),
            O::V128Store16Lane { memarg: a, lane } => self.store_lane(&a, I16X8, lane),
            O::V128Store32Lane { memarg: a, lane } => self.store_lane(&a, I32X4, lane),
            O::V128Store64Lane { memarg: a, lane } => self.store_lane(&a, I64X2, lane),
            O::I8x16Shuffle { lanes } => {
                let (y, x) = (self.pop(), self.pop());
                let k = self.b.func.dfg.immediates.push(lanes.to_vec().into());
                let v = self.b.ins().shuffle(x, y, k);
                self.st.push(v);
            }
            O::I8x16Swizzle | O::I8x16RelaxedSwizzle => vbin!(self, swizzle, I8X16),
            O::I8x16ExtractLaneS { lane } => self.lanex(I8X16, lane, true),
            O::I8x16ExtractLaneU { lane } => self.lanex(I8X16, lane, false),
            O::I16x8ExtractLaneS { lane } => self.lanex(I16X8, lane, true),
            O::I16x8ExtractLaneU { lane } => self.lanex(I16X8, lane, false),
            O::I32x4ExtractLane { lane } => self.lane(I32X4, lane),
            O::I64x2ExtractLane { lane } => self.lane(I64X2, lane),
            O::F32x4ExtractLane { lane } => self.lane(F32X4, lane),
            O::F64x2ExtractLane { lane } => self.lane(F64X2, lane),
            O::I8x16ReplaceLane { lane } => self.set_lane(I8X16, lane),
            O::I16x8ReplaceLane { lane } => self.set_lane(I16X8, lane),
            O::I32x4ReplaceLane { lane } => self.set_lane(I32X4, lane),
            O::I64x2ReplaceLane { lane } => self.set_lane(I64X2, lane),
            O::F32x4ReplaceLane { lane } => self.set_lane(F32X4, lane),
            O::F64x2ReplaceLane { lane } => self.set_lane(F64X2, lane),
            O::I8x16Splat => self.splat(I8X16),
            O::I16x8Splat => self.splat(I16X8),
            O::I32x4Splat => self.splat(I32X4),
            O::I64x2Splat => self.splat(I64X2),
            O::F32x4Splat => self.splat(F32X4),
            O::F64x2Splat => self.splat(F64X2),
            O::I8x16Eq => self.vcmp(I::Equal, I8X16),
            O::I8x16Ne => self.vcmp(I::NotEqual, I8X16),
            O::I8x16LtS => self.vcmp(I::SignedLessThan, I8X16),
            O::I8x16LtU => self.vcmp(I::UnsignedLessThan, I8X16),
            O::I8x16GtS => self.vcmp(I::SignedGreaterThan, I8X16),
            O::I8x16GtU => self.vcmp(I::UnsignedGreaterThan, I8X16),
            O::I8x16LeS => self.vcmp(I::SignedLessThanOrEqual, I8X16),
            O::I8x16LeU => self.vcmp(I::UnsignedLessThanOrEqual, I8X16),
            O::I8x16GeS => self.vcmp(I::SignedGreaterThanOrEqual, I8X16),
            O::I8x16GeU => self.vcmp(I::UnsignedGreaterThanOrEqual, I8X16),
            O::I16x8Eq => self.vcmp(I::Equal, I16X8),
            O::I16x8Ne => self.vcmp(I::NotEqual, I16X8),
            O::I16x8LtS => self.vcmp(I::SignedLessThan, I16X8),
            O::I16x8LtU => self.vcmp(I::UnsignedLessThan, I16X8),
            O::I16x8GtS => self.vcmp(I::SignedGreaterThan, I16X8),
            O::I16x8GtU => self.vcmp(I::UnsignedGreaterThan, I16X8),
            O::I16x8LeS => self.vcmp(I::SignedLessThanOrEqual, I16X8),
            O::I16x8LeU => self.vcmp(I::UnsignedLessThanOrEqual, I16X8),
            O::I16x8GeS => self.vcmp(I::SignedGreaterThanOrEqual, I16X8),
            O::I16x8GeU => self.vcmp(I::UnsignedGreaterThanOrEqual, I16X8),
            O::I32x4Eq => self.vcmp(I::Equal, I32X4),
            O::I32x4Ne => self.vcmp(I::NotEqual, I32X4),
            O::I32x4LtS => self.vcmp(I::SignedLessThan, I32X4),
            O::I32x4LtU => self.vcmp(I::UnsignedLessThan, I32X4),
            O::I32x4GtS => self.vcmp(I::SignedGreaterThan, I32X4),
            O::I32x4GtU => self.vcmp(I::UnsignedGreaterThan, I32X4),
            O::I32x4LeS => self.vcmp(I::SignedLessThanOrEqual, I32X4),
            O::I32x4LeU => self.vcmp(I::UnsignedLessThanOrEqual, I32X4),
            O::I32x4GeS => self.vcmp(I::SignedGreaterThanOrEqual, I32X4),
            O::I32x4GeU => self.vcmp(I::UnsignedGreaterThanOrEqual, I32X4),
            O::I64x2Eq => self.vcmp(I::Equal, I64X2),
            O::I64x2Ne => self.vcmp(I::NotEqual, I64X2),
            O::I64x2LtS => self.vcmp(I::SignedLessThan, I64X2),
            O::I64x2GtS => self.vcmp(I::SignedGreaterThan, I64X2),
            O::I64x2LeS => self.vcmp(I::SignedLessThanOrEqual, I64X2),
            O::I64x2GeS => self.vcmp(I::SignedGreaterThanOrEqual, I64X2),
            O::F32x4Eq => self.vfcmp(F::Equal, F32X4),
            O::F32x4Ne => self.vfcmp(F::NotEqual, F32X4),
            O::F32x4Lt => self.vfcmp(F::LessThan, F32X4),
            O::F32x4Gt => self.vfcmp(F::GreaterThan, F32X4),
            O::F32x4Le => self.vfcmp(F::LessThanOrEqual, F32X4),
            O::F32x4Ge => self.vfcmp(F::GreaterThanOrEqual, F32X4),
            O::F64x2Eq => self.vfcmp(F::Equal, F64X2),
            O::F64x2Ne => self.vfcmp(F::NotEqual, F64X2),
            O::F64x2Lt => self.vfcmp(F::LessThan, F64X2),
            O::F64x2Gt => self.vfcmp(F::GreaterThan, F64X2),
            O::F64x2Le => self.vfcmp(F::LessThanOrEqual, F64X2),
            O::F64x2Ge => self.vfcmp(F::GreaterThanOrEqual, F64X2),
            O::V128Not => un!(self, bnot),
            O::V128And => bin!(self, band),
            O::V128AndNot => bin!(self, band_not),
            O::V128Or => bin!(self, bor),
            O::V128Xor => bin!(self, bxor),
            O::V128Bitselect
            | O::I8x16RelaxedLaneselect
            | O::I16x8RelaxedLaneselect
            | O::I32x4RelaxedLaneselect
            | O::I64x2RelaxedLaneselect => self.select_bits(),
            O::V128AnyTrue => {
                let x = self.pop();
                let v = self.b.ins().vany_true(x);
                self.flag(v);
            }
            O::I8x16AllTrue | O::I16x8AllTrue | O::I32x4AllTrue | O::I64x2AllTrue => {
                let x = self.vpop(match op {
                    O::I8x16AllTrue => I8X16,
                    O::I16x8AllTrue => I16X8,
                    O::I32x4AllTrue => I32X4,
                    _ => I64X2,
                });
                let v = self.b.ins().vall_true(x);
                self.flag(v);
            }
            O::I8x16Bitmask | O::I16x8Bitmask | O::I32x4Bitmask | O::I64x2Bitmask => {
                let x = self.vpop(match op {
                    O::I8x16Bitmask => I8X16,
                    O::I16x8Bitmask => I16X8,
                    O::I32x4Bitmask => I32X4,
                    _ => I64X2,
                });
                let v = self.b.ins().vhigh_bits(I32, x);
                self.bits(v);
            }
            O::I8x16Abs => vun!(self, iabs, I8X16),
            O::I16x8Abs => vun!(self, iabs, I16X8),
            O::I32x4Abs => vun!(self, iabs, I32X4),
            O::I64x2Abs => vun!(self, iabs, I64X2),
            O::I8x16Neg => vun!(self, ineg, I8X16),
            O::I16x8Neg => vun!(self, ineg, I16X8),
            O::I32x4Neg => vun!(self, ineg, I32X4),
            O::I64x2Neg => vun!(self, ineg, I64X2),
            O::I8x16Popcnt => vun!(self, popcnt, I8X16),
            O::I8x16NarrowI16x8S => self.narrow2(I16X8, true),
            O::I8x16NarrowI16x8U => self.narrow2(I16X8, false),
            O::I16x8NarrowI32x4S => self.narrow2(I32X4, true),
            O::I16x8NarrowI32x4U => self.narrow2(I32X4, false),
            O::I8x16Shl => self.vshift(I8X16, 0),
            O::I8x16ShrS => self.vshift(I8X16, 1),
            O::I8x16ShrU => self.vshift(I8X16, 2),
            O::I16x8Shl => self.vshift(I16X8, 0),
            O::I16x8ShrS => self.vshift(I16X8, 1),
            O::I16x8ShrU => self.vshift(I16X8, 2),
            O::I32x4Shl => self.vshift(I32X4, 0),
            O::I32x4ShrS => self.vshift(I32X4, 1),
            O::I32x4ShrU => self.vshift(I32X4, 2),
            O::I64x2Shl => self.vshift(I64X2, 0),
            O::I64x2ShrS => self.vshift(I64X2, 1),
            O::I64x2ShrU => self.vshift(I64X2, 2),
            O::I8x16Add => vbin!(self, iadd, I8X16),
            O::I16x8Add => vbin!(self, iadd, I16X8),
            O::I32x4Add => vbin!(self, iadd, I32X4),
            O::I64x2Add => vbin!(self, iadd, I64X2),
            O::I8x16Sub => vbin!(self, isub, I8X16),
            O::I16x8Sub => vbin!(self, isub, I16X8),
            O::I32x4Sub => vbin!(self, isub, I32X4),
            O::I64x2Sub => vbin!(self, isub, I64X2),
            O::I16x8Mul => vbin!(self, imul, I16X8),
            O::I32x4Mul => vbin!(self, imul, I32X4),
            O::I64x2Mul => vbin!(self, imul, I64X2),
            O::I8x16AddSatS => vbin!(self, sadd_sat, I8X16),
            O::I8x16AddSatU => vbin!(self, uadd_sat, I8X16),
            O::I16x8AddSatS => vbin!(self, sadd_sat, I16X8),
            O::I16x8AddSatU => vbin!(self, uadd_sat, I16X8),
            O::I8x16SubSatS => vbin!(self, ssub_sat, I8X16),
            O::I8x16SubSatU => vbin!(self, usub_sat, I8X16),
            O::I16x8SubSatS => vbin!(self, ssub_sat, I16X8),
            O::I16x8SubSatU => vbin!(self, usub_sat, I16X8),
            O::I8x16MinS => vbin!(self, smin, I8X16),
            O::I8x16MinU => vbin!(self, umin, I8X16),
            O::I8x16MaxS => vbin!(self, smax, I8X16),
            O::I8x16MaxU => vbin!(self, umax, I8X16),
            O::I16x8MinS => vbin!(self, smin, I16X8),
            O::I16x8MinU => vbin!(self, umin, I16X8),
            O::I16x8MaxS => vbin!(self, smax, I16X8),
            O::I16x8MaxU => vbin!(self, umax, I16X8),
            O::I32x4MinS => vbin!(self, smin, I32X4),
            O::I32x4MinU => vbin!(self, umin, I32X4),
            O::I32x4MaxS => vbin!(self, smax, I32X4),
            O::I32x4MaxU => vbin!(self, umax, I32X4),
            O::I8x16AvgrU => vbin!(self, avg_round, I8X16),
            O::I16x8AvgrU => vbin!(self, avg_round, I16X8),
            O::I16x8Q15MulrSatS | O::I16x8RelaxedQ15mulrS => vbin!(self, sqmul_round_sat, I16X8),
            O::I16x8ExtAddPairwiseI8x16S => self.pairwise(I8X16, true),
            O::I16x8ExtAddPairwiseI8x16U => self.pairwise(I8X16, false),
            O::I32x4ExtAddPairwiseI16x8S => self.pairwise(I16X8, true),
            O::I32x4ExtAddPairwiseI16x8U => self.pairwise(I16X8, false),
            O::I16x8ExtendLowI8x16S => self.widen(I8X16, false, true),
            O::I16x8ExtendHighI8x16S => self.widen(I8X16, true, true),
            O::I16x8ExtendLowI8x16U => self.widen(I8X16, false, false),
            O::I16x8ExtendHighI8x16U => self.widen(I8X16, true, false),
            O::I32x4ExtendLowI16x8S => self.widen(I16X8, false, true),
            O::I32x4ExtendHighI16x8S => self.widen(I16X8, true, true),
            O::I32x4ExtendLowI16x8U => self.widen(I16X8, false, false),
            O::I32x4ExtendHighI16x8U => self.widen(I16X8, true, false),
            O::I64x2ExtendLowI32x4S => self.widen(I32X4, false, true),
            O::I64x2ExtendHighI32x4S => self.widen(I32X4, true, true),
            O::I64x2ExtendLowI32x4U => self.widen(I32X4, false, false),
            O::I64x2ExtendHighI32x4U => self.widen(I32X4, true, false),
            O::I16x8ExtMulLowI8x16S => self.ext_mul(I8X16, false, true),
            O::I16x8ExtMulHighI8x16S => self.ext_mul(I8X16, true, true),
            O::I16x8ExtMulLowI8x16U => self.ext_mul(I8X16, false, false),
            O::I16x8ExtMulHighI8x16U => self.ext_mul(I8X16, true, false),
            O::I32x4ExtMulLowI16x8S => self.ext_mul(I16X8, false, true),
            O::I32x4ExtMulHighI16x8S => self.ext_mul(I16X8, true, true),
            O::I32x4ExtMulLowI16x8U => self.ext_mul(I16X8, false, false),
            O::I32x4ExtMulHighI16x8U => self.ext_mul(I16X8, true, false),
            O::I64x2ExtMulLowI32x4S => self.ext_mul(I32X4, false, true),
            O::I64x2ExtMulHighI32x4S => self.ext_mul(I32X4, true, true),
            O::I64x2ExtMulLowI32x4U => self.ext_mul(I32X4, false, false),
            O::I64x2ExtMulHighI32x4U => self.ext_mul(I32X4, true, false),
            O::I32x4DotI16x8S => {
                let v = self.dot(I16X8);
                self.vpush(v);
            }
            O::I16x8RelaxedDotI8x16I7x16S => {
                let v = self.dot(I8X16);
                self.vpush(v);
            }
            O::I32x4RelaxedDotI8x16I7x16AddS => {
                let c = self.vpop(I32X4);
                let v = self.dot(I8X16);
                let (l, h) = (self.wide(v, false, true), self.wide(v, true, true));
                let v = self.b.ins().iadd_pairwise(l, h);
                let v = self.b.ins().iadd(v, c);
                self.vpush(v);
            }
            O::F32x4Ceil => vun!(self, ceil, F32X4),
            O::F32x4Floor => vun!(self, floor, F32X4),
            O::F32x4Trunc => vun!(self, trunc, F32X4),
            O::F32x4Nearest => vun!(self, nearest, F32X4),
            O::F32x4Abs => vun!(self, fabs, F32X4),
            O::F32x4Neg => vun!(self, fneg, F32X4),
            O::F32x4Sqrt => vun!(self, sqrt, F32X4),
            O::F64x2Ceil => vun!(self, ceil, F64X2),
            O::F64x2Floor => vun!(self, floor, F64X2),
            O::F64x2Trunc => vun!(self, trunc, F64X2),
            O::F64x2Nearest => vun!(self, nearest, F64X2),
            O::F64x2Abs => vun!(self, fabs, F64X2),
            O::F64x2Neg => vun!(self, fneg, F64X2),
            O::F64x2Sqrt => vun!(self, sqrt, F64X2),
            O::F32x4Add => vbin!(self, fadd, F32X4),
            O::F32x4Sub => vbin!(self, fsub, F32X4),
            O::F32x4Mul => vbin!(self, fmul, F32X4),
            O::F32x4Div => vbin!(self, fdiv, F32X4),
            O::F32x4Min | O::F32x4RelaxedMin => vbin!(self, fmin, F32X4),
            O::F32x4Max | O::F32x4RelaxedMax => vbin!(self, fmax, F32X4),
            O::F64x2Add => vbin!(self, fadd, F64X2),
            O::F64x2Sub => vbin!(self, fsub, F64X2),
            O::F64x2Mul => vbin!(self, fmul, F64X2),
            O::F64x2Div => vbin!(self, fdiv, F64X2),
            O::F64x2Min | O::F64x2RelaxedMin => vbin!(self, fmin, F64X2),
            O::F64x2Max | O::F64x2RelaxedMax => vbin!(self, fmax, F64X2),
            O::F32x4PMin => self.pminmax(F32X4, false),
            O::F32x4PMax => self.pminmax(F32X4, true),
            O::F64x2PMin => self.pminmax(F64X2, false),
            O::F64x2PMax => self.pminmax(F64X2, true),
            O::F32x4RelaxedMadd => self.madd(F32X4, false),
            O::F32x4RelaxedNmadd => self.madd(F32X4, true),
            O::F64x2RelaxedMadd => self.madd(F64X2, false),
            O::F64x2RelaxedNmadd => self.madd(F64X2, true),
            O::I32x4TruncSatF32x4S | O::I32x4RelaxedTruncF32x4S => vconv!(self, fcvt_to_sint_sat, F32X4, I32X4),
            O::I32x4TruncSatF32x4U | O::I32x4RelaxedTruncF32x4U => vconv!(self, fcvt_to_uint_sat, F32X4, I32X4),
            O::F32x4ConvertI32x4S => vconv!(self, fcvt_from_sint, I32X4, F32X4),
            O::F32x4ConvertI32x4U => vconv!(self, fcvt_from_uint, I32X4, F32X4),
            O::I32x4TruncSatF64x2SZero | O::I32x4RelaxedTruncF64x2SZero => self.trunc2(true),
            O::I32x4TruncSatF64x2UZero | O::I32x4RelaxedTruncF64x2UZero => self.trunc2(false),
            O::F64x2ConvertLowI32x4S => {
                let x = self.vpop(I32X4);
                let x = self.b.ins().swiden_low(x);
                let v = self.b.ins().fcvt_from_sint(F64X2, x);
                self.vpush(v);
            }
            O::F64x2ConvertLowI32x4U => {
                let x = self.vpop(I32X4);
                let x = self.b.ins().uwiden_low(x);
                let v = self.b.ins().fcvt_from_uint(F64X2, x);
                self.vpush(v);
            }
            O::F32x4DemoteF64x2Zero => vun!(self, fvdemote, F64X2),
            O::F64x2PromoteLowF32x4 => vun!(self, fvpromote_low, F32X4),
            x => return Err(format!("instruction not supported: {x:?}")),
        }
        Ok(())
    }
}
fn val(v: wasmparser::ValType) -> Vt {
    match v {
        wasmparser::ValType::I32 => Vt::I32,
        wasmparser::ValType::I64 => Vt::I64,
        wasmparser::ValType::F32 => Vt::F32,
        wasmparser::ValType::F64 => Vt::F64,
        wasmparser::ValType::V128 => Vt::V128,
        wasmparser::ValType::Ref(r) if r.is_extern_ref() => Vt::Extern,
        _ => Vt::Func,
    }
}
