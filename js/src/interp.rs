//! The bytecode interpreter: frames, calls, generators and exceptions.
use crate::ast::FnKind;
use crate::builtins::decorators;
use crate::bytecode::*;
use crate::gc::*;
#[cfg(any(unix, windows))]
use crate::jit;
use crate::object::*;
use crate::string::*;
use crate::value::*;
use crate::{Res, Vm, P};
use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{Signed, ToPrimitive, Zero};
use std::cmp::Ordering;

pub const MAX_FRAMES: usize = 9000;
pub(crate) const CONS: u8 = 1;
pub(crate) const ENTRY: u8 = 2;
/// Called from another realm.
pub(crate) const CROSS: u8 = 4;

pub struct Frame {
    pub code: Gc<Code>,
    pub pc: u32,
    pub base: u32,
    pub ret: u16,
    pub flags: u8,
    pub env: Option<Gc<Env>>,
    pub func: Obj,
    pub this: Value,
    pub nt: Value,
    pub args: Vec<Value>,
    /// Generator object this frame belongs to.
    pub gen: Option<Obj>,
}
impl Frame {
    pub fn trace(&self, m: &mut Marker) {
        m.gc(self.code);
        m.opt(self.env);
        m.gc(self.func);
        m.val(self.this);
        m.val(self.nt);
        m.vals(&self.args);
        m.opt(self.gen);
    }
    /// Source offset of the current instruction.
    pub fn pos(&self) -> u32 {
        let l = &self.code.lines;
        let i = l.partition_point(|x| x.0 < self.pc.max(1));
        if i == 0 {
            self.code.range.0
        } else {
            l[i - 1].1
        }
    }
}
/// Why a nested `run` returned.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Signal {
    Return,
    Yield,
    YieldRaw,
    Await,
}

pub fn cmp_big_num(b: &BigInt, n: f64) -> Option<Ordering> {
    if n != n {
        return None;
    }
    if n.is_infinite() {
        return Some(if n > 0.0 { Ordering::Less } else { Ordering::Greater });
    }
    let t = <BigInt as num_traits::FromPrimitive>::from_f64(n.trunc()).unwrap();
    Some(b.cmp(&t).then_with(|| 0.0f64.partial_cmp(&n.fract()).unwrap()))
}

impl Vm {
    // ---- operators, slow paths ----
    pub(crate) fn add(&mut self, a: Value, b: Value) -> Res {
        if a.is_num() && b.is_num() {
            return Ok(Value::num(a.as_num() + b.as_num()));
        }
        if a.is_str() && b.is_str() {
            return self.concat(a.as_str(), b.as_str());
        }
        let a = self.to_prim(a, "default")?;
        let b = self.to_prim(b, "default")?;
        if a.is_str() || b.is_str() {
            let x = self.to_str(a)?;
            let y = self.to_str(b)?;
            return self.concat(x, y);
        }
        self.arith(b'+', a, b)
    }
    pub fn concat(&mut self, a: Str, b: Str) -> Res {
        let n = a.len() + b.len();
        if a.len() == 0 {
            return Ok(Value::str(b));
        }
        if b.len() == 0 {
            return Ok(Value::str(a));
        }
        if n > 536870888 {
            return self.range_err("Invalid string length");
        }
        if n < 32 {
            let s = match (a.view(), b.view()) {
                (View::L(x), View::L(y)) => {
                    let mut v = Vec::with_capacity(n);
                    v.extend_from_slice(x);
                    v.extend_from_slice(y);
                    JsStr::latin1(v)
                }
                (x, y) => JsStr::wide(x.iter().chain(y.iter()).collect()),
            };
            return Ok(Value::str(self.heap.alloc(s)));
        }
        Ok(Value::str(self.heap.alloc(JsStr::rope(a, b))))
    }
    pub(crate) fn arith(&mut self, op: u8, a: Value, b: Value) -> Res {
        let a = self.to_numeric(a)?;
        let b = self.to_numeric(b)?;
        if a.is_big() || b.is_big() {
            if !(a.is_big() && b.is_big()) {
                return self.type_err("Cannot mix BigInt and other types, use explicit conversions");
            }
            return self.big_arith(op, &a.as_big(), &b.as_big());
        }
        let (x, y) = (a.as_num(), b.as_num());
        Ok(match op {
            b'+' => Value::num(x + y),
            b'-' => Value::num(x - y),
            b'*' => Value::num(x * y),
            b'/' => Value::num(x / y),
            b'%' => Value::num(if y.is_infinite() && x.is_finite() {
                x
            } else {
                let r = x % y;
                if r == 0.0 && x.is_sign_negative() {
                    -0.0
                } else {
                    r
                }
            }),
            b'p' => Value::num(crate::builtins::math::pow(x, y)),
            b'&' => Value::int(to_int32(x) & to_int32(y)),
            b'|' => Value::int(to_int32(x) | to_int32(y)),
            b'^' => Value::int(to_int32(x) ^ to_int32(y)),
            b'l' => Value::int(to_int32(x).wrapping_shl(to_int32(y) as u32)),
            b'r' => Value::int(to_int32(x).wrapping_shr(to_int32(y) as u32)),
            _ => Value::from((to_int32(x) as u32).wrapping_shr(to_int32(y) as u32)),
        })
    }
    fn big_arith(&mut self, op: u8, x: &BigInt, y: &BigInt) -> Res {
        let shl = |vm: &mut Vm, x: &BigInt, n: &BigInt| -> Res<BigInt> {
            if n.is_negative() {
                return Ok(match (-n).to_u64() {
                    Some(n) => x >> n,
                    None => BigInt::from(if x.is_negative() { -1 } else { 0 }),
                });
            }
            match n.to_u64() {
                Some(n) if n < 1 << 30 => Ok(x << n),
                _ if x.is_zero() => Ok(BigInt::zero()),
                _ => vm.range_err("Maximum BigInt size exceeded"),
            }
        };
        let r = match op {
            b'+' => x + y,
            b'-' => x - y,
            b'*' => {
                if x.bits() + y.bits() > 1 << 30 {
                    return self.range_err("Maximum BigInt size exceeded");
                }
                x * y
            }
            b'/' | b'%' => {
                if y.is_zero() {
                    return self.range_err("Division by zero");
                }
                if op == b'/' {
                    x / y
                } else {
                    x % y
                }
            }
            b'p' => {
                if y.is_negative() {
                    return self.range_err("Exponent must be non-negative");
                }
                match y.to_u32() {
                    Some(n) if x.bits() * (n as u64) < 1 << 30 => x.pow(n),
                    _ if x.is_zero() || *x == BigInt::from(1) => x.clone(),
                    _ if *x == BigInt::from(-1) => {
                        if y.is_even() {
                            BigInt::from(1)
                        } else {
                            x.clone()
                        }
                    }
                    _ => return self.range_err("Maximum BigInt size exceeded"),
                }
            }
            b'&' => x & y,
            b'|' => x | y,
            b'^' => x ^ y,
            b'l' => shl(self, x, y)?,
            b'r' => shl(self, x, &-y)?,
            _ => return self.type_err("BigInts have no unsigned right shift, use >> instead"),
        };
        Ok(self.new_big(r))
    }
    /// `a < b`; None when unordered. `left` gives evaluation order.
    pub(crate) fn compare(&mut self, a: Value, b: Value, left: bool) -> Res<Option<Ordering>> {
        if a.is_num() && b.is_num() {
            return Ok(a.as_num().partial_cmp(&b.as_num()));
        }
        let (a, b) = if left {
            let x = self.to_prim(a, "number")?;
            let y = self.to_prim(b, "number")?;
            (x, y)
        } else {
            let y = self.to_prim(b, "number")?;
            let x = self.to_prim(a, "number")?;
            (x, y)
        };
        if a.is_str() && b.is_str() {
            return Ok(Some(a.as_str().view().cmp(b.as_str().view())));
        }
        if a.is_big() && b.is_str() {
            return Ok(crate::ops::str_to_big(b.as_str().view()).map(|y| a.as_big().cmp(&y)));
        }
        if a.is_str() && b.is_big() {
            return Ok(crate::ops::str_to_big(a.as_str().view()).map(|x| x.cmp(&b.as_big())));
        }
        let a = self.to_numeric(a)?;
        let b = self.to_numeric(b)?;
        Ok(match (a.is_big(), b.is_big()) {
            (true, true) => Some(a.as_big().cmp(&b.as_big())),
            (true, false) => cmp_big_num(&a.as_big(), b.as_num()),
            (false, true) => cmp_big_num(&b.as_big(), a.as_num()).map(|o| o.reverse()),
            _ => a.as_num().partial_cmp(&b.as_num()),
        })
    }
    pub fn type_of(&self, v: Value) -> Atom {
        if v.is_num() {
            a::number
        } else if v.is_str() {
            a::string
        } else if v.is_bool() {
            a::boolean
        } else if v.is_undef() {
            a::undefined
        } else if v.is_null() {
            a::object
        } else if v.is_sym() {
            a::symbol
        } else if v.is_big() {
            a::bigint
        } else if v.as_obj().has(F_HTMLDDA) {
            a::undefined
        } else if v.as_obj().callable() {
            a::function
        } else {
            a::object
        }
    }

    // ---- property access with inline caches ----
    #[inline(never)]
    pub(crate) fn get_field_slow(&mut self, v: Value, k: PropKey, ic: *mut Ic) -> Res {
        let start = if let Some(o) = v.to_obj() {
            o
        } else {
            if v.is_nullish() || v.is_empty() || k.is_index() {
                return self.get_v(v, k);
            }
            self.prim_proto(v).0
        };
        if start.has(F_EXOTIC | F_LAZY) && v.is_obj() {
            if start.has(F_EXOTIC) {
                return self.get_recv(start, k, v);
            }
            self.own_raw(start, k);
        }
        let mut o = start;
        loop {
            if o.has(F_EXOTIC) && !(o.class == Class::String && k != a::length) {
                return self.get_recv(o, k, v);
            }
            if o.class == Class::Array && k == a::length {
                return Ok(Value::from(o.alen));
            }
            if o.has(F_LAZY) {
                self.own_raw(o, k);
            }
            if let Some((i, f)) = o.shape.find(k) {
                let x = o.slots[i];
                if f & ACC != 0 {
                    let g = x.as_cell::<Accessor>().get;
                    return if g.is_undef() { Ok(g) } else { self.call(g, v, &[]) };
                }
                if v.is_obj() {
                    unsafe {
                        *ic = Ic {
                            shape: start.shape.id,
                            slot: i as u32,
                            epoch: self.proto_epoch,
                            holder: if o == start { None } else { Some(o) },
                            next: None,
                        };
                    }
                } else {
                    unsafe {
                        *ic = Ic {
                            shape: 0,
                            slot: i as u32,
                            epoch: self.proto_epoch,
                            holder: Some(o),
                            next: Some(start.shape),
                        };
                    }
                }
                return Ok(x);
            }
            match o.shape.proto {
                Some(p) => o = p,
                None => return Ok(Value::UNDEF),
            }
        }
    }
    #[inline(never)]
    pub(crate) fn set_field_slow(&mut self, t: Value, k: PropKey, v: Value, strict: bool, ic: *mut Ic) -> Res<()> {
        let Some(o) = t.to_obj() else {
            if t.is_nullish() || t.is_empty() {
                let m = format!(
                    "Cannot set properties of {} (setting '{}')",
                    if t.is_null() { "null" } else { "undefined" },
                    self.key_name(k)
                );
                return self.type_err(&m);
            }
            let (p, _) = self.prim_proto(t);
            if !self.set_recv(p, k, v, t)? && strict {
                let m = format!(
                    "Cannot create property '{}' on {} '{}'",
                    self.key_name(k),
                    self.atom_str(self.type_of(t)).to_rust(),
                    self.inspect(t)
                );
                return self.type_err(&m);
            }
            return Ok(());
        };
        if !o.has(F_EXOTIC | F_LAZY) {
            if let Some((i, f)) = o.shape.find(k) {
                if f & (W | ACC) == W {
                    unsafe {
                        *ic = Ic { shape: o.shape.id, slot: i as u32, epoch: 0, holder: None, next: None };
                    }
                    o.m().slots[i] = v;
                    return Ok(());
                }
            } else if o.has(F_EXT)
                && !o.has(F_IS_PROTO)
                && !k.is_index()
                && !(o.class == Class::Array && (k == a::length || self.elem_index(k).is_some()))
            {
                // Cache the add transition when nothing on the chain intercepts it.
                let mut p = o.shape.proto;
                let mut clean = true;
                while let Some(x) = p {
                    if x.has(F_EXOTIC | F_LAZY)
                        || x.shape.find(k).is_some()
                        || x.class == Class::Array && k == a::length
                    {
                        clean = false;
                        break;
                    }
                    p = x.shape.proto;
                }
                if clean {
                    let old = o.shape;
                    self.add_prop(o, k, v, WEC);
                    if !old.dict && !o.shape.dict {
                        unsafe {
                            *ic = Ic {
                                shape: old.id,
                                slot: o.slots.len() as u32 - 1,
                                epoch: self.proto_epoch,
                                holder: None,
                                next: Some(o.shape),
                            };
                        }
                    }
                    return Ok(());
                }
            }
        }
        if !self.set(o, k, v)? && strict {
            return self.set_failed(o, k);
        }
        Ok(())
    }
    #[inline(never)]
    pub(crate) fn get_elem_slow(&mut self, o: Value, k: Value) -> Res {
        if o.is_str() && k.is_int() {
            let s = o.as_str();
            let i = k.as_int();
            if i >= 0 && (i as usize) < s.len() {
                let c = s.at(i as usize);
                return Ok(self.char_str(c));
            }
        }
        if let Some(x) = o.to_obj() {
            if x.class == Class::Typed && k.is_int() && k.as_int() >= 0 {
                return Ok(crate::builtins::typed::get_elem(self, x, k.as_int() as usize).unwrap_or(Value::UNDEF));
            }
        }
        if o.is_nullish() || o.is_empty() {
            let n = if k.is_obj() {
                "[object]".into()
            } else if k.is_sym() {
                let k = self.to_key(k)?;
                self.key_name(k)
            } else {
                self.to_str_prim(k).to_rust()
            };
            let m =
                format!("Cannot read properties of {} (reading '{n}')", if o.is_null() { "null" } else { "undefined" });
            return self.type_err(&m);
        }
        let k = self.to_key(k)?;
        self.get_v(o, k)
    }
    #[inline(never)]
    pub(crate) fn set_elem_slow(&mut self, o: Value, k: Value, v: Value, strict: bool) -> Res<()> {
        if let Some(x) = o.to_obj() {
            if k.is_int() && k.as_int() >= 0 {
                let i = k.as_int() as usize;
                if x.class == Class::Typed && !x.typed().buf.buf().fixed {
                    return crate::builtins::typed::set_elem(self, x, i, v);
                }
                // Appending to a plain array.
                if x.class == Class::Array
                    && i == x.elements.len()
                    && i == x.alen as usize
                    && x.flags & (F_EXT | F_LEN_RO | F_SPARSE | F_FROZEN_EL | F_SEALED_EL | F_IS_PROTO) == F_EXT
                    && !self.protos[P::Array as usize].has(F_SPARSE)
                    && !self.protos[P::Object as usize].has(F_SPARSE)
                    && x.shape.proto == Some(self.protos[P::Array as usize])
                {
                    let e = &mut x.m().elements;
                    let c = e.capacity();
                    e.push(v);
                    self.heap.allocated += (e.capacity() - c) * 8;
                    x.m().alen += 1;
                    return Ok(());
                }
            }
        } else if o.is_nullish() || o.is_empty() {
            let kk = self.to_key(k)?;
            let m = format!(
                "Cannot set properties of {} (setting '{}')",
                if o.is_null() { "null" } else { "undefined" },
                self.key_name(kk)
            );
            return self.type_err(&m);
        }
        let k = self.to_key(k)?;
        let mut ic = Ic::EMPTY;
        self.set_field_slow(o, k, v, strict, &mut ic)
    }
    pub(crate) fn global_lookup(&mut self, k: PropKey, soft: bool, ic: *mut Ic) -> Res {
        let l = self.global_lex;
        if let Some((i, _)) = l.shape.find(k) {
            let v = l.slots[i];
            if v.is_empty() {
                let m = format!("Cannot access '{}' before initialization", self.key_name(k));
                return self.ref_err(&m);
            }
            unsafe {
                *ic = Ic { shape: l.shape.id, slot: i as u32, epoch: 0, holder: Some(l), next: None };
            }
            return Ok(v);
        }
        let g = self.global;
        if let Some((i, f)) = g.shape.find(k) {
            if f & ACC == 0 && !g.has(F_EXOTIC) {
                unsafe {
                    *ic = Ic { shape: g.shape.id, slot: i as u32, epoch: 0, holder: Some(g), next: None };
                }
                return Ok(g.slots[i]);
            }
        }
        if self.has(g, k)? {
            return self.get(g, k);
        }
        if soft {
            return Ok(Value::UNDEF);
        }
        self.not_defined(k)?;
        Ok(Value::UNDEF)
    }
    fn not_defined(&mut self, k: PropKey) -> Res<()> {
        let m = format!("{} is not defined", self.key_name(k));
        self.ref_err(&m)
    }
    fn global_store(&mut self, k: PropKey, v: Value, strict: bool) -> Res<()> {
        let l = self.global_lex;
        if let Some((i, f)) = l.shape.find(k) {
            if l.slots[i].is_empty() {
                let m = format!("Cannot access '{}' before initialization", self.key_name(k));
                return self.ref_err(&m);
            }
            if f & W == 0 {
                return self.type_err("Assignment to constant variable.");
            }
            l.m().slots[i] = v;
            return Ok(());
        }
        let g = self.global;
        if strict && !self.has(g, k)? {
            return self.not_defined(k);
        }
        if !self.set(g, k, v)? && strict {
            return self.set_failed(g, k);
        }
        Ok(())
    }

    // ---- calls ----
    /// Pushes a frame whose arguments start at stack slot `argv`.
    #[inline]
    fn push_frame(&mut self, f: Obj, this: Value, argv: usize, argc: usize, ret: u16, flags: u8, nt: Value) -> Res<()> {
        let Internal::Closure(c) = &f.int else { unreachable!() };
        let code = c.code;
        let (np, nr) = (code.nparams as usize, code.nregs as usize);
        if self.frames.len() + 1 >= MAX_FRAMES || argv + nr + 64 > self.stack_len() {
            return self.range_err("Maximum call stack size exceeded");
        }
        if code.ics.len() != code.ic_keys.len() {
            code.m().ics = vec![Ic::EMPTY; code.ic_keys.len()].into();
        }
        if code.run.is_null() {
            code.m().run = code.ins.as_ptr();
        }
        let args = if code.uses_args { self.stack_slice(argv, argc).to_vec() } else { Vec::new() };
        unsafe {
            let p = self.stack_ptr().add(argv);
            let have = argc.min(np);
            std::slice::from_raw_parts_mut(p.add(have), nr - have).fill(Value::UNDEF);
        }
        self.frames.push(Frame {
            code,
            pc: 0,
            base: argv as u32,
            ret,
            flags,
            env: c.env,
            func: f,
            this,
            nt,
            args,
            gen: None,
        });
        self.sp = argv + nr;
        #[cfg(any(unix, windows))]
        {
            let c = code.m();
            c.heat += 1;
            if c.heat > 0 {
                let r = unsafe { self.stack_ptr().add(argv) };
                self.heat_up(code, 0, r);
            }
        }
        Ok(())
    }
    #[inline(always)]
    fn stack_ptr(&mut self) -> *mut Value {
        self.stack_mut().as_mut_ptr()
    }
    #[inline(always)]
    fn stack_slice<'a>(&mut self, at: usize, n: usize) -> &'a [Value] {
        unsafe { std::slice::from_raw_parts(self.stack_ptr().add(at), n) }
    }

    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> Res {
        self.invoke_fn(f, this, args, None)
    }
    pub fn construct(&mut self, f: Value, args: &[Value], nt: Option<Value>) -> Res {
        if !self.is_ctor(f) {
            let m = format!("{} is not a constructor", self.inspect(f));
            return self.type_err(&m);
        }
        self.invoke_fn(f, Value::UNDEF, args, Some(nt.unwrap_or(f)))
    }
    fn invoke_fn(&mut self, f: Value, this: Value, args: &[Value], nt: Option<Value>) -> Res {
        self.check_native_stack()?;
        let Some(o) = f.to_obj().filter(|o| o.callable()) else {
            let m = format!("{} is not a function", self.inspect(f));
            return self.type_err(&m);
        };
        if o.alen != self.realm && matches!(o.int, Internal::Closure(_) | Internal::Native(_)) {
            return self.in_realm(o.alen, |vm| {
                vm.crossed = true;
                vm.invoke_fn(f, this, args, nt)
            });
        }
        let cross = if std::mem::take(&mut self.crossed) { CROSS } else { 0 };
        let Internal::Closure(_) = &o.int else { return self.call_other(o, this, args, nt) };
        if o.has(F_CLASS_CTOR) && nt.is_none() {
            return self.class_call_err(o);
        }
        // Copy the arguments above the live part of the stack.
        let at = self.sp;
        if at + args.len() + 64 > self.stack_len() {
            return self.range_err("Maximum call stack size exceeded");
        }
        unsafe {
            std::ptr::copy(args.as_ptr(), self.stack_ptr().add(at), args.len());
        }
        let this = match nt {
            Some(n) => self.make_this(o, n)?,
            None => this,
        };
        let r = self
            .push_frame(
                o,
                this,
                at,
                args.len(),
                0,
                ENTRY | cross | if nt.is_some() { CONS } else { 0 },
                nt.unwrap_or(Value::UNDEF),
            )
            .and_then(|_| {
                #[cfg(any(unix, windows))]
                return unsafe { self.run_top() };
                #[cfg(not(any(unix, windows)))]
                self.run(None)
            });
        self.sp = at;
        r
    }
    /// The error of a derived constructor that returns without an object.
    #[cold]
    fn no_this(&mut self, value: bool) -> Res<()> {
        if value {
            return self.type_err("Derived constructors may only return object or undefined");
        }
        self.ref_err("Must call super constructor in derived class before accessing 'this' or returning from derived constructor")
    }
    fn class_call_err(&mut self, o: Obj) -> Res {
        let n = o.closure().unwrap().code.name;
        let m = format!(
            "Class constructor {} cannot be invoked without 'new'",
            if n == PropKey::NONE { String::new() } else { self.key_name(n) }
        );
        self.type_err(&m)
    }
    pub(crate) fn make_this(&mut self, f: Obj, nt: Value) -> Res {
        if f.closure().unwrap().code.kind == FnKind::DerivedCtor {
            return Ok(Value::EMPTY);
        }
        let c = nt.as_obj();
        let p = match c.shape.find(a::prototype).filter(|x| x.1 & ACC == 0 && !c.has(F_EXOTIC | F_LAZY)) {
            Some((i, _)) if c.slots[i].is_obj() => c.slots[i].as_obj(),
            _ => self.proto_from_ctor(nt, P::Object)?,
        };
        let s = self.root_shape(Some(p));
        let mut o = self.alloc_obj(s, Class::Object, Internal::None);
        // As much as earlier ones needed.
        let n = f.closure().unwrap().code.room as usize;
        if n > 0 {
            o.slots.reserve_exact(n);
            self.heap.allocated += n * 8;
        }
        Ok(Value::obj(o))
    }
    fn call_other(&mut self, o: Obj, this: Value, args: &[Value], nt: Option<Value>) -> Res {
        match &o.int {
            Internal::Native(n) => {
                let f = n.f;
                self.nt = nt.unwrap_or(Value::UNDEF);
                self.callee = Value::obj(o);
                f(self, this, args)
            }
            Internal::Bound(b) => {
                let mut v = b.args.clone();
                v.extend_from_slice(args);
                let v = RVec::from(v);
                let t = Value::obj(b.target);
                let nt = nt.map(|n| if n == Value::obj(o) { t } else { n });
                self.invoke_fn(t, b.this, &v, nt)
            }
            Internal::Proxy(_) => crate::builtins::proxy::call(self, o, this, args, nt),
            _ => self.type_err("not a function"),
        }
    }

    // ---- generators ----
    /// Detaches the top frame into generator state.
    fn suspend(&mut self, gen: Obj) {
        let mut f = self.frames.pop().unwrap();
        f.gen = None;
        let (b, n) = (f.base as usize, f.code.nregs as usize);
        let g = gen.gen();
        g.regs.clear();
        g.regs.extend_from_slice(self.stack_slice(b, n));
        g.frame = Some(f);
        self.sp = b;
    }
    /// Resumes a suspended frame. mode: 0 next, 1 throw, 2 return.
    /// `self.signal` tells how it stopped.
    pub(crate) fn resume(&mut self, gen: Obj, mode: u8, v: Value) -> Res {
        self.check_native_stack()?;
        let g = gen.gen();
        if let Some(r) = g.frame.as_ref().map(|f| f.func.alen).filter(|r| *r != self.realm) {
            return self.in_realm(r, |vm| vm.resume(gen, mode, v));
        }
        let Some(mut f) = g.frame.take() else { return self.type_err("Generator is already running") };
        let at = self.sp;
        if self.frames.len() + 1 >= MAX_FRAMES || at + g.regs.len() + 64 > self.stack_len() {
            g.frame = Some(f);
            return self.range_err("Maximum call stack size exceeded");
        }
        unsafe {
            std::ptr::copy_nonoverlapping(g.regs.as_ptr(), self.stack_ptr().add(at), g.regs.len());
        }
        self.sp = at + g.regs.len();
        f.base = at as u32;
        f.flags = f.flags & CONS | ENTRY;
        f.gen = Some(gen);
        let mut exc = None;
        let i = f.code.ins[f.pc as usize - 1];
        let r = unsafe { self.stack_ptr().add(at) };
        unsafe {
            match i {
                I::Yield { d, m, .. } => {
                    if mode == 1 {
                        exc = Some(v);
                    } else {
                        *r.add(d as usize) = v;
                        *r.add(m as usize) = Value::bool(mode == 2);
                    }
                }
                I::YieldRaw { d, m, .. } => {
                    *r.add(d as usize) = v;
                    *r.add(m as usize) = Value::int(mode as i32);
                }
                I::Await { d, .. } => {
                    if mode == 1 {
                        exc = Some(v);
                    } else {
                        *r.add(d as usize) = v;
                    }
                }
                _ => {}
            }
        }
        self.frames.push(f);
        let r = self.run(exc);
        self.sp = at;
        r
    }

    /// Finds a handler in the frames of the current `run`; Err when none.
    fn unwind(&mut self, mut exc: Value, depth: usize) -> Res<()> {
        loop {
            let f = self.frames.last_mut().unwrap();
            let pc = f.pc.saturating_sub(1);
            if let Some(h) = f.code.handlers.iter().find(|h| h.start <= pc && pc < h.end).copied() {
                f.pc = h.target;
                let b = f.base as usize;
                self.sp = b + f.code.nregs as usize;
                let env = self.stack_slice(b, h.env as usize + 1)[h.env as usize];
                self.frames.last_mut().unwrap().env = if env.is_cell() { Some(env.as_cell()) } else { None };
                unsafe {
                    let r = self.stack_ptr().add(b);
                    *r.add(h.reg as usize) = exc;
                    if h.fin {
                        *r.add(h.reg as usize + 1) = Value::int(0);
                    }
                }
                return Ok(());
            }
            let f = self.frames.pop().unwrap();
            if self.frames.len() < depth {
                self.signal = Signal::Return;
                if exc.is_empty() {
                    exc = Value::UNDEF;
                }
                return Err(exc);
            }
            let p = self.frames.last().unwrap();
            self.sp = p.base as usize + p.code.nregs as usize;
            let _ = f;
        }
    }
    fn not_callable(&mut self, what: &str) -> Value {
        // Recover the callee text from the source.
        let f = self.frames.last().unwrap();
        let (src, p) = (f.code.src.clone(), f.pos() as usize);
        let t = src.text.as_bytes();
        let ok = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'.' | b'#');
        let (mut a, mut b) = (p.min(t.len()), p.min(t.len()));
        while a > 0 && ok(t[a - 1]) {
            a -= 1;
        }
        while b < t.len() && ok(t[b]) {
            b += 1;
        }
        let n = src.text.get(a..b).filter(|s| !s.is_empty()).unwrap_or("(intermediate value)").to_string();
        self.new_error(P::TypeError, &format!("{n} is not a {what}"))
    }

    /// Runs the top frame until it returns, throws or suspends.
    fn run(&mut self, pending: Option<Value>) -> Res {
        let depth = self.frames.len();
        let mut pending = pending;
        let mut fp: *mut Frame;
        let mut code: Gc<Code>;
        let mut ins: *const I;
        let mut r: *mut Value;
        let mut pc: usize;
        macro_rules! load {
            () => {
                #[allow(unused_unsafe)]
                unsafe {
                    fp = self.frames.last_mut().unwrap();
                    code = (*fp).code;
                    ins = code.run;
                    r = self.stack_ptr().add((*fp).base as usize);
                    pc = (*fp).pc as usize;
                }
            };
        }
        macro_rules! rg {
            ($i:expr) => {
                (*r.add($i as usize))
            };
        }
        load!();
        'frames: loop {
            let exc: Value = 'exec: {
                if let Some(e) = pending.take() {
                    break 'exec e;
                }
                macro_rules! sync {
                    () => {
                        (*fp).pc = pc as u32
                    };
                }
                macro_rules! tri {
                    ($e:expr) => {{
                        sync!();
                        match $e {
                            Ok(v) => v,
                            Err(e) => break 'exec e,
                        }
                    }};
                }
                macro_rules! jump {
                    ($t:expr) => {{
                        let t = $t as usize;
                        if t <= pc {
                            if self.heap.allocated > self.heap.threshold || self.gc_stress {
                                sync!();
                                let _ = self.safepoint();
                            }
                            if self.deadline.is_some() {
                                tri!(self.tick());
                            }
                            #[cfg(any(unix, windows))]
                            {
                                let c = code.m();
                                c.heat += 1;
                                if c.heat > 0 {
                                    self.heat_up(code, t, r);
                                    ins = code.run;
                                }
                            }
                        }
                        pc = t;
                    }};
                }
                macro_rules! jnext {
                    ($c:expr, $want:expr) => {{
                        if $c == $want {
                            let I::J { t } = *ins.add(pc) else { std::hint::unreachable_unchecked() };
                            jump!(t);
                        } else {
                            pc += 1;
                        }
                    }};
                }
                macro_rules! ic {
                    ($i:expr) => {
                        code.ics.as_ptr().add($i as usize) as *mut Ic
                    };
                }
                macro_rules! arith { ($d:expr, $a:expr, $b:expr, $int:ident, $f:tt, $c:expr) => {{ let (x, y) = ($a, $b);
                    if x.is_int() && y.is_int() { if let Some(z) = x.as_int().$int(y.as_int()) { rg!($d) = Value::int(z); } else { rg!($d) = Value::num(x.as_int() as f64 $f y.as_int() as f64); } }
                    else if x.is_num() && y.is_num() { rg!($d) = Value::double(x.as_num() $f y.as_num()); }
                    else { let v = tri!(if $c == b'+' { self.add(x, y) } else { self.arith($c, x, y) }); rg!($d) = v; } }}; }
                macro_rules! mul {
                    ($d:expr, $a:expr, $b:expr) => {{
                        let (x, y) = ($a, $b);
                        if x.is_int() && y.is_int() {
                            let z = x.as_int() as i64 * y.as_int() as i64;
                            rg!($d) = if z as i32 as i64 == z && z != 0 {
                                Value::int(z as i32)
                            } else {
                                Value::num(x.as_int() as f64 * y.as_int() as f64)
                            };
                        } else if x.is_num() && y.is_num() {
                            rg!($d) = Value::double(x.as_num() * y.as_num());
                        } else {
                            let v = tri!(self.arith(b'*', x, y));
                            rg!($d) = v;
                        }
                    }};
                }
                macro_rules! bits {
                    ($d:expr, $a:expr, $b:expr, $c:expr, |$x:ident, $y:ident| $e:expr) => {{
                        let (p, q) = ($a, $b);
                        if p.is_int() && q.is_int() {
                            let ($x, $y) = (p.as_int(), q.as_int());
                            rg!($d) = $e;
                        } else if p.is_num() && q.is_num() {
                            let ($x, $y) = (to_int32(p.as_num()), to_int32(q.as_num()));
                            rg!($d) = $e;
                        } else {
                            let v = tri!(self.arith($c, p, q));
                            rg!($d) = v;
                        }
                    }};
                }
                macro_rules! cmp { ($a:expr, $b:expr, $op:tt, $left:expr, $p:pat) => {{ let (x, y) = ($a, $b); if x.is_int() && y.is_int() { x.as_int() $op y.as_int() } else if x.is_num() && y.is_num() { x.as_num() $op y.as_num() } else { matches!(tri!(self.compare(x, y, $left)), Some($p)) } }}; }
                macro_rules! seq {
                    ($a:expr, $b:expr) => {{
                        let (x, y) = ($a, $b);
                        if x.is_int() && y.is_int() {
                            x == y
                        } else {
                            Vm::strict_eq(x, y)
                        }
                    }};
                }
                // Return `v` from the current frame.
                macro_rules! ret {
                    ($v:expr) => {{
                        let v = $v;
                        let (ret, fl) = ((*fp).ret, (*fp).flags);
                        self.frames.pop();
                        if fl & ENTRY != 0 {
                            self.signal = Signal::Return;
                            return Ok(v);
                        }
                        load!();
                        self.sp = (*fp).base as usize + code.nregs as usize;
                        rg!(ret) = v;
                    }};
                }
                macro_rules! call {
                    ($l:lifetime, $d:expr, $f:expr, $argc:expr) => {{
                        let fv = rg!($f);
                        sync!();
                        if self.heap.allocated > self.heap.threshold || self.gc_stress {
                            let _ = self.safepoint();
                        }
                        if let Some(o) = fv.to_obj() {
                            if let (Internal::Closure(_), true) = (&o.int, o.alen == self.realm) {
                                if o.has(F_CLASS_CTOR) {
                                    let e = self.class_call_err(o);
                                    tri!(e);
                                }
                                let at = (*fp).base as usize + $f as usize + 2;
                                tri!(self.push_frame(o, rg!($f + 1), at, $argc as usize, $d, 0, Value::UNDEF));
                                load!();
                                continue $l;
                            }
                            if let (Internal::Native(n), true) = (&o.int, o.alen == self.realm) {
                                let args = std::slice::from_raw_parts(r.add($f as usize + 2), $argc as usize);
                                self.nt = Value::UNDEF;
                                self.callee = fv;
                                let v = tri!((n.f)(self, rg!($f + 1), args));
                                rg!($d) = v;
                                continue $l;
                            }
                            if o.callable() {
                                let args = std::slice::from_raw_parts(r.add($f as usize + 2), $argc as usize);
                                let v = tri!(self.call(fv, rg!($f + 1), args));
                                rg!($d) = v;
                                continue $l;
                            }
                        }
                        break 'exec self.not_callable("function");
                    }};
                }
                unsafe {
                    'step: loop {
                        let mut i = *ins.add(pc);
                        pc += 1;
                        // Goes round again only for an instruction that stands in for another.
                        loop {
                            match i {
                                #[cfg(any(unix, windows))]
                                I::Watch => {
                                    self.watch(code, pc - 1, r);
                                    i = *code.ins.get_unchecked(pc - 1);
                                    continue;
                                }
                                #[cfg(any(unix, windows))]
                                I::Enter { k } => {
                                    sync!();
                                    let how = self.enter(code, k as usize, r, fp);
                                    let (at, from) = (how as u32 as usize, (how >> 36) as u32);
                                    match how >> 32 & 15 {
                                        jit::fast::RETURN => {
                                            let v = self.made;
                                            ret!(v);
                                            continue 'step;
                                        }
                                        jit::fast::THROW => {
                                            (*fp).pc = from + 1;
                                            break 'exec self.made;
                                        }
                                        _ => {}
                                    }
                                    i = *code.ins.get_unchecked(at);
                                    pc = at + 1;
                                    continue;
                                }
                                #[cfg(not(any(unix, windows)))]
                                I::Watch | I::Enter { .. } => {}
                                I::Nop | I::DefMethodFlags { .. } | I::EvalScope { .. } => {}
                                I::LoadK { d, k } => rg!(d) = *code.consts.get_unchecked(k as usize),
                                I::LoadI { d, i } => rg!(d) = Value::int(i),
                                I::LoadV { d, v } => rg!(d) = Value(Value::UNDEF.0 | v as u64),
                                I::Move { d, s } => rg!(d) = rg!(s),
                                I::LoadThis { d } => {
                                    let t = (*fp).this;
                                    rg!(d) = if code.arrow && code.kind == FnKind::Normal {
                                        if code.src.name.ends_with("\u{0}m") {
                                            Value::UNDEF
                                        } else {
                                            Value::obj(self.global)
                                        }
                                    } else if code.strict || t.is_obj() || t.is_empty() {
                                        t
                                    } else if t.is_nullish() {
                                        Value::obj(self.global)
                                    } else {
                                        Value::obj(tri!(self.to_object(t)))
                                    };
                                }
                                I::LoadFn { d } => rg!(d) = Value::obj((*fp).func),
                                I::GetEnv { d, up, i } => {
                                    let mut e = (*fp).env.unwrap_unchecked();
                                    for _ in 0..up {
                                        e = e.parent.unwrap_unchecked();
                                    }
                                    rg!(d) = *e.vals.get_unchecked(i as usize);
                                }
                                I::SetEnv { s, up, i } => {
                                    let mut e = (*fp).env.unwrap_unchecked();
                                    for _ in 0..up {
                                        e = e.parent.unwrap_unchecked();
                                    }
                                    *e.m().vals.get_unchecked_mut(i as usize) = rg!(s);
                                }
                                I::GetImport { d, up, i } => {
                                    let mut e = (*fp).env.unwrap();
                                    for _ in 0..up {
                                        e = e.parent.unwrap();
                                    }
                                    let v = e.vals[i as usize];
                                    rg!(d) = if v.is_cell() {
                                        let c = v.as_cell::<Env>();
                                        c.parent.unwrap().vals[c.vals[0].as_int() as usize]
                                    } else {
                                        v
                                    };
                                }
                                I::CkTdz { s, k } => {
                                    if rg!(s).is_empty() {
                                        sync!();
                                        let n = self.to_str_prim(code.consts[k as usize]).to_rust();
                                        break 'exec self.new_error(
                                            P::ReferenceError,
                                            &format!("Cannot access '{n}' before initialization"),
                                        );
                                    }
                                }
                                I::CkThis { s } => {
                                    if rg!(s).is_empty() {
                                        tri!(self.ref_err::<()>("Must call super constructor in derived class before accessing 'this' or returning from derived constructor"));
                                    }
                                }
                                I::PushEnv { n, empty } => {
                                    let e = self.heap.alloc(Env {
                                        parent: (*fp).env,
                                        vals: vec![if empty { Value::EMPTY } else { Value::UNDEF }; n as usize].into(),
                                    });
                                    (*fp).env = Some(e);
                                }
                                I::PopEnv { n } => {
                                    for _ in 0..n {
                                        (*fp).env = (*fp).env.unwrap().parent;
                                    }
                                }
                                I::CloneEnv => {
                                    let e = (*fp).env.unwrap();
                                    (*fp).env = Some(self.heap.alloc(Env { parent: e.parent, vals: e.vals.clone() }));
                                }
                                I::SaveEnv { d } => rg!(d) = (*fp).env.map_or(Value::UNDEF, Value::cell),
                                I::GetGlobal { d, ic, soft } => {
                                    let c = ic!(ic);
                                    if let Some(h) = (*c).holder {
                                        if h.shape.id == (*c).shape {
                                            let v = *h.slots.get_unchecked((*c).slot as usize);
                                            if !v.is_empty() {
                                                rg!(d) = v;
                                                continue 'step;
                                            }
                                        }
                                    }
                                    let v = tri!(self.global_lookup(code.ic_keys[ic as usize], soft, c));
                                    rg!(d) = v;
                                }
                                I::SetGlobal { s, ic } => {
                                    let c = ic!(ic);
                                    if let Some(h) = (*c).holder {
                                        if h.shape.id == (*c).shape && (*c).epoch == 1 {
                                            let p = h.m().slots.get_unchecked_mut((*c).slot as usize);
                                            if !p.is_empty() {
                                                *p = rg!(s);
                                                continue 'step;
                                            }
                                        }
                                    }
                                    tri!(self.set_global(code, ic as usize, rg!(s)));
                                }
                                I::SealGlobal { k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    let l = self.global_lex;
                                    if let Some((i, _)) = l.shape.find(key) {
                                        self.set_prop_flags(l, i, E | C);
                                    }
                                }
                                I::DeclGlobal { k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    tri!(self.decl_global(key, code.kind == FnKind::Eval));
                                }
                                I::FnGlobal { s, k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    tri!(self.fn_global(key, rg!(s), code.kind == FnKind::Eval));
                                }
                                I::CkGlobal { kind, k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    tri!(self.check_global(key, kind));
                                }
                                I::HasGlobal { d, k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    let g = self.global;
                                    let h = self.global_lex.shape.find(key).is_some() || tri!(self.has(g, key));
                                    rg!(d) = Value::bool(h);
                                }
                                I::WithGet { d, o, k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    let ob = rg!(o).as_obj();
                                    let mut v = Value::UNDEF;
                                    if tri!(self.has(ob, key)) {
                                        v = tri!(self.get(ob, key));
                                    } else if code.strict {
                                        tri!(self.not_defined(key));
                                    }
                                    rg!(d) = v;
                                }
                                I::WithSet { o, v, k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    let ob = rg!(o).as_obj();
                                    if !tri!(self.has(ob, key)) && code.strict {
                                        tri!(self.not_defined(key));
                                    }
                                    if !tri!(self.set(ob, key, rg!(v))) && code.strict {
                                        tri!(self.set_failed(ob, key));
                                    }
                                }
                                I::MapArg { a, i, x } => {
                                    let (mut o, i) = (rg!(a).as_obj(), i as usize);
                                    if i < o.elements.len() {
                                        let n = o.elements.len();
                                        o.flags |= F_EXOTIC;
                                        o.elements[i] = Value::EMPTY;
                                        if let Internal::None = o.int {
                                            o.int = Internal::Args(Box::new(((*fp).env.unwrap(), vec![u16::MAX; n])));
                                        }
                                        let Internal::Args(m) = &mut o.int else { unreachable!() };
                                        m.1[i] = x;
                                    }
                                }
                                I::EvalVarObj { d, up, i } => {
                                    let mut e = (*fp).env.unwrap();
                                    for _ in 0..up {
                                        e = e.parent.unwrap();
                                    }
                                    if !e.vals[i as usize].is_obj() {
                                        let o = self.new_obj_with(None, Class::Object, Internal::None);
                                        e.vals[i as usize] = Value::obj(o);
                                    }
                                    rg!(d) = e.vals[i as usize];
                                }
                                I::DelGlobal { d, k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    let v = if self.global_lex.shape.find(key).is_some() {
                                        false
                                    } else {
                                        let g = self.global;
                                        tri!(self.delete(g, key))
                                    };
                                    rg!(d) = Value::bool(v);
                                }
                                I::WithHas { d, o, k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    let ob = rg!(o).as_obj();
                                    let mut h = tri!(self.has(ob, key));
                                    if h {
                                        let u = self.sym.unscopables.key;
                                        if let Some(u) = tri!(self.get(ob, u)).to_obj() {
                                            h = !tri!(self.get(u, key)).truthy();
                                        }
                                    }
                                    rg!(d) = Value::bool(h);
                                }
                                I::WithHasEval { d, o, k } => {
                                    let key = self.key_of_str(code.consts[k as usize].as_str());
                                    rg!(d) = Value::bool(match rg!(o).to_obj() {
                                        Some(o) => self.own_raw(o, key).is_some(),
                                        None => false,
                                    });
                                }
                                I::GetField { d, o, ic } => {
                                    let v = rg!(o);
                                    let c = ic!(ic);
                                    if v.is_obj() {
                                        let ob = v.as_obj();
                                        if ob.shape.id == (*c).shape {
                                            match (*c).holder {
                                                None => {
                                                    rg!(d) = *ob.slots.get_unchecked((*c).slot as usize);
                                                    continue 'step;
                                                }
                                                Some(h) => {
                                                    if (*c).epoch == self.proto_epoch {
                                                        rg!(d) = *h.slots.get_unchecked((*c).slot as usize);
                                                        continue 'step;
                                                    }
                                                }
                                            }
                                        }
                                    } else if let (Some(s), true) = ((*c).next, v.is_str() || v.is_num()) {
                                        if (*c).epoch == self.proto_epoch && self.prim_proto(v).0.shape == s {
                                            rg!(d) =
                                                *(*c).holder.unwrap_unchecked().slots.get_unchecked((*c).slot as usize);
                                            continue 'step;
                                        }
                                    }
                                    let x = tri!(self.get_field_slow(v, *code.ic_keys.get_unchecked(ic as usize), c));
                                    rg!(d) = x;
                                }
                                I::GetLen { d, o } => {
                                    let v = rg!(o);
                                    rg!(d) = if v.is_str() {
                                        Value::int(v.as_str().len() as i32)
                                    } else if v.is_obj() && v.as_obj().class == Class::Array {
                                        Value::from(v.as_obj().alen)
                                    } else {
                                        tri!(self.get_v(v, a::length))
                                    };
                                }
                                I::SetField { o, v, ic } => {
                                    let t = rg!(o);
                                    let c = ic!(ic);
                                    if t.is_obj() {
                                        let ob = t.as_obj();
                                        if ob.shape.id == (*c).shape {
                                            match (*c).next {
                                                None => {
                                                    *ob.m().slots.get_unchecked_mut((*c).slot as usize) = rg!(v);
                                                    continue 'step;
                                                }
                                                Some(n) => {
                                                    if (*c).epoch == self.proto_epoch
                                                        && ob.flags & (F_EXT | F_IS_PROTO | F_EXOTIC | F_LAZY) == F_EXT
                                                    {
                                                        let m = ob.m();
                                                        if m.slots.len() == m.slots.capacity() {
                                                            let add = if m.slots.capacity() == 0 {
                                                                2
                                                            } else {
                                                                m.slots.capacity()
                                                            };
                                                            m.slots.reserve_exact(add);
                                                            self.heap.allocated += add * 8;
                                                        }
                                                        m.slots.push(rg!(v));
                                                        m.shape = n;
                                                        continue 'step;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    tri!(self.set_field_slow(
                                        t,
                                        *code.ic_keys.get_unchecked(ic as usize),
                                        rg!(v),
                                        code.strict,
                                        c
                                    ));
                                }
                                I::GetElem { d, o, k } => {
                                    let (ov, kv) = (rg!(o), rg!(k));
                                    if ov.is_obj() && kv.is_int() {
                                        if let Some(v) = ov.as_obj().elements.get(kv.as_int() as u32 as usize) {
                                            if !v.is_empty() {
                                                rg!(d) = *v;
                                                continue 'step;
                                            }
                                        }
                                    }
                                    let v = tri!(self.get_elem_slow(ov, kv));
                                    rg!(d) = v;
                                }
                                I::SetElem { o, k, v } => {
                                    let (ov, kv) = (rg!(o), rg!(k));
                                    if ov.is_obj() && kv.is_int() {
                                        let ob = ov.as_obj();
                                        if let Some(p) = ob.m().elements.get_mut(kv.as_int() as u32 as usize) {
                                            if !p.is_empty() && !ob.has(F_FROZEN_EL | F_EXOTIC) {
                                                *p = rg!(v);
                                                continue 'step;
                                            }
                                        }
                                    }
                                    tri!(self.set_elem_slow(ov, kv, rg!(v), code.strict));
                                }
                                I::DefField { o, v, ic } => {
                                    let ob = rg!(o).as_obj();
                                    let c = ic!(ic);
                                    if ob.shape.id == (*c).shape {
                                        if let Some(n) = (*c).next {
                                            let m = ob.m();
                                            if m.slots.capacity() == 0 {
                                                m.slots.reserve_exact(4);
                                                self.heap.allocated += 32;
                                            }
                                            m.slots.push(rg!(v));
                                            m.shape = n;
                                            continue 'step;
                                        }
                                    }
                                    tri!(self.def_field(code, ic as usize, ob, rg!(v)));
                                }
                                I::DefMethod { o, k, f } => {
                                    let I::DefMethodFlags { fl } = *ins.add(pc) else { unreachable!() };
                                    tri!(self.def_method(rg!(o), rg!(k), rg!(f), fl));
                                }
                                I::Add { d, a, b } => arith!(d, rg!(a), rg!(b), checked_add, +, b'+'),
                                I::Sub { d, a, b } => arith!(d, rg!(a), rg!(b), checked_sub, -, b'-'),
                                I::Mul { d, a, b } => mul!(d, rg!(a), rg!(b)),
                                I::Div { d, a, b } => {
                                    let (x, y) = (rg!(a), rg!(b));
                                    if x.is_num() && y.is_num() {
                                        rg!(d) = Value::num(x.as_num() / y.as_num());
                                    } else {
                                        let v = tri!(self.arith(b'/', x, y));
                                        rg!(d) = v;
                                    }
                                }
                                I::Mod { d, a, b } => {
                                    let (x, y) = (rg!(a), rg!(b));
                                    if x.is_int() && y.is_int() && x.as_int() >= 0 && y.as_int() > 0 {
                                        rg!(d) = Value::int(x.as_int() % y.as_int());
                                    } else {
                                        let v = tri!(self.arith(b'%', x, y));
                                        rg!(d) = v;
                                    }
                                }
                                I::Exp { d, a, b } => {
                                    let v = tri!(self.arith(b'p', rg!(a), rg!(b)));
                                    rg!(d) = v;
                                }
                                I::BAnd { d, a, b } => bits!(d, rg!(a), rg!(b), b'&', |x, y| Value::int(x & y)),
                                I::BOr { d, a, b } => bits!(d, rg!(a), rg!(b), b'|', |x, y| Value::int(x | y)),
                                I::BXor { d, a, b } => bits!(d, rg!(a), rg!(b), b'^', |x, y| Value::int(x ^ y)),
                                I::Shl { d, a, b } => {
                                    bits!(d, rg!(a), rg!(b), b'l', |x, y| Value::int(x.wrapping_shl(y as u32)))
                                }
                                I::Shr { d, a, b } => {
                                    bits!(d, rg!(a), rg!(b), b'r', |x, y| Value::int(x.wrapping_shr(y as u32)))
                                }
                                I::UShr { d, a, b } => {
                                    bits!(d, rg!(a), rg!(b), b'u', |x, y| Value::from(
                                        (x as u32).wrapping_shr(y as u32)
                                    ))
                                }
                                I::Eq { d, a, b } => {
                                    let v = tri!(self.loose_eq(rg!(a), rg!(b)));
                                    rg!(d) = Value::bool(v);
                                }
                                I::Ne { d, a, b } => {
                                    let v = tri!(self.loose_eq(rg!(a), rg!(b)));
                                    rg!(d) = Value::bool(!v);
                                }
                                I::SEq { d, a, b } => rg!(d) = Value::bool(seq!(rg!(a), rg!(b))),
                                I::SNe { d, a, b } => rg!(d) = Value::bool(!seq!(rg!(a), rg!(b))),
                                I::Lt { d, a, b } => {
                                    rg!(d) = Value::bool(cmp!(rg!(a), rg!(b), <, true, Ordering::Less))
                                }
                                I::Le { d, a, b } => {
                                    rg!(d) =
                                        Value::bool(cmp!(rg!(a), rg!(b), <=, true, Ordering::Less | Ordering::Equal))
                                }
                                I::Gt { d, a, b } => {
                                    rg!(d) = Value::bool(cmp!(rg!(a), rg!(b), >, true, Ordering::Greater))
                                }
                                I::Ge { d, a, b } => {
                                    rg!(d) =
                                        Value::bool(cmp!(rg!(a), rg!(b), >=, true, Ordering::Greater | Ordering::Equal))
                                }
                                I::InstanceOf { d, a, b } => {
                                    let v = tri!(self.instance_of(rg!(a), rg!(b)));
                                    rg!(d) = Value::bool(v);
                                }
                                I::In { d, a, b } => {
                                    let Some(o) = rg!(b).to_obj() else {
                                        sync!();
                                        let m = format!(
                                            "Cannot use 'in' operator to search for '{}' in {}",
                                            self.inspect(rg!(a)),
                                            self.inspect(rg!(b))
                                        );
                                        tri!(self.type_err::<()>(&m));
                                        continue 'step;
                                    };
                                    let k = tri!(self.to_key(rg!(a)));
                                    let v = tri!(self.has(o, k));
                                    rg!(d) = Value::bool(v);
                                }
                                I::AddI { d, a, i } => arith!(d, rg!(a), Value::int(i as i32), checked_add, +, b'+'),
                                I::SubI { d, a, i } => arith!(d, rg!(a), Value::int(i as i32), checked_sub, -, b'-'),
                                I::MulI { d, a, i } => mul!(d, rg!(a), Value::int(i as i32)),
                                I::AndI { d, a, i } => {
                                    bits!(d, rg!(a), Value::int(i as i32), b'&', |x, y| Value::int(x & y))
                                }
                                I::OrI { d, a, i } => {
                                    bits!(d, rg!(a), Value::int(i as i32), b'|', |x, y| Value::int(x | y))
                                }
                                I::ShlI { d, a, i } => bits!(d, rg!(a), Value::int(i as i32), b'l', |x, y| Value::int(
                                    x.wrapping_shl(y as u32)
                                )),
                                I::ShrI { d, a, i } => bits!(d, rg!(a), Value::int(i as i32), b'r', |x, y| Value::int(
                                    x.wrapping_shr(y as u32)
                                )),
                                I::UShrI { d, a, i } => {
                                    bits!(d, rg!(a), Value::int(i as i32), b'u', |x, y| Value::from(
                                        (x as u32).wrapping_shr(y as u32)
                                    ))
                                }
                                I::Neg { d, a } => {
                                    let v = rg!(a);
                                    rg!(d) = if v.is_int() && v.as_int() != 0 && v.as_int() != i32::MIN {
                                        Value::int(-v.as_int())
                                    } else {
                                        let n = tri!(self.to_numeric(v));
                                        if n.is_big() {
                                            let b = -&*n.as_big();
                                            self.new_big(b)
                                        } else {
                                            Value::num(-n.as_num())
                                        }
                                    };
                                }
                                I::Plus { d, a } => {
                                    let v = rg!(a);
                                    if !v.is_num() {
                                        let n = tri!(self.to_num(v));
                                        rg!(d) = Value::num(n);
                                    } else {
                                        rg!(d) = v;
                                    }
                                }
                                I::BNot { d, a } => {
                                    let n = tri!(self.to_numeric(rg!(a)));
                                    rg!(d) = if n.is_big() {
                                        let b = !&*n.as_big();
                                        self.new_big(b)
                                    } else {
                                        Value::int(!to_int32(n.as_num()))
                                    };
                                }
                                I::Not { d, a } => rg!(d) = Value::bool(!rg!(a).truthy()),
                                I::Typeof { d, a } => rg!(d) = Value::str(self.atom_str(self.type_of(rg!(a)))),
                                I::ToNumeric { d, a } => {
                                    let v = rg!(a);
                                    rg!(d) = if v.is_num() { v } else { tri!(self.to_numeric(v)) };
                                }
                                I::Inc { d, a } => {
                                    let v = rg!(a);
                                    if v.is_int() && v.as_int() != i32::MAX {
                                        rg!(d) = Value::int(v.as_int() + 1);
                                    } else {
                                        let n = tri!(self.to_numeric(v));
                                        rg!(d) = if n.is_big() {
                                            let b = &*n.as_big() + 1;
                                            self.new_big(b)
                                        } else {
                                            Value::num(n.as_num() + 1.0)
                                        };
                                    }
                                }
                                I::Dec { d, a } => {
                                    let v = rg!(a);
                                    if v.is_int() && v.as_int() != i32::MIN {
                                        rg!(d) = Value::int(v.as_int() - 1);
                                    } else {
                                        let n = tri!(self.to_numeric(v));
                                        rg!(d) = if n.is_big() {
                                            let b = &*n.as_big() - 1;
                                            self.new_big(b)
                                        } else {
                                            Value::num(n.as_num() - 1.0)
                                        };
                                    }
                                }
                                I::ToStr { d, a } => {
                                    let v = tri!(self.to_str(rg!(a)));
                                    rg!(d) = Value::str(v);
                                }
                                I::ToKey { d, a } => {
                                    let v = rg!(a);
                                    rg!(d) = if v.is_int() || v.is_str() || v.is_sym() {
                                        v
                                    } else {
                                        let k = tri!(self.to_key(v));
                                        self.key_value(k)
                                    };
                                }
                                I::CkObj { s } => {
                                    if rg!(s).is_nullish() {
                                        let m = format!(
                                            "Cannot destructure '{}' as it is {}.",
                                            self.inspect(rg!(s)),
                                            if rg!(s).is_null() { "null" } else { "undefined" }
                                        );
                                        tri!(self.type_err::<()>(&m));
                                    }
                                }
                                I::J { t } => jump!(t),
                                I::JT { s, t } => {
                                    if rg!(s).truthy() {
                                        jump!(t)
                                    }
                                }
                                I::JF { s, t } => {
                                    if !rg!(s).truthy() {
                                        jump!(t)
                                    }
                                }
                                I::JNullish { s, t } => {
                                    if rg!(s).is_nullish() {
                                        pc = t as usize
                                    }
                                }
                                I::JNotNullish { s, t } => {
                                    if !rg!(s).is_nullish() {
                                        pc = t as usize
                                    }
                                }
                                I::JUndef { s, t } => {
                                    if rg!(s).is_undef() {
                                        pc = t as usize
                                    }
                                }
                                I::JNotUndef { s, t } => {
                                    if !rg!(s).is_undef() {
                                        pc = t as usize
                                    }
                                }
                                I::IfLt { a, b, want } => jnext!(cmp!(rg!(a), rg!(b), <, true, Ordering::Less), want),
                                I::IfLe { a, b, want } => {
                                    jnext!(cmp!(rg!(a), rg!(b), <=, true, Ordering::Less | Ordering::Equal), want)
                                }
                                I::IfGt { a, b, want } => {
                                    jnext!(cmp!(rg!(a), rg!(b), >, true, Ordering::Greater), want)
                                }
                                I::IfGe { a, b, want } => {
                                    jnext!(cmp!(rg!(a), rg!(b), >=, true, Ordering::Greater | Ordering::Equal), want)
                                }
                                I::IfSEq { a, b, want } => jnext!(seq!(rg!(a), rg!(b)), want),
                                I::IfLtI { a, i, want } => {
                                    jnext!(cmp!(rg!(a), Value::int(i as i32), <, true, Ordering::Less), want)
                                }
                                I::IfGtI { a, i, want } => {
                                    jnext!(cmp!(rg!(a), Value::int(i as i32), >, true, Ordering::Greater), want)
                                }
                                I::IfLeI { a, i, want } => jnext!(
                                    cmp!(rg!(a), Value::int(i as i32), <=, true, Ordering::Less | Ordering::Equal),
                                    want
                                ),
                                I::IfGeI { a, i, want } => jnext!(
                                    cmp!(rg!(a), Value::int(i as i32), >=, true, Ordering::Greater | Ordering::Equal),
                                    want
                                ),
                                I::IfSEqI { a, i, want } => jnext!(seq!(rg!(a), Value::int(i as i32)), want),
                                I::Call { d, f, n } => call!('step, d, f, n),
                                I::EvalSpread { d, f }
                                    if rg!(f).to_obj().is_some_and(|o| Some(o) == self.intr.eval) =>
                                {
                                    let x = rg!(f + 2).as_obj().elements.first().copied().unwrap_or(Value::UNDEF);
                                    let I::EvalScope { k } = *ins.add(pc) else { unreachable!() };
                                    let v = tri!(self.direct_eval(x, code, k as usize));
                                    rg!(d) = v;
                                }
                                I::New { d, f, n } => {
                                    let fv = rg!(f);
                                    sync!();
                                    if self.heap.allocated > self.heap.threshold || self.gc_stress {
                                        let _ = self.safepoint();
                                    }
                                    if !self.is_ctor(fv) {
                                        break 'exec self.not_callable("constructor");
                                    }
                                    let o = fv.as_obj();
                                    if let (Internal::Closure(_), true) = (&o.int, o.alen == self.realm) {
                                        let this = tri!(self.make_this(o, fv));
                                        let at = (*fp).base as usize + f as usize + 2;
                                        tri!(self.push_frame(o, this, at, n as usize, d, CONS, fv));
                                        load!();
                                        continue 'step;
                                    }
                                    let args = std::slice::from_raw_parts(r.add(f as usize + 2), n as usize);
                                    let v = tri!(self.construct(fv, args, None));
                                    rg!(d) = v;
                                }
                                I::CallEval { d, f, n } => {
                                    if rg!(f).to_obj().is_some_and(|o| Some(o) == self.intr.eval) {
                                        let x = if n > 0 { rg!(f + 2) } else { Value::UNDEF };
                                        let I::EvalScope { k } = *ins.add(pc) else { unreachable!() };
                                        let v = tri!(self.direct_eval(x, code, k as usize));
                                        rg!(d) = v;
                                    } else {
                                        call!('step, d, f, n)
                                    }
                                }
                                I::AddUsing { ds, v, hint } => {
                                    tri!(self.add_using(rg!(ds).as_obj(), rg!(v), hint));
                                }
                                I::Dispose { ds, reg, t } => {
                                    sync!();
                                    let v = std::slice::from_raw_parts_mut(r.add(t as usize), 3);
                                    let c = std::slice::from_raw_parts_mut(r.add(reg as usize), 2);
                                    self.dispose(rg!(ds).as_obj(), c, v);
                                }
                                I::Suppress { reg, s } => {
                                    let c = std::slice::from_raw_parts_mut(r.add(reg as usize), 2);
                                    self.suppress(c, rg!(s));
                                }
                                I::TailCall { d, f, n } => {
                                    let fv = rg!(f);
                                    if let (Some(o), I::EvalScope { k }) = (fv.to_obj(), *ins.add(pc)) {
                                        if Some(o) == self.intr.eval {
                                            let x = if n > 0 { rg!(f + 2) } else { Value::UNDEF };
                                            let v = tri!(self.direct_eval(x, code, k as usize));
                                            rg!(d) = v;
                                            continue 'step;
                                        }
                                    }
                                    if let Some(o) = fv.to_obj() {
                                        if let (Internal::Closure(c), true) = (&o.int, o.alen == self.realm) {
                                            let base = (*fp).base as usize;
                                            if (*fp).flags & CONS == 0
                                                && !o.has(F_CLASS_CTOR)
                                                && base + n as usize + c.code.nregs as usize + 64 <= self.stack_len()
                                            {
                                                sync!();
                                                if self.heap.allocated > self.heap.threshold || self.gc_stress {
                                                    let _ = self.safepoint();
                                                }
                                                if self.deadline.is_some() {
                                                    tri!(self.tick());
                                                }
                                                let this = rg!(f + 1);
                                                let (ret, fl) = ((*fp).ret, (*fp).flags);
                                                std::ptr::copy(r.add(f as usize + 2), r, n as usize);
                                                self.frames.pop();
                                                self.push_frame(o, this, base, n as usize, ret, fl, Value::UNDEF)?;
                                                load!();
                                                continue 'step;
                                            }
                                        }
                                    }
                                    call!('step, d, f, n)
                                }
                                I::Ret { s } => {
                                    let v = rg!(s);
                                    let v = if (*fp).flags & CONS != 0 && !v.is_obj() { (*fp).this } else { v };
                                    ret!(v)
                                }
                                I::RetUndef => {
                                    let v = if (*fp).flags & CONS != 0 { (*fp).this } else { Value::UNDEF };
                                    ret!(v)
                                }
                                I::RetCtor { s, this } => {
                                    let v = rg!(s);
                                    if v.is_obj() {
                                        ret!(v)
                                    } else {
                                        if !v.is_undef() || rg!(this).is_empty() {
                                            let cross = (*fp).flags & CROSS != 0;
                                            let r = if cross { self.outer } else { self.realm };
                                            sync!();
                                            if let Err(e) = self.in_realm(r, |vm| vm.no_this(!v.is_undef())) {
                                                // The handlers of this function do not see it.
                                                let entry = (*fp).flags & ENTRY != 0;
                                                self.frames.pop();
                                                if entry {
                                                    self.signal = Signal::Return;
                                                    return Err(e);
                                                }
                                                break 'exec e;
                                            }
                                        }
                                        let v = rg!(this);
                                        ret!(v)
                                    }
                                }
                                I::NewObj { d } => rg!(d) = Value::obj(self.new_object()),
                                I::NewArr { d, n } => {
                                    let a = self.new_array(Vec::with_capacity(n.min(4096) as usize));
                                    rg!(d) = Value::obj(a);
                                }
                                I::ArrPush { a, v } => {
                                    let mut o = rg!(a).as_obj();
                                    let c = o.elements.capacity();
                                    o.elements.push(rg!(v));
                                    let g = o.elements.capacity() - c;
                                    o.alen += 1;
                                    self.heap.allocated += g * 8;
                                }
                                I::Template { .. } => {}
                                I::Closure { d, i } => {
                                    let c = code.children[i as usize];
                                    let env = (*fp).env;
                                    let o = self.closure_from(c, env);
                                    rg!(d) = Value::obj(o);
                                }
                                I::GetIter { it, s, is_async } => {
                                    let v = rg!(s);
                                    rg!(it + 2) = Value::FALSE;
                                    if !is_async && self.plain_array(v) {
                                        rg!(it) = v;
                                        rg!(it + 1) = Value::int(0);
                                    } else {
                                        rg!(it + 2) = Value::TRUE;
                                        let (a, b) = if is_async {
                                            tri!(self.get_async_iter(v))
                                        } else {
                                            sync!();
                                            let f = tri!(self.get_v(v, self.sym.iterator.key));
                                            if !self.is_callable(f) {
                                                let e = self.not_callable("function");
                                                let _ = e;
                                                let t = self.not_iterable(v);
                                                break 'exec t;
                                            }
                                            tri!(self.iter_from(v, f))
                                        };
                                        rg!(it) = a;
                                        // An integer here would stand for the index into an array.
                                        rg!(it + 1) = if b.is_int() { Value::UNDEF } else { b };
                                        rg!(it + 2) = Value::FALSE;
                                    }
                                }
                                I::IterNext { d, it } => {
                                    if rg!(it + 2) == Value::TRUE {
                                        rg!(d) = Value::UNDEF;
                                        jnext!(true, true);
                                        continue 'step;
                                    }
                                    let nx = rg!(it + 1);
                                    if nx.is_int() {
                                        let (o, i) = (rg!(it).as_obj(), nx.as_int());
                                        if (i as u32) < o.alen {
                                            rg!(it + 1) = Value::int(i + 1);
                                            let v = match o.elements.get(i as usize) {
                                                Some(v) if !v.is_empty() => *v,
                                                _ => tri!(self.get(o, PropKey::index(i as u32))),
                                            };
                                            rg!(d) = v;
                                            pc += 1;
                                        } else {
                                            rg!(it + 2) = Value::TRUE;
                                            rg!(d) = Value::UNDEF;
                                            jnext!(true, true);
                                        }
                                        continue 'step;
                                    }
                                    rg!(it + 2) = Value::TRUE;
                                    match tri!(self.iter_step((rg!(it), nx))) {
                                        Some(v) => {
                                            rg!(it + 2) = Value::FALSE;
                                            rg!(d) = v;
                                            pc += 1;
                                        }
                                        None => {
                                            rg!(d) = Value::UNDEF;
                                            jnext!(true, true);
                                        }
                                    }
                                }
                                I::IterClose { it, silent } => {
                                    if rg!(it + 2) == Value::TRUE {
                                        continue 'step;
                                    }
                                    rg!(it + 2) = Value::TRUE;
                                    if rg!(it + 1).is_int() {
                                        continue 'step;
                                    }
                                    if silent {
                                        self.iter_close_err(rg!(it), Value::UNDEF);
                                    } else {
                                        tri!(self.iter_close(rg!(it)));
                                    }
                                }
                                I::IterCall { d, it } => {
                                    rg!(it + 2) = Value::TRUE;
                                    let v = tri!(self.call(rg!(it + 1), rg!(it), &[]));
                                    rg!(d) = v;
                                }
                                I::IterUnwrap { d, s, it } => {
                                    let v = rg!(s);
                                    let Some(o) = v.to_obj() else {
                                        let m = format!("Iterator result {} is not an object", self.inspect(v));
                                        tri!(self.type_err::<()>(&m));
                                        continue 'step;
                                    };
                                    if tri!(self.get(o, a::done)).truthy() {
                                        let x = tri!(self.get(o, a::value));
                                        rg!(d) = x;
                                        jnext!(true, true);
                                    } else {
                                        if it != 0xFFFF {
                                            rg!(it + 2) = Value::FALSE;
                                        }
                                        if it != 0xFFFF || code.is_async {
                                            let x = tri!(self.get(o, a::value));
                                            rg!(d) = x;
                                        } else {
                                            rg!(d) = v;
                                        }
                                        pc += 1;
                                    }
                                }
                                I::IterReturn { d, it } => {
                                    if rg!(it + 2) == Value::TRUE {
                                        rg!(d) = Value::UNDEF;
                                        continue 'step;
                                    }
                                    rg!(it + 2) = Value::TRUE;
                                    let f = tri!(self.get_method(rg!(it), a::return_));
                                    let v = if f.is_undef() {
                                        f
                                    } else {
                                        let v = tri!(self.call(f, rg!(it), &[]));
                                        if v.is_undef() {
                                            Value::NULL
                                        } else {
                                            v
                                        }
                                    };
                                    rg!(d) = v;
                                }
                                I::IterCkObj { s } => {
                                    if !rg!(s).is_obj() {
                                        tri!(self.type_err::<()>("iterator.return() returned a non-object value"));
                                    }
                                }
                                I::ForInNext { d, it } => match tri!(self.next_key(rg!(it).as_obj())) {
                                    Some(k) => {
                                        rg!(d) = k;
                                        pc += 1;
                                    }
                                    None => jnext!(true, true),
                                },
                                I::GenStart => {
                                    sync!();
                                    let f = (*fp).func;
                                    let is_async = code.is_async && code.kind != FnKind::Module;
                                    let pr = if code.kind == FnKind::Module {
                                        Value::UNDEF
                                    } else {
                                        tri!(self.get(f, a::prototype))
                                    };
                                    let pr = pr.to_obj().unwrap_or(
                                        self.protos[if is_async { P::AsyncGenerator } else { P::Generator } as usize],
                                    );
                                    let g = self.new_obj_with(
                                        Some(pr),
                                        if is_async { Class::AsyncGenerator } else { Class::Generator },
                                        Internal::Gen(Box::new(GenData {
                                            state: 0,
                                            regs: vec![],
                                            frame: None,
                                            queue: vec![],
                                            promise: Value::UNDEF,
                                        })),
                                    );
                                    let (ret, fl) = ((*fp).ret, (*fp).flags);
                                    (*fp).flags &= CONS;
                                    self.suspend(g);
                                    if fl & ENTRY != 0 {
                                        self.signal = Signal::Return;
                                        return Ok(Value::obj(g));
                                    }
                                    load!();
                                    self.sp = (*fp).base as usize + code.nregs as usize;
                                    rg!(ret) = Value::obj(g);
                                }
                                I::AsyncStart => {
                                    sync!();
                                    let p = crate::builtins::promise::new_promise(self);
                                    let g = self.new_obj_with(
                                        None,
                                        Class::Generator,
                                        Internal::Gen(Box::new(GenData {
                                            state: 0,
                                            regs: vec![],
                                            frame: None,
                                            queue: vec![],
                                            promise: Value::obj(p),
                                        })),
                                    );
                                    let (ret, fl) = ((*fp).ret, (*fp).flags);
                                    self.suspend(g);
                                    self.async_step(g, 0, Value::UNDEF);
                                    if fl & ENTRY != 0 {
                                        self.signal = Signal::Return;
                                        return Ok(Value::obj(p));
                                    }
                                    load!();
                                    self.sp = (*fp).base as usize + code.nregs as usize;
                                    rg!(ret) = Value::obj(p);
                                }
                                I::Yield { s, .. } | I::YieldRaw { s, .. } | I::Await { s, .. } => {
                                    let v = rg!(s);
                                    sync!();
                                    let g = (*fp).gen.expect("suspension outside a generator");
                                    self.suspend(g);
                                    self.signal = match i {
                                        I::Yield { .. } => Signal::Yield,
                                        I::YieldRaw { .. } => Signal::YieldRaw,
                                        _ => Signal::Await,
                                    };
                                    return Ok(v);
                                }
                                I::YieldStar { d, m, it } => {
                                    let (v, itv) = (rg!(d), rg!(it));
                                    let mode = rg!(m).as_int();
                                    let x = match mode {
                                        0 => {
                                            if rg!(it + 1).is_int() {
                                                let o = itv.as_obj();
                                                let f = Value::obj(self.intr.array_values.unwrap());
                                                let (a, b) = tri!(self.iter_from(Value::obj(o), f));
                                                rg!(it) = a;
                                                rg!(it + 1) = b;
                                            }
                                            tri!(self.call(rg!(it + 1), rg!(it), &[v]))
                                        }
                                        1 => {
                                            let f = tri!(self.get_method(itv, a::throw));
                                            if f.is_undef() {
                                                let r = tri!(self.get_method(itv, a::return_));
                                                if !r.is_undef() {
                                                    tri!(self.call(r, itv, &[]));
                                                }
                                                tri!(self.type_err("The iterator does not provide a 'throw' method"))
                                            } else {
                                                tri!(self.call(f, itv, &[v]))
                                            }
                                        }
                                        _ => {
                                            let f = tri!(self.get_method(itv, a::return_));
                                            if f.is_undef() {
                                                jnext!(true, true);
                                                continue 'step;
                                            }
                                            tri!(self.call(f, itv, &[v]))
                                        }
                                    };
                                    rg!(d) = x;
                                    pc += 1;
                                }
                                I::ImportCall { phase, d, s, o } => {
                                    sync!();
                                    let n = code.src.referrer().to_string();
                                    let v = crate::module::import_call(self, rg!(s), rg!(o), &n, phase);
                                    rg!(d) = v;
                                }
                                I::ImportMeta { d } => {
                                    let v = crate::module::import_meta(self, &code.src.name);
                                    rg!(d) = v;
                                }
                                i => tri!(self.misc(i, r, fp)),
                            }
                            break;
                        }
                    }
                }
            };
            self.unwind(exc, depth)?;
            load!();
            continue 'frames;
        }
    }

    /// Instructions that are not worth more care than this, both for the
    /// loop above and for compiled code.
    pub(crate) unsafe fn misc(&mut self, i: I, r: *mut Value, fp: *mut Frame) -> Res<()> {
        let code = (*fp).code;
        macro_rules! rg {
            ($i:expr) => {
                (*r.add($i as usize))
            };
        }
        macro_rules! tri {
            ($e:expr) => {
                $e?
            };
        }
        match i {
            I::LoadNt { d } => rg!(d) = (*fp).nt,
            I::CkSuper { s } => {
                if !rg!(s).is_empty() {
                    tri!(self.ref_err::<()>("Super constructor may only be called once"));
                }
            }
            I::InitGlobal { s, k } => {
                let key = self.key_of_str(code.consts[k as usize].as_str());
                tri!(self.init_global(key, rg!(s), code));
            }
            I::DelElem { d, o, k } => {
                let ob = tri!(self.to_object(rg!(o)));
                let key = tri!(self.to_key(rg!(k)));
                let ok = if code.strict {
                    tri!(self.delete_throw(ob, key));
                    true
                } else {
                    tri!(self.delete(ob, key))
                };
                rg!(d) = Value::bool(ok);
            }
            I::GetSuper { d, k, f } => {
                let v = tri!(self.super_base(rg!(f), rg!(k)));
                let this = tri!(self.current_this(rg!(f - 1)));
                let x = match v.0 {
                    Some(b) => tri!(self.get_recv(b, v.1, this)),
                    None => {
                        let m = format!("Cannot read properties of null (reading '{}')", self.key_name(v.1));
                        tri!(self.type_err(&m))
                    }
                };
                rg!(d) = x;
            }
            I::SetSuper { v, k, f } => {
                let b = tri!(self.super_base(rg!(f), rg!(k)));
                let this = rg!(f - 1);
                let Some(o) = b.0 else {
                    tri!(self.type_err::<()>("Cannot set properties of null"));
                    return Ok(());
                };
                if !tri!(self.set_recv(o, b.1, rg!(v), this)) && code.strict {
                    let m = format!("Cannot assign to read only property '{}' of object", self.key_name(b.1));
                    tri!(self.type_err::<()>(&m));
                }
            }
            I::GetPriv { d, o, k } => {
                let v = tri!(self.get_priv(rg!(o), rg!(k)));
                rg!(d) = v;
            }
            I::SetPriv { o, k, v } => tri!(self.set_priv(rg!(o), rg!(k), rg!(v))),
            I::HasPriv { d, o, k } => {
                let Some(ob) = rg!(o).to_obj() else {
                    tri!(self.type_err::<()>("Cannot use 'in' operator to search for a private field in a non-object"));
                    return Ok(());
                };
                rg!(d) = Value::bool(ob.shape.find(rg!(k).as_sym().key).is_some());
            }
            I::DefElem { o, k, v } => {
                let key = tri!(self.to_key(rg!(k)));
                tri!(self.create_data_throw(rg!(o).as_obj(), key, rg!(v)));
            }
            I::SetFnName { f, k, .. } => {
                if let Some(o) = rg!(f).to_obj() {
                    let key = tri!(self.to_key(rg!(k)));
                    let n = self.fn_name_value(key, "");
                    if o.has(F_LAZY) {
                        self.materialize(o);
                    }
                    self.define(o, a::name, n, C);
                }
            }
            I::SetProto { o, v } => {
                let p = rg!(v);
                if p.is_obj() || p.is_null() {
                    self.set_proto_raw(rg!(o).as_obj(), p.to_obj());
                }
            }
            I::CallSpread { d, f } | I::EvalSpread { d, f } => {
                let args = RVec::from(rg!(f + 2).as_obj().elements.clone());
                if !self.is_callable(rg!(f)) {
                    return Err(self.not_callable("function"));
                }
                let v = tri!(self.call(rg!(f), rg!(f + 1), &args));
                rg!(d) = v;
            }
            I::NewSpread { d, f } => {
                let args = RVec::from(rg!(f + 2).as_obj().elements.clone());

                if !self.is_ctor(rg!(f)) {
                    return Err(self.not_callable("constructor"));
                }
                let v = tri!(self.construct(rg!(f), &args, None));
                rg!(d) = v;
            }
            I::SuperCall { d, f, n } => {
                let args = std::slice::from_raw_parts(r.add(f as usize + 2), n as usize);
                let v = tri!(self.super_call(rg!(f), rg!(f + 1), args));
                rg!(d) = v;
            }
            I::SuperSpread { d, f } => {
                let args = RVec::from(rg!(f + 2).as_obj().elements.clone());
                let v = tri!(self.super_call(rg!(f), rg!(f + 1), &args));
                rg!(d) = v;
            }
            I::DefaultSuper { d } => {
                let args = RVec::from((*fp).args.clone());
                let f = Value::obj((*fp).func);
                let v = tri!(self.super_call(f, (*fp).nt, &args));
                tri!(self.init_fields(v, f));
                rg!(d) = v;
            }
            I::ArrHole { a } => {
                let mut o = rg!(a).as_obj();
                o.elements.push(Value::EMPTY);
                o.alen += 1;
            }
            I::ArrSpread { a, v } => {
                let mut o = rg!(a).as_obj();
                tri!(self.for_each_iter(rg!(v), |vm, x| {
                    let c = o.elements.capacity();
                    o.elements.push(x);
                    o.alen += 1;
                    vm.heap.allocated += (o.elements.capacity() - c) * 8;
                    Ok(())
                }));
            }
            I::Regex { d, k } => {
                let (s, f) = (code.consts[k as usize].as_str(), code.consts[k as usize + 1].as_str());
                let v = tri!(crate::builtins::regexp::create(self, s, f));
                rg!(d) = v;
            }
            I::Class { d, p, i } => {
                let c = code.children[i as usize];
                let env = (*fp).env;
                let pv = if p == 0xFFFF { None } else { Some(rg!(p)) };
                let (c, p) = tri!(self.make_class(c, env, pv));
                rg!(d) = Value::obj(c);
                rg!(d + 1) = Value::obj(p);
            }
            I::NewPriv { d, k } => {
                let s = code.consts[k as usize].as_str();
                let s = self.atoms.symbol(&mut self.heap, Some(s), true);
                rg!(d) = Value::sym(s);
            }
            I::AddField { c, k, kind } => {
                self.add_field(rg!(c).as_obj(), rg!(k), rg!(k + 1), kind);
            }
            I::Decorated { s } => {
                let v = decorators::start(self);
                (rg!(s), rg!(s + 1), rg!(s + 2)) = (v[0], v[1], v[2]);
            }
            I::Decorate { s, k, kind } => {
                let v = decorators::add(self, rg!(s), kind, rg!(k), rg!(k + 1), rg!(k + 2));
                (rg!(k + 1), rg!(k + 2)) = (v[0], v[1]);
            }
            I::AutoAccessor { c, k, kind } => {
                let v = tri!(decorators::auto_accessor(self, rg!(c), rg!(c + 1), kind, rg!(k)));
                rg!(k + 3) = v;
            }
            I::DecorateAll { s, c } => tri!(decorators::apply(self, rg!(s), rg!(c), rg!(c + 1))),
            I::DecorateClass { c, name, list } => {
                let v = tri!(decorators::class(self, rg!(c), rg!(name), rg!(list)));
                (rg!(c), rg!(list)) = (v[0], v[1]);
            }
            I::StaticField { c, k, f } => {
                let cv = rg!(c);
                let v = if rg!(f).is_obj() { tri!(self.call(rg!(f), cv, &[])) } else { Value::UNDEF };
                if k != 0xFFFF {
                    let key = tri!(self.to_key(rg!(k)));
                    self.name_if_anon(v, key);
                    if self.key_is_private(key) {
                        tri!(self.add_private(cv.as_obj(), key, v, W));
                    } else {
                        tri!(self.create_data_throw(cv.as_obj(), key, v));
                    }
                }
            }
            I::InitFields { this, f } => {
                if rg!(f).as_obj().closure().is_some_and(|c| c.fields.is_obj()) {
                    tri!(self.init_fields(rg!(this), rg!(f)));
                }
            }
            I::CopyProps { d, s, ex } => {
                let e = if ex == 0xFFFF { vec![] } else { rg!(ex).as_obj().elements.clone() };
                tri!(self.copy_props(rg!(d).as_obj(), rg!(s), &e));
            }
            I::IterRest { d, it } => {
                let mut out = RVec::new();
                loop {
                    if rg!(it + 2) == Value::TRUE {
                        break;
                    }
                    let nx = rg!(it + 1);
                    if nx.is_int() {
                        let (o, i) = (rg!(it).as_obj(), nx.as_int() as u32);
                        if i >= o.alen {
                            rg!(it + 2) = Value::TRUE;
                            break;
                        }
                        rg!(it + 1) = Value::from(i + 1);
                        let v = tri!(self.get(o, PropKey::index(i)));
                        out.push(v);
                        continue;
                    }
                    rg!(it + 2) = Value::TRUE;
                    match tri!(self.iter_step((rg!(it), nx))) {
                        Some(v) => {
                            out.push(v);
                            rg!(it + 2) = Value::FALSE;
                        }
                        None => break,
                    }
                }
                let a = self.new_array(out.clone());
                rg!(d) = Value::obj(a);
            }
            I::ForInPrep { d, s } => {
                let v = tri!(self.for_in_keys(rg!(s)));
                rg!(d) = v;
            }
            I::Throw { s } => {
                return Err(rg!(s));
            }
            I::ThrowErr { kind, k } => {
                if kind == 3 {
                    let key = self.key_of_str(code.consts[k as usize].as_str());
                    self.not_defined(key)?;
                }
                return Err(match kind {
                    1 => self.new_error(P::TypeError, "Assignment to constant variable."),
                    2 => self.new_error(P::ReferenceError, "Invalid left-hand side in assignment"),
                    _ => self.new_error(P::ReferenceError, "Unsupported reference to 'super'"),
                });
            }
            I::RestArgs { d } => {
                let n = code.nparams as usize;
                let v = {
                    let x = &(*fp).args;
                    x.get(n..).unwrap_or(&[]).to_vec()
                };
                let a = self.new_array(v);
                rg!(d) = Value::obj(a);
            }
            I::Arguments { d } => {
                let a = self.make_arguments(fp);
                rg!(d) = Value::obj(a);
            }
            I::ToObj { d, s } => {
                let v = tri!(self.to_object(rg!(s)));
                rg!(d) = Value::obj(v);
            }
            _ => {}
        }
        Ok(())
    }
    // ---- helpers for less common instructions ----
    pub(crate) fn set_global(&mut self, code: Gc<Code>, ic: usize, v: Value) -> Res<()> {
        let k = code.ic_keys[ic];
        self.global_store(k, v, code.strict)?;
        for h in [self.global_lex, self.global] {
            if let Some((i, f)) = h.shape.find(k) {
                if f & (W | ACC) == W {
                    code.m().ics[ic] = Ic { shape: h.shape.id, slot: i as u32, epoch: 1, holder: Some(h), next: None };
                }
                break;
            }
        }
        Ok(())
    }
    pub(crate) fn def_field(&mut self, code: Gc<Code>, ic: usize, o: Obj, v: Value) -> Res<()> {
        let k = code.ic_keys[ic];
        if o.shape.find(k).is_none() {
            let old = o.shape;
            self.add_prop(o, k, v, WEC);
            if !old.dict && !o.shape.dict {
                code.m().ics[ic] = Ic { shape: old.id, slot: 0, epoch: 0, holder: None, next: Some(o.shape) };
            }
        } else {
            self.create_data(o, k, v)?;
        }
        Ok(())
    }
    fn add_using(&mut self, ds: Obj, v: Value, hint: u16) -> Res<()> {
        let mut kind = hint as i32;
        let mut m = Value::UNDEF;
        if !v.is_nullish() {
            if !v.is_obj() {
                let m = format!("{} is not an object and cannot be used with 'using'", self.inspect(v));
                return self.type_err(&m);
            }
            if hint == 1 {
                m = self.get_method(v, self.sym.async_dispose.key)?;
            }
            if m.is_undef() {
                m = self.get_method(v, self.sym.dispose.key)?;
                kind *= 2;
            }
            if m.is_undef() {
                return self.type_err("The object has no Symbol.dispose method");
            }
        } else if hint == 0 {
            return Ok(());
        }
        ds.m().elements.extend([v, Value::int(kind), m]);
        Ok(())
    }
    /// Records an error raised while leaving a block.
    fn suppress(&mut self, c: &mut [Value], e: Value) {
        if c[1] == Value::int(0) {
            let s = self.new_error(P::SuppressedError, "An error was suppressed during disposal");
            self.define(s.as_obj(), a::error, e, W | C);
            self.define(s.as_obj(), a::suppressed, c[0], W | C);
            c[0] = s;
        } else {
            c[0] = e;
            c[1] = Value::int(0);
        }
    }
    /// One step of DisposeResources. `t`: value to await, whether to, state (1 await pending, 2 awaited).
    fn dispose(&mut self, mut ds: Obj, c: &mut [Value], t: &mut [Value]) {
        let mut st = t[2].as_int();
        t[1] = Value::TRUE;
        t[0] = Value::UNDEF;
        while let [.., v, kind, m] = ds.elements[..] {
            let kind = kind.as_int();
            if kind == 0 && st == 1 {
                t[2] = Value::int(0);
                return;
            }
            let n = ds.elements.len() - 3;
            ds.elements.truncate(n);
            if m.is_undef() {
                st |= 1;
                continue;
            }
            match (self.call(m, v, &[]), kind) {
                (Err(e), 2) => {
                    let p = crate::builtins::promise::new_promise(self);
                    crate::builtins::promise::reject_promise(self, p, e);
                    t[0] = Value::obj(p);
                }
                (Err(e), _) => {
                    self.suppress(c, e);
                    continue;
                }
                (Ok(_), 0) => continue,
                (Ok(x), 1) => t[0] = x,
                _ => {}
            }
            t[2] = Value::int(st | 2);
            return;
        }
        t[2] = Value::int(2);
        t[1] = Value::bool(st == 1);
    }
    fn not_iterable(&mut self, v: Value) -> Value {
        let e = self.not_callable("function");
        let m = self.get(e.as_obj(), a::message).unwrap();
        let t = m.as_str().to_rust();
        let n = t.split(" is not").next().unwrap_or("").to_string();
        let d = if v.is_obj() || n.chars().next().is_some_and(|c| c.is_alphabetic()) && !n.contains("intermediate") {
            n
        } else {
            self.inspect(v)
        };
        self.new_error(P::TypeError, &format!("{d} is not iterable"))
    }
    fn current_this(&mut self, v: Value) -> Res {
        if v.is_empty() {
            return self.ref_err("Must call super constructor in derived class before accessing 'this' or returning from derived constructor");
        }
        Ok(v)
    }
    fn super_base(&mut self, f: Value, k: Value) -> Res<(Option<Obj>, PropKey)> {
        let h = f.as_obj().closure().and_then(|c| c.home);
        let b = match h {
            Some(h) => self.get_proto(h)?,
            None => None,
        };
        Ok((b, self.to_key(k)?))
    }
    fn super_call(&mut self, f: Value, nt: Value, args: &[Value]) -> Res {
        let p = self.get_proto(f.as_obj())?;
        let Some(p) = p.filter(|p| p.is_ctor()) else { return self.type_err("Super constructor is not a constructor") };
        self.construct(Value::obj(p), args, Some(nt))
    }
    pub(crate) fn name_if_anon(&mut self, v: Value, k: PropKey) {
        let Some(o) = v.to_obj() else { return };
        if o.has(F_LAZY) && o.closure().is_some_and(|c| c.code.name == PropKey::NONE) {
            self.materialize(o);
            let n = self.fn_name_value(k, "");
            self.define(o, a::name, n, C);
        }
    }
    /// Adds an entry for `init_fields`.
    pub(crate) fn add_field(&mut self, c: Obj, k: Value, v: Value, kind: u16) {
        let cl = c.closure().unwrap();
        if !cl.fields.is_obj() {
            cl.fields = Value::obj(self.new_obj_with(None, Class::Object, Internal::Vals(Box::default())));
        }
        cl.fields.as_obj().vals().extend([k, v, Value::int(kind as i32)]);
    }
    /// Runs field initialisers on a new instance. Entry kinds: 0 constant,
    /// 1 initialiser, 2 private method, 3 private getter, 4 private setter,
    /// 5 initialiser whose anonymous function result takes the key's name, 6 a function
    /// that is only called.
    pub(crate) fn init_fields(&mut self, this: Value, f: Value) -> Res<()> {
        let Some(fo) = f.to_obj().and_then(|o| o.closure()).and_then(|c| c.fields.to_obj()) else { return Ok(()) };
        let o = this.as_obj();
        let v = fo.vals();
        for i in (0..v.len()).step_by(3) {
            let kind = v[i + 2].as_int();
            if !(2..5).contains(&kind) {
                continue;
            }
            let k = v[i].as_sym().key;
            match kind {
                2 => self.add_private(o, k, v[i + 1], 0)?,
                _ => {
                    let (g, s) = if kind == 3 { (v[i + 1], Value::UNDEF) } else { (Value::UNDEF, v[i + 1]) };
                    match o.shape.find(k) {
                        Some((j, fl)) if fl & ACC != 0 => {
                            let cell = o.slots[j].as_cell::<Accessor>();
                            let c = cell.m();
                            if kind == 3 && c.get.is_undef() {
                                c.get = g;
                            } else if kind == 4 && c.set.is_undef() {
                                c.set = s;
                            } else {
                                return self
                                    .type_err("Cannot initialize private methods of class twice on the same object");
                            }
                        }
                        _ => {
                            let c = self.heap.alloc(Accessor { get: g, set: s });
                            self.add_private(o, k, Value::cell(c), ACC)?;
                        }
                    }
                }
            }
        }
        for i in (0..v.len()).step_by(3) {
            let kind = v[i + 2].as_int();
            if (2..5).contains(&kind) {
                continue;
            }
            let x = if kind == 0 { v[i + 1] } else { self.call(v[i + 1], this, &[])? };
            if kind == 6 {
                continue;
            }
            let k = self.to_key(v[i])?;
            if kind == 5 {
                self.name_if_anon(x, k);
            }
            if self.key_is_private(k) {
                self.add_private(o, k, x, W)?;
            } else {
                self.create_data_throw(o, k, x)?;
            }
        }
        Ok(())
    }
    pub(crate) fn add_private(&mut self, o: Obj, k: PropKey, v: Value, f: u8) -> Res<()> {
        if o.shape.find(k).is_some() {
            return self.type_err("Cannot initialize private field twice on the same object");
        }
        if !o.has(F_EXT) && o.class != Class::Proxy {
            return self.type_err("Cannot define private field, object is not extensible");
        }
        self.add_prop(o, k, v, f);
        Ok(())
    }
    pub(crate) fn get_priv(&mut self, o: Value, k: Value) -> Res {
        let s = k.as_sym();
        if let Some(x) = o.to_obj() {
            if let Some((i, f)) = x.shape.find(s.key) {
                if f & ACC == 0 {
                    return Ok(x.slots[i]);
                }
                let g = x.slots[i].as_cell::<Accessor>().get;
                if g.is_undef() {
                    let m = format!("'{}' was defined without a getter", s.desc.unwrap().to_rust());
                    return self.type_err(&m);
                }
                return self.call(g, o, &[]);
            }
        }
        let m = format!(
            "Cannot read private member {} from an object whose class did not declare it",
            s.desc.unwrap().to_rust()
        );
        self.type_err(&m)
    }
    pub(crate) fn set_priv(&mut self, o: Value, k: Value, v: Value) -> Res<()> {
        let s = k.as_sym();
        let n = s.desc.unwrap().to_rust();
        if let Some(x) = o.to_obj() {
            if let Some((i, f)) = x.shape.find(s.key) {
                if f & ACC != 0 {
                    let g = x.slots[i].as_cell::<Accessor>().set;
                    if g.is_undef() {
                        return self.type_err(&format!("'{n}' was defined without a setter"));
                    }
                    self.call(g, o, &[v])?;
                    return Ok(());
                }
                if f & W == 0 {
                    return self.type_err(&format!("Private method '{n}' is not writable"));
                }
                x.m().slots[i] = v;
                return Ok(());
            }
        }
        self.type_err(&format!("Cannot write private member {n} to an object whose class did not declare it"))
    }
    fn def_method(&mut self, o: Value, k: Value, f: Value, fl: u8) -> Res<()> {
        let (ob, fo) = (o.as_obj(), f.as_obj());
        fo.closure().unwrap().home = Some(ob);
        let key = if fl & 32 != 0 { PropKey::NONE } else { self.to_key(k)? };
        let kind = fl & 3;
        if fl & 32 == 0 {
            let pre = match kind {
                1 => "get ",
                2 => "set ",
                _ => "",
            };
            // Methods and accessors are not constructors and have no prototype property.
            fo.m().flags &= !F_CTOR;
            if fo.has(F_LAZY) {
                self.materialize(fo);
            }
            let n = self.fn_name_value(key, pre);
            if let Some((i, _)) = fo.shape.find(a::name) {
                fo.m().slots[i] = n;
            }
        }
        if fl & 16 != 0 {
            return Ok(());
        }
        let e = if fl & 4 != 0 { E } else { 0 };
        if fl & 8 != 0 {
            let (g, s) = (if kind == 1 { f } else { Value::UNDEF }, if kind == 2 { f } else { Value::UNDEF });
            if kind == 0 {
                return self.add_private(ob, key, f, 0);
            }
            if let Some((i, x)) = ob.shape.find(key) {
                if x & ACC != 0 {
                    let cell = ob.slots[i].as_cell::<Accessor>();
                    let c = cell.m();
                    if kind == 1 {
                        c.get = g;
                    } else {
                        c.set = s;
                    }
                    return Ok(());
                }
            }
            let c = self.heap.alloc(Accessor { get: g, set: s });
            return self.add_private(ob, key, Value::cell(c), ACC);
        }
        let d = match kind {
            0 => Desc::data(f, WC | e),
            1 => Desc { get: Some(f), mask: E | C, bits: C | e, ..Default::default() },
            _ => Desc { set: Some(f), mask: E | C, bits: C | e, ..Default::default() },
        };
        self.define_throw(ob, key, d)
    }
    fn make_class(&mut self, code: Gc<Code>, env: Option<Gc<Env>>, parent: Option<Value>) -> Res<(Obj, Obj)> {
        let (pp, cp) = match parent {
            None => (Some(self.protos[P::Object as usize]), self.protos[P::Function as usize]),
            Some(p) if p.is_null() => (None, self.protos[P::Function as usize]),
            Some(p) => {
                if !self.is_ctor(p) {
                    let m = format!("Class extends value {} is not a constructor or null", self.inspect(p));
                    return self.type_err(&m);
                }
                let q = self.get(p.as_obj(), a::prototype)?;
                if !q.is_obj() && !q.is_null() {
                    let m = format!("Class extends value does not have valid prototype property {}", self.inspect(q));
                    return self.type_err(&m);
                }
                (q.to_obj(), p.as_obj())
            }
        };
        let proto = self.new_obj_with(pp, Class::Object, Internal::None);
        let c = self.closure_from(code, env);
        c.m().shape = self.root_shape(Some(cp));
        c.closure().unwrap().home = Some(proto);
        self.materialize(c);
        self.add_prop(c, a::prototype, Value::obj(proto), 0);
        self.add_prop(proto, a::constructor, Value::obj(c), WC);
        Ok((c, proto))
    }
    pub(crate) fn copy_props(&mut self, d: Obj, s: Value, ex: &[Value]) -> Res<()> {
        if s.is_nullish() {
            return Ok(());
        }
        let o = self.to_object(s)?;
        let mut exk = vec![];
        for e in ex {
            exk.push(self.to_key(*e)?);
        }
        for k in self.own_keys(o)? {
            if exk.contains(&k) {
                continue;
            }
            if let Some(p) = self.get_own(o, k)? {
                if p.flags() & E != 0 {
                    let v = match p {
                        Prop::Data(v, _) if !o.has(F_EXOTIC) => v,
                        _ => self.get(o, k)?,
                    };
                    self.create_data(d, k, v)?;
                }
            }
        }
        Ok(())
    }
    fn for_in_keys(&mut self, v: Value) -> Res {
        // Proxy traps run scripts, which can run the collector.
        let mut keys = RVec::new();
        if !v.is_nullish() {
            let mut o = Some(self.to_object(v)?);
            let mut seen = std::collections::HashSet::new();
            let mut first = true;
            while let Some(x) = o {
                let next = self.get_proto(x)?;
                // Skip prototypes that cannot contribute enumerable keys.
                if !first
                    && !x.has(F_EXOTIC | F_SPARSE)
                    && x.elements.is_empty()
                    && x.shape.table().ents.iter().all(|e| e.flags & E == 0)
                {
                    o = next;
                    continue;
                }
                for k in self.own_keys(x)? {
                    if self.key_is_sym(k) {
                        continue;
                    }
                    let Some(p) = self.get_own(x, k)? else { continue };
                    if !(first && next.is_none()) && !seen.insert(k) {
                        continue;
                    }
                    if p.flags() & E != 0 {
                        keys.push(self.key_value(k));
                    }
                }
                first = false;
                o = next;
            }
        }
        let src = if v.is_nullish() { v } else { Value::obj(self.to_object(v)?) };
        let p = self.protos[P::ForIn as usize];
        Ok(Value::obj(self.new_obj_with(
            Some(p),
            Class::Iter,
            Internal::Iter(Box::new(IterData { kind: 0, src, i: 0, epoch: 0, extra: std::mem::take(&mut *keys) })),
        )))
    }
    unsafe fn make_arguments(&mut self, fp: *mut Frame) -> Obj {
        let (args, code, func) = ((*fp).args.clone(), (*fp).code, (*fp).func);
        let p = self.protos[P::Object as usize];
        let n = args.len();
        let mut o = self.new_obj_with(Some(p), Class::Arguments, Internal::None);
        o.elements = args;
        self.add_prop(o, a::length, Value::from(n), WC);
        let v = Value::obj(self.intr.array_values.unwrap());
        self.add_prop(o, self.sym.iterator.key, v, WC);
        if code.strict || (code.nparams as usize) != code.len as usize {
            let t = Value::obj(self.intr.throw_type_error.unwrap());
            let c = self.heap.alloc(Accessor { get: t, set: t });
            self.add_prop(o, a::callee, Value::cell(c), ACC);
        } else {
            self.add_prop(o, a::callee, Value::obj(func), WC);
        }
        o
    }
    fn init_global(&mut self, k: PropKey, v: Value, _code: Gc<Code>) -> Res<()> {
        let l = self.global_lex;
        if v.is_empty() {
            let g = self.global;
            if l.shape.find(k).is_some() || matches!(self.own_raw(g, k), Some(p) if p.flags() & C == 0) {
                let m = format!("Identifier '{}' has already been declared", self.key_name(k));
                return Err(self.new_error(P::SyntaxError, &m));
            }
            self.add_prop(l, k, v, WEC);
        } else {
            let (i, _) = l.shape.find(k).unwrap();
            l.m().slots[i] = v;
        }
        Ok(())
    }
    /// Whether a script or eval may declare the global `k`; see `I::CkGlobal`.
    fn check_global(&mut self, k: PropKey, kind: u8) -> Res<()> {
        let g = self.global;
        let own = self.own_raw(g, k);
        let ok = match kind {
            0 | 3 => {
                let hidden = kind == 0 && own.is_some_and(|p| p.flags() & C == 0);
                if self.global_lex.shape.find(k).is_some() || hidden {
                    let m = format!("Identifier '{}' has already been declared", self.key_name(k));
                    return Err(self.new_error(P::SyntaxError, &m));
                }
                true
            }
            1 => match own {
                None => g.has(F_EXT),
                Some(Prop::Data(_, f)) => f & C != 0 || f & (W | E) == W | E,
                Some(p) => p.flags() & C != 0,
            },
            _ => own.is_some() || g.has(F_EXT),
        };
        if !ok {
            let m = format!("Cannot declare the global '{}'", self.key_name(k));
            return self.type_err(&m);
        }
        Ok(())
    }
    fn fn_global(&mut self, k: PropKey, v: Value, del: bool) -> Res<()> {
        let g = self.global;
        let d = match self.own_raw(g, k) {
            Some(p) if p.flags() & C == 0 => Desc { value: Some(v), ..Default::default() },
            _ => Desc { mask: WEC, ..Desc::data(v, if del { WEC } else { W | E }) },
        };
        self.define_throw(g, k, d)?;
        self.set(g, k, v)?;
        Ok(())
    }
    fn decl_global(&mut self, k: PropKey, del: bool) -> Res<()> {
        let g = self.global;
        if self.own_raw(g, k).is_none() {
            self.add_data(g, k, Value::UNDEF, if del { WEC } else { W | E });
        }
        Ok(())
    }
    // ---- for compiled code ----
    /// Runs the compiled code of an entry and keeps count of how it goes.
    #[cfg(any(unix, windows))]
    #[inline(always)]
    unsafe fn enter(&mut self, code: Gc<Code>, k: usize, r: *mut Value, fp: *mut Frame) -> u64 {
        use jit::fast::*;
        let c = code.m();
        let f = c.hot.as_ref().unwrap_unchecked().entries.get_unchecked(k).code.unwrap_unchecked();
        let f: extern "C" fn(&mut Vm, *mut Value, *mut Frame) -> u64 = std::mem::transmute(f);
        let how = f(self, r, fp);
        match how >> 32 & 15 {
            ON => self.failed(code, (how >> 36) as u32),
            REFUSED => self.refused(code, k, r),
            LEAVE => self.left(code, how as u32),
            _ => c.heat = c.heat.saturating_sub(1),
        }
        how
    }
    /// Runs the frame that was just pushed, starting with compiled code
    /// where there is some.
    #[cfg(any(unix, windows))]
    #[inline]
    unsafe fn run_top(&mut self) -> Res {
        let fp: *mut Frame = self.frames.last_mut().unwrap();
        let code = (*fp).code;
        let I::Enter { k } = *code.run else { return self.run(None) };
        let r = self.stack_ptr().add((*fp).base as usize);
        let how = self.enter(code, k as usize, r, fp);
        self.finish(how, true)
    }
    /// Does what is left of the top frame after its compiled code ended.
    /// `counted` says that `enter` took note already.
    #[cfg(any(unix, windows))]
    pub(crate) unsafe fn finish(&mut self, how: u64, counted: bool) -> Res {
        let fp: *mut Frame = self.frames.last_mut().unwrap();
        match how >> 32 & 15 {
            jit::fast::RETURN => {
                self.frames.pop();
                self.signal = Signal::Return;
                return Ok(self.made);
            }
            jit::fast::THROW => {
                (*fp).pc = (how >> 36) as u32 + 1;
                let e = self.made;
                return self.run(Some(e));
            }
            // The interpreter finds out about refusals by trying again.
            jit::fast::ON if !counted => self.failed((*fp).code, (how >> 36) as u32),
            jit::fast::LEAVE if !counted => self.left((*fp).code, how as u32),
            _ => {}
        }
        (*fp).pc = how as u32;
        self.run(None)
    }
    /// `I::Call` with the function at `at`, then `this` and the arguments.
    #[cfg(any(unix, windows))]
    pub(crate) unsafe fn call_at(&mut self, at: *mut Value, n: usize) -> Res {
        if self.heap.allocated > self.heap.threshold || self.gc_stress {
            let _ = self.safepoint();
        }
        let (f, this) = (*at, *at.add(1));
        let Some(o) = f.to_obj().filter(|o| o.callable()) else { return Err(self.not_callable("function")) };
        match &o.int {
            Internal::Closure(_) | Internal::Native(_) if o.alen != self.realm => {
                self.call(f, this, std::slice::from_raw_parts(at.add(2), n))
            }
            Internal::Closure(_) => {
                self.check_native_stack()?;
                if o.has(F_CLASS_CTOR) {
                    return self.class_call_err(o);
                }
                let sp = self.sp;
                let base = at.add(2).offset_from(self.stack_ptr()) as usize;
                self.push_frame(o, this, base, n, 0, ENTRY, Value::UNDEF)?;
                let r = self.run_top();
                self.sp = sp;
                r
            }
            Internal::Native(x) => {
                self.nt = Value::UNDEF;
                self.callee = f;
                (x.f)(self, this, std::slice::from_raw_parts(at.add(2), n))
            }
            _ => self.call(f, this, std::slice::from_raw_parts(at.add(2), n)),
        }
    }
    /// The same for `I::New`.
    #[cfg(any(unix, windows))]
    pub(crate) unsafe fn new_at(&mut self, at: *mut Value, n: usize) -> Res {
        if self.heap.allocated > self.heap.threshold || self.gc_stress {
            let _ = self.safepoint();
        }
        let f = *at;
        if !self.is_ctor(f) {
            return Err(self.not_callable("constructor"));
        }
        let o = f.as_obj();
        let (Internal::Closure(_), true) = (&o.int, o.alen == self.realm) else {
            return self.construct(f, std::slice::from_raw_parts(at.add(2), n), None);
        };
        self.check_native_stack()?;
        let this = self.make_this(o, f)?;
        let sp = self.sp;
        let base = at.add(2).offset_from(self.stack_ptr()) as usize;
        self.push_frame(o, this, base, n, 0, ENTRY | CONS, f)?;
        let r = self.run_top();
        self.sp = sp;
        if let Some(o) = this.to_obj() {
            let c = f.as_obj().closure().unwrap().code;
            if o.slots.len() > c.room as usize {
                c.m().room = o.slots.len().min(32) as u8;
            }
        }
        r
    }
    /// The next name of a for-in loop.
    pub(crate) fn next_key(&mut self, o: Obj) -> Res<Option<Value>> {
        let st = o.iter();
        while st.i < st.extra.len() {
            let k = st.extra[st.i];
            st.i += 1;
            let Some(src) = st.src.to_obj() else { break };
            let key = self.to_key(k)?;
            if self.has(src, key)? {
                return Ok(Some(k));
            }
        }
        Ok(None)
    }
    /// `I::GetIter`, for iterators that are not asynchronous.
    #[cfg(any(unix, windows))]
    pub(crate) unsafe fn open_iter(&mut self, it: *mut Value, v: Value) -> Res<()> {
        *it.add(2) = Value::FALSE;
        if self.plain_array(v) {
            *it = v;
            *it.add(1) = Value::int(0);
            return Ok(());
        }
        *it.add(2) = Value::TRUE;
        let f = self.get_v(v, self.sym.iterator.key)?;
        if !self.is_callable(f) {
            return Err(self.not_iterable(v));
        }
        let (a, b) = self.iter_from(v, f)?;
        // An integer here would stand for the index into an array.
        (*it, *it.add(1)) = (a, if b.is_int() { Value::UNDEF } else { b });
        *it.add(2) = Value::FALSE;
        Ok(())
    }
    /// `I::IterNext`; None at the end.
    #[cfg(any(unix, windows))]
    pub(crate) unsafe fn step_iter(&mut self, it: *mut Value) -> Res<Option<Value>> {
        let done = it.add(2);
        if *done == Value::TRUE {
            return Ok(None);
        }
        let nx = *it.add(1);
        if nx.is_int() {
            let (o, i) = ((*it).as_obj(), nx.as_int());
            if i as u32 >= o.alen {
                *done = Value::TRUE;
                return Ok(None);
            }
            *it.add(1) = Value::int(i + 1);
            return match o.elements.get(i as usize) {
                Some(v) if !v.is_empty() => Ok(Some(*v)),
                _ => self.get(o, PropKey::index(i as u32)).map(Some),
            };
        }
        *done = Value::TRUE;
        let v = self.iter_step((*it, nx))?;
        if v.is_some() {
            *done = Value::FALSE;
        }
        Ok(v)
    }
    /// `I::IterClose`.
    #[cfg(any(unix, windows))]
    pub(crate) unsafe fn shut_iter(&mut self, it: *mut Value, silent: bool) -> Res<()> {
        if *it.add(2) == Value::TRUE {
            return Ok(());
        }
        *it.add(2) = Value::TRUE;
        if (*it.add(1)).is_int() {
            return Ok(());
        }
        if silent {
            self.iter_close_err(*it, Value::UNDEF);
            return Ok(());
        }
        self.iter_close(*it)
    }
    /// Operators on one value: + - ~ i(ncrement) d(ecrement) n(umeric)
    /// k(ey) s(tring) t(ypeof).
    #[cfg(any(unix, windows))]
    pub(crate) fn unary(&mut self, op: u8, v: Value) -> Res {
        Ok(match op {
            b'+' if v.is_num() => v,
            b'+' => Value::num(self.to_num(v)?),
            b'k' if v.is_int() || v.is_str() || v.is_sym() => v,
            b'k' => {
                let k = self.to_key(v)?;
                self.key_value(k)
            }
            b's' => Value::str(self.to_str(v)?),
            b't' => Value::str(self.atom_str(self.type_of(v))),
            _ => {
                let n = self.to_numeric(v)?;
                if n.is_big() {
                    let b = &*n.as_big();
                    let r = match op {
                        b'-' => -b,
                        b'~' => !b,
                        b'i' => b + 1,
                        b'd' => b - 1,
                        _ => return Ok(n),
                    };
                    return Ok(self.new_big(r));
                }
                let x = n.as_num();
                match op {
                    b'-' => Value::num(-x),
                    b'~' => Value::int(!to_int32(x)),
                    b'i' => Value::num(x + 1.0),
                    b'd' => Value::num(x - 1.0),
                    _ => n,
                }
            }
        })
    }
    /// Operators on two values: those of `arith`, and < L > G = I(n)
    /// O (instanceof).
    #[cfg(any(unix, windows))]
    pub(crate) fn binary(&mut self, op: u8, a: Value, b: Value) -> Res {
        use Ordering::*;
        Ok(Value::bool(match op {
            b'<' => matches!(self.compare(a, b, true)?, Some(Less)),
            b'L' => matches!(self.compare(a, b, true)?, Some(Less | Equal)),
            b'>' => matches!(self.compare(a, b, true)?, Some(Greater)),
            b'G' => matches!(self.compare(a, b, true)?, Some(Greater | Equal)),
            b'=' => self.loose_eq(a, b)?,
            b'O' => self.instance_of(a, b)?,
            b'I' => {
                let Some(o) = b.to_obj() else {
                    let (a, b) = (self.inspect(a), self.inspect(b));
                    return self.type_err(&format!("Cannot use 'in' operator to search for '{a}' in {b}"));
                };
                let k = self.to_key(a)?;
                self.has(o, k)?
            }
            b'+' => return self.add(a, b),
            _ => return self.arith(op, a, b),
        }))
    }
    pub(crate) fn direct_eval(&mut self, x: Value, code: Gc<Code>, k: usize) -> Res {
        if !x.is_str() {
            return Ok(x);
        }
        let e = &code.evals[k];
        let src = if code.src.name.ends_with("\u{0}m") { "eval\u{0}m" } else { "<eval>" };
        let src = Source::inside(x.as_str().view().to_source(), src, code.src.referrer().into());
        let ctx = e.ctx.clone();
        let c = self.compile(&src, FnKind::Eval, e.scopes.clone(), ctx)?;
        let f = self.frames.last().unwrap();
        let (env, this, nt, func) = (f.env, f.this, f.nt, f.func);
        let g = self.closure_from(c, env);
        g.closure().unwrap().home = func.closure().and_then(|c| c.home);
        let at = self.sp;
        let this = if e.scopes.iter().any(|s| s.vars.iter().any(|v| v.0 == a::this_)) || !this.is_empty() {
            this
        } else {
            Value::UNDEF
        };
        self.check_native_stack()?;
        let r = self
            .push_frame(g, if code.arrow { Value::obj(self.global) } else { this }, at, 0, 0, ENTRY, nt)
            .and_then(|_| self.run(None));
        self.sp = at;
        r
    }
    pub(crate) fn indirect_eval(&mut self, src: Str) -> Res {
        let s = Source::inside(src.view().to_source(), "<eval>", self.referrer());
        let c = self.compile(&s, FnKind::Eval, vec![], Default::default())?;
        let f = self.closure_from(c, None);
        let g = Value::obj(self.global);
        self.call(Value::obj(f), g, &[])
    }
    pub(crate) fn template_object(&mut self, cooked: Vec<Value>, raw: Vec<Value>) -> Value {
        let mut r = self.new_array(raw);
        r.flags = r.flags & !F_EXT | F_FROZEN_EL | F_LEN_RO;
        let mut o = self.new_array(cooked);
        self.add_prop(o, a::raw, Value::obj(r), 0);
        o.flags = o.flags & !F_EXT | F_FROZEN_EL | F_LEN_RO;
        Value::obj(o)
    }
}
