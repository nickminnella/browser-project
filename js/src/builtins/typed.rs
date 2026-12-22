//! ArrayBuffer, typed arrays, DataView and Atomics.
use super::*;
use crate::gc::RVec;
use num_traits::ToPrimitive;
use std::sync::Arc;

pub const TYS: [(Ty, &str); 12] = [
    (Ty::I8, "Int8Array"),
    (Ty::U8, "Uint8Array"),
    (Ty::U8C, "Uint8ClampedArray"),
    (Ty::I16, "Int16Array"),
    (Ty::U16, "Uint16Array"),
    (Ty::I32, "Int32Array"),
    (Ty::U32, "Uint32Array"),
    (Ty::F16, "Float16Array"),
    (Ty::F32, "Float32Array"),
    (Ty::F64, "Float64Array"),
    (Ty::I64, "BigInt64Array"),
    (Ty::U64, "BigUint64Array"),
];

pub(super) fn dec(vm: &mut Vm, t: Ty, b: &[u8]) -> Value {
    macro_rules! n {
        ($t:ty) => {
            <$t>::from_le_bytes(b[..std::mem::size_of::<$t>()].try_into().unwrap())
        };
    }
    match t {
        Ty::I8 => Value::int(b[0] as i8 as i32),
        Ty::U8 | Ty::U8C => Value::int(b[0] as i32),
        Ty::I16 => Value::int(n!(i16) as i32),
        Ty::U16 => Value::int(n!(u16) as i32),
        Ty::I32 => Value::int(n!(i32)),
        Ty::U32 => Value::from(n!(u32)),
        Ty::F16 => Value::num(math::f16_to_f64(n!(u16))),
        Ty::F32 => Value::num(n!(f32) as f64),
        Ty::F64 => Value::num(n!(f64)),
        Ty::I64 => vm.new_big(n!(i64).into()),
        Ty::U64 => vm.new_big(n!(u64).into()),
    }
}
/// Converts to the element type; may run user code.
pub(super) fn enc(vm: &mut Vm, t: Ty, v: Value) -> Res<[u8; 8]> {
    let mut o = [0; 8];
    if t.is_big() {
        let b = vm.to_big(v)?;
        let m = num_bigint::BigInt::from(1) << 64;
        let u: num_bigint::BigInt = ((b % &m) + &m) % &m;
        o = u.to_u64().unwrap().to_le_bytes();
        return Ok(o);
    }
    let f = vm.to_num(v)?;
    match t.size() {
        1 => o[0] = if t == Ty::U8C { f.round_ties_even().clamp(0.0, 255.0) as u8 } else { to_int32(f) as u8 },
        2 => {
            o[..2].copy_from_slice(&(if t == Ty::F16 { math::f64_to_f16(f) } else { to_int32(f) as u16 }).to_le_bytes())
        }
        4 => o[..4].copy_from_slice(&if t == Ty::F32 { (f as f32).to_le_bytes() } else { to_int32(f).to_le_bytes() }),
        _ => o = f.to_le_bytes(),
    }
    Ok(o)
}
#[inline]
pub fn get_elem(vm: &mut Vm, o: Obj, i: usize) -> Option<Value> {
    if i >= o.typed_len()? {
        return None;
    }
    let t = o.typed();
    let at = t.off + i * t.ty.size();
    Some(dec(vm, t.ty, &t.buf.buf().data[at..]))
}
pub fn set_elem(vm: &mut Vm, o: Obj, i: usize, v: Value) -> Res<()> {
    let t = o.typed();
    let b = enc(vm, t.ty, v)?;
    if o.typed_len().is_some_and(|n| i < n) {
        put(o, i, &b);
    }
    Ok(())
}
fn put(o: Obj, i: usize, b: &[u8; 8]) {
    let t = o.typed();
    let s = t.ty.size();
    let at = t.off + i * s;
    t.buf.buf().data[at..at + s].copy_from_slice(&b[..s]);
}
pub(super) fn at(vm: &mut Vm, o: Obj, i: usize) -> Value {
    get_elem(vm, o, i).unwrap_or(Value::UNDEF)
}

pub fn new_buffer(vm: &mut Vm, data: Vec<u8>) -> Obj {
    let p = vm.protos[P::ArrayBuffer as usize];
    vm.new_obj_with(Some(p), Class::ArrayBuffer, Internal::Buf(Box::new(Buf::new(data))))
}
/// A SharedArrayBuffer over memory that other threads may use too.
pub fn new_shared(vm: &mut Vm, proto: Obj, mem: Arc<atomics::Mem>) -> Obj {
    let mut b = Buf::new(unsafe { mem.view() });
    b.max = mem.max();
    b.shared = true;
    b.lent = true;
    b.mem = Some(mem);
    vm.new_obj_with(Some(proto), Class::ArrayBuffer, Internal::Buf(Box::new(b)))
}
/// Creates a typed array over fresh storage (for embedders).
pub fn new_typed(vm: &mut Vm, ty: Ty, data: Vec<u8>) -> Obj {
    let n = data.len() / ty.size();
    let b = new_buffer(vm, data);
    let p = vm.protos[P::Typed0 as usize + ty as usize];
    mk(vm, p, ty, b, 0, Some(n))
}
fn mk(vm: &mut Vm, proto: Obj, ty: Ty, buf: Obj, off: usize, len: Option<usize>) -> Obj {
    let mut o = vm.new_obj_with(Some(proto), Class::Typed, Internal::Typed(Box::new(Typed { ty, buf, off, len })));
    o.flags |= F_EXOTIC;
    o
}
/// Bytes covered by a buffer or view, for embedders.
pub fn bytes_of(v: Value) -> Option<Vec<u8>> {
    let o = v.to_obj()?;
    match o.class {
        Class::ArrayBuffer => Some(o.buf().data.clone()),
        Class::Typed | Class::DataView => {
            let t = o.typed();
            let n = o.typed_len()? * if o.class == Class::DataView { 1 } else { t.ty.size() };
            Some(t.buf.buf().data[t.off..t.off + n].to_vec())
        }
        _ => None,
    }
}
fn zeros(vm: &mut Vm, n: usize) -> Res<Vec<u8>> {
    if n > 0x7FFF_FFFF {
        return vm.range_err("Array buffer allocation failed");
    }
    // `vec![0; n]` would end the process when there is no memory. Asking for
    // zeroed memory keeps the pages untouched until they are used.
    let v = if n == 0 {
        vec![]
    } else {
        let Ok(l) = std::alloc::Layout::from_size_align(n, 1) else {
            return vm.range_err("Array buffer allocation failed");
        };
        let p = unsafe { std::alloc::alloc_zeroed(l) };
        if p.is_null() {
            return vm.range_err("Array buffer allocation failed");
        }
        unsafe { Vec::from_raw_parts(p, n, n) }
    };
    vm.heap.allocated += n;
    Ok(v)
}
/// Makes room for `n` bytes, so that resizing cannot fail.
fn reserve(vm: &mut Vm, v: &mut Vec<u8>, n: usize) -> Res<()> {
    match v.try_reserve_exact(n.saturating_sub(v.len())) {
        Ok(()) => Ok(()),
        Err(_) => vm.range_err("Array buffer allocation failed"),
    }
}

fn buf_of(vm: &mut Vm, t: Value, shared: bool) -> Res<Obj> {
    match t.to_obj() {
        Some(o) if o.class == Class::ArrayBuffer && o.buf().shared == shared => {
            o.buf().refresh();
            Ok(o)
        }
        _ => vm.type_err("ArrayBuffer method called on incompatible receiver"),
    }
}
fn buffers(vm: &mut Vm, shared: bool) {
    fn make(vm: &mut Vm, x: &[Value], shared: bool) -> Res {
        let nt = vm.nt;
        if nt.is_undef() {
            return vm.type_err("Constructor ArrayBuffer requires 'new'");
        }
        let n = vm.to_index(arg(x, 0))?;
        let mut max = None;
        if let Some(o) = arg(x, 1).to_obj() {
            let m = vm.get(o, a::max_byte_length)?;
            if !m.is_undef() {
                max = Some(vm.to_index(m)?);
            }
        }
        if max.is_some_and(|m| n > m) {
            return vm.range_err("Invalid array buffer max length");
        }
        let pr = vm.proto_from_ctor(nt, if shared { P::SharedArrayBuffer } else { P::ArrayBuffer })?;
        if max.is_some_and(|m| m > 0x7FFF_FFFF) {
            return vm.range_err("Invalid array buffer max length");
        }
        if shared {
            if n > 0x7FFF_FFFF {
                return vm.range_err("Array buffer allocation failed");
            }
            vm.heap.allocated += n;
            return Ok(Value::obj(new_shared(vm, pr, Arc::new(atomics::Mem::new(n, max)))));
        }
        let data = zeros(vm, n)?;
        let mut b = Buf::new(data);
        b.max = max;
        Ok(Value::obj(vm.new_obj_with(Some(pr), Class::ArrayBuffer, Internal::Buf(Box::new(b)))))
    }
    let (name, pi) = if shared { ("SharedArrayBuffer", P::SharedArrayBuffer) } else { ("ArrayBuffer", P::ArrayBuffer) };
    let p = vm.protos[pi as usize];
    let c = ctor(vm, name, 1, if shared { |vm, _, x| make(vm, x, true) } else { |vm, _, x| make(vm, x, false) }, pi);
    species_getter(vm, c);
    if !shared {
        vm.intr.array_buffer = Some(c);
        vm.method(c, "isView", 1, |_, _, x| {
            Ok(Value::bool(arg(x, 0).to_obj().is_some_and(|o| matches!(o.class, Class::Typed | Class::DataView))))
        });
    }
    fn slice(vm: &mut Vm, t: Value, x: &[Value], sh: bool) -> Res {
        let o = buf_of(vm, t, sh)?;
        if o.buf().detached {
            return vm.type_err("Cannot perform ArrayBuffer.prototype.slice on a detached ArrayBuffer");
        }
        let n = o.buf().data.len() as f64;
        let (b, e) = (vm.rel_index(arg(x, 0), n, 0.0)?, vm.rel_index(arg(x, 1), n, n)?);
        let l = (e - b).max(0.0) as usize;
        let pr = vm.protos[if sh { P::SharedArrayBuffer } else { P::ArrayBuffer } as usize];
        let def = vm.get(pr, a::constructor)?;
        let c = match def.to_obj() {
            Some(d) => vm.species(o, d)?,
            None => vm.intr.array_buffer.unwrap(),
        };
        let r = vm.construct(Value::obj(c), &[Value::from(l)], None)?;
        let r = buf_of(vm, r, sh)?;
        writable(vm, r)?;
        if r.buf().detached || r == o || r.buf().data.len() < l {
            return vm.type_err("Species constructor returned an invalid ArrayBuffer");
        }
        if o.buf().detached {
            return vm.type_err("Cannot perform ArrayBuffer.prototype.slice on a detached ArrayBuffer");
        }
        let s = &o.buf().data;
        let (b, l) = ((b as usize).min(s.len()), l);
        let k = l.min(s.len() - b);
        r.buf().data[..k].copy_from_slice(&s[b..b + k]);
        Ok(Value::obj(r))
    }
    vm.method(p, "slice", 2, if shared { |vm, t, x| slice(vm, t, x, true) } else { |vm, t, x| slice(vm, t, x, false) });
    fn resize(vm: &mut Vm, t: Value, x: &[Value], sh: bool) -> Res {
        let o = buf_of(vm, t, sh)?;
        writable(vm, o)?;
        let Some(m) = o.buf().max else { return vm.type_err("Method called on a fixed-length ArrayBuffer") };
        let n = vm.to_index(arg(x, 0))?;
        if o.buf().detached {
            return vm.type_err("Cannot resize a detached ArrayBuffer");
        }
        if n > m || sh && n < o.buf().data.len() {
            return vm.range_err("Invalid length for resizable ArrayBuffer");
        }
        match &o.buf().mem {
            Some(m) => {
                if !m.grow(n) {
                    return vm.range_err("Invalid length for growable SharedArrayBuffer");
                }
                o.buf().refresh();
            }
            None => {
                reserve(vm, &mut o.buf().data, n)?;
                o.buf().data.resize(n, 0)
            }
        }
        Ok(Value::UNDEF)
    }
    if shared {
        vm.method(p, "grow", 1, |vm, t, x| resize(vm, t, x, true));
        vm.getter(p, "growable", |vm, t, _| {
            let o = buf_of(vm, t, true)?;
            Ok(Value::bool(o.buf().max.is_some()))
        });
    } else {
        vm.method(p, "resize", 1, |vm, t, x| resize(vm, t, x, false));
        vm.getter(p, "resizable", |vm, t, _| {
            let o = buf_of(vm, t, false)?;
            Ok(Value::bool(o.buf().max.is_some()))
        });
        vm.getter(p, "detached", |vm, t, _| {
            let o = buf_of(vm, t, false)?;
            Ok(Value::bool(o.buf().detached))
        });
        vm.getter(p, "immutable", |vm, t, _| {
            let o = buf_of(vm, t, false)?;
            Ok(Value::bool(o.buf().fixed))
        });
        #[derive(PartialEq)]
        enum To {
            Same,
            Fixed,
            Immutable,
        }
        fn transfer(vm: &mut Vm, t: Value, x: &[Value], to: To) -> Res {
            let o = buf_of(vm, t, false)?;
            let n = if arg(x, 0).is_undef() { o.buf().data.len() } else { vm.to_index(x[0])? };
            if o.buf().detached {
                return vm.type_err("Cannot transfer a detached ArrayBuffer");
            }
            writable(vm, o)?;
            if o.buf().lent {
                return vm.type_err("Cannot transfer the memory of a WebAssembly instance");
            }
            if n > 0x7FFF_FFFF {
                return vm.range_err("Array buffer allocation failed");
            }
            reserve(vm, &mut o.buf().data, n)?;
            let mut d = detach(o);
            d.resize(n, 0);
            let r = new_buffer(vm, d);
            if to == To::Same {
                r.buf().max = o.buf().max;
            }
            r.buf().fixed = to == To::Immutable;
            Ok(Value::obj(r))
        }
        vm.method(p, "transfer", 0, |vm, t, x| transfer(vm, t, x, To::Same));
        vm.method(p, "transferToFixedLength", 0, |vm, t, x| transfer(vm, t, x, To::Fixed));
        vm.method(p, "transferToImmutable", 0, |vm, t, x| transfer(vm, t, x, To::Immutable));
        vm.method(p, "sliceToImmutable", 2, |vm, t, x| {
            let o = buf_of(vm, t, false)?;
            if o.buf().detached {
                return vm.type_err("Cannot slice a detached ArrayBuffer");
            }
            let n = o.buf().data.len() as f64;
            let (b, e) = (vm.rel_index(arg(x, 0), n, 0.0)?, vm.rel_index(arg(x, 1), n, n)?);
            if o.buf().detached {
                return vm.type_err("Cannot slice a detached ArrayBuffer");
            }
            if (o.buf().data.len() as f64) < e {
                return vm.range_err("The ArrayBuffer was resized below the end of the slice");
            }
            let d = o.buf().data[b as usize..e.max(b) as usize].to_vec();
            let r = new_buffer(vm, d);
            r.buf().fixed = true;
            Ok(Value::obj(r))
        });
    }
    vm.getter(
        p,
        "byteLength",
        if shared {
            |vm, t, _| Ok(Value::from(buf_of(vm, t, true)?.buf().data.len()))
        } else {
            |vm, t, _| Ok(Value::from(buf_of(vm, t, false)?.buf().data.len()))
        },
    );
    fn maxlen(vm: &mut Vm, t: Value, s: bool) -> Res {
        let o = buf_of(vm, t, s)?;
        let b = o.buf();
        Ok(Value::from(if b.detached { 0 } else { b.max.unwrap_or(b.data.len()) }))
    }
    vm.getter(
        p,
        "maxByteLength",
        if shared { |vm, t, _| maxlen(vm, t, true) } else { |vm, t, _| maxlen(vm, t, false) },
    );
    tag(vm, p, name);
}
/// Detaches a buffer and returns its bytes.
pub fn detach(o: Obj) -> Vec<u8> {
    let b = o.buf();
    if b.lent {
        return b.data.clone();
    }
    b.detached = true;
    std::mem::take(&mut b.data)
}

/// Throws if `b` is an immutable buffer.
fn writable(vm: &mut Vm, b: Obj) -> Res<()> {
    if b.buf().fixed {
        return vm.type_err("Cannot modify an immutable ArrayBuffer");
    }
    Ok(())
}
/// Like `this`, for operations that write to the array.
pub(super) fn this_mut(vm: &mut Vm, t: Value) -> Res<(Obj, usize)> {
    let r = this(vm, t)?;
    writable(vm, r.0.typed().buf)?;
    Ok(r)
}
pub(super) fn this(vm: &mut Vm, t: Value) -> Res<(Obj, usize)> {
    let Some(o) = t.to_obj().filter(|o| o.class == Class::Typed) else {
        return vm.type_err("this is not a typed array.");
    };
    match o.typed_len() {
        Some(n) => Ok((o, n)),
        None => vm.type_err("Cannot perform the operation on a detached ArrayBuffer"),
    }
}
fn default_ctor(vm: &Vm, ty: Ty) -> Obj {
    vm.intr.typed[ty as usize]
}
fn create(vm: &mut Vm, c: Obj, args: &[Value], min: Option<usize>) -> Res<Obj> {
    let r = vm.construct(Value::obj(c), args, None)?;
    let (r, n) = if min.is_some() { this_mut(vm, r)? } else { this(vm, r)? };
    if min.is_some_and(|m| n < m) {
        return vm.type_err("Derived typed array is too small");
    }
    Ok(r)
}
fn species_create(vm: &mut Vm, o: Obj, args: &[Value], min: Option<usize>) -> Res<Obj> {
    let ty = o.typed().ty;
    let d = default_ctor(vm, ty);
    let c = vm.species(o, d)?;
    let r = create(vm, c, args, min)?;
    if r.typed().ty.is_big() != ty.is_big() {
        return vm.type_err("Content type mismatch between typed arrays");
    }
    Ok(r)
}
fn same(vm: &mut Vm, ty: Ty, n: usize) -> Res<Obj> {
    let c = default_ctor(vm, ty);
    create(vm, c, &[Value::from(n)], None)
}
fn func(vm: &mut Vm, f: Value) -> Res<()> {
    if vm.is_callable(f) {
        return Ok(());
    }
    let m = format!("{} is not a function", vm.inspect(f));
    vm.type_err(&m)
}

fn construct(vm: &mut Vm, x: &[Value], ty: Ty) -> Res {
    let nt = vm.nt;
    if nt.is_undef() {
        return vm.type_err("Typed array constructors require 'new'");
    }
    let pi = [
        P::Typed0,
        P::Typed1,
        P::Typed2,
        P::Typed3,
        P::Typed4,
        P::Typed5,
        P::Typed6,
        P::Typed7,
        P::Typed8,
        P::Typed9,
        P::Typed10,
        P::Typed11,
    ][ty as usize];
    let sz = ty.size();
    let Some(s) = arg(x, 0).to_obj() else {
        let n = vm.to_index(arg(x, 0))?;
        let pr = vm.proto_from_ctor(nt, pi)?;
        if n > 0x7FFF_FFFF / sz {
            return vm.range_err("Invalid typed array length");
        }
        let d = zeros(vm, n * sz)?;
        let b = new_buffer(vm, d);
        return Ok(Value::obj(mk(vm, pr, ty, b, 0, Some(n))));
    };
    let pr = vm.proto_from_ctor(nt, pi)?;
    if s.class == Class::ArrayBuffer {
        let off = vm.to_index(arg(x, 1))?;
        if off % sz != 0 {
            let m = format!("start offset of {} should be a multiple of {sz}", TYS[ty as usize].1);
            return vm.range_err(&m);
        }
        let len = if arg(x, 2).is_undef() { None } else { Some(vm.to_index(x[2])?) };
        let b = s.buf();
        if b.detached {
            return vm.type_err("Cannot construct a typed array on a detached ArrayBuffer");
        }
        let n = b.data.len();
        let len = match len {
            Some(l) => {
                if off + l * sz > n {
                    let m = format!("Invalid typed array length: {l}");
                    return vm.range_err(&m);
                }
                Some(l)
            }
            None if b.max.is_some() => {
                if off > n {
                    return vm.range_err("Start offset is outside the bounds of the buffer");
                }
                None
            }
            None => {
                if n % sz != 0 {
                    let m = format!("byte length of {} should be a multiple of {sz}", TYS[ty as usize].1);
                    return vm.range_err(&m);
                }
                if off > n {
                    return vm.range_err("Start offset is outside the bounds of the buffer");
                }
                Some((n - off) / sz)
            }
        };
        return Ok(Value::obj(mk(vm, pr, ty, s, off, len)));
    }
    if s.class == Class::Typed {
        let Some(n) = s.typed_len() else { return vm.type_err("Cannot construct a typed array from a detached one") };
        let st = s.typed();
        if st.ty.is_big() != ty.is_big() {
            return vm.type_err("Cannot mix BigInt and other types, use explicit conversions");
        }
        let mut d = zeros(vm, n * sz)?;
        if st.ty == ty {
            d.copy_from_slice(&st.buf.buf().data[st.off..st.off + n * sz]);
        } else {
            for i in 0..n {
                let v = at(vm, s, i);
                let e = enc(vm, ty, v)?;
                d[i * sz..(i + 1) * sz].copy_from_slice(&e[..sz]);
            }
        }
        let b = new_buffer(vm, d);
        return Ok(Value::obj(mk(vm, pr, ty, b, 0, Some(n))));
    }
    let k = vm.sym.iterator.key;
    let f = vm.get_method(x[0], k)?;
    let items = if !f.is_undef() && !vm.plain_array(x[0]) {
        let it = vm.iter_from(x[0], f)?;
        let mut v = RVec::new();
        while let Some(y) = vm.iter_step(it)? {
            v.push(y);
        }
        v
    } else {
        vm.list_from(x[0])?
    };
    let n = items.len();
    let d = zeros(vm, n * sz)?;
    let b = new_buffer(vm, d);
    let o = mk(vm, pr, ty, b, 0, Some(n));
    for i in 0..n {
        set_elem(vm, o, i, items[i])?;
    }
    Ok(Value::obj(o))
}
fn cmp_num(a1: Value, b: Value) -> std::cmp::Ordering {
    if a1.is_big() {
        return a1.as_big().cmp(&b.as_big());
    }
    let (x, y) = (a1.as_num(), b.as_num());
    if x != x || y != y {
        return (x != x).cmp(&(y != y));
    }
    if x == 0.0 && y == 0.0 {
        return y.is_sign_negative().cmp(&x.is_sign_negative());
    }
    x.partial_cmp(&y).unwrap()
}
fn sorted(vm: &mut Vm, o: Obj, n: usize, f: Value) -> Res<RVec> {
    let mut v = RVec::from((0..n).map(|i| at(vm, o, i)).collect());
    if f.is_undef() {
        v.sort_by(|x, y| cmp_num(*x, *y));
        return Ok(v);
    }
    array::merge_sort(vm, &mut v, f)?;
    Ok(v)
}
fn finds(vm: &mut Vm, t: Value, x: &[Value], last: bool, idx: bool) -> Res {
    let (o, n) = this(vm, t)?;
    func(vm, arg(x, 0))?;
    for k in 0..n {
        let i = if last { n - 1 - k } else { k };
        let v = at(vm, o, i);
        if vm.call(x[0], arg(x, 1), &[v, Value::from(i), t])?.truthy() {
            return Ok(if idx { Value::from(i) } else { v });
        }
    }
    Ok(if idx { Value::int(-1) } else { Value::UNDEF })
}
fn reduce(vm: &mut Vm, t: Value, x: &[Value], right: bool) -> Res {
    let (o, n) = this(vm, t)?;
    func(vm, arg(x, 0))?;
    let mut k = 0;
    let ix = |k: usize| if right { n - 1 - k } else { k };
    let mut acc = if x.len() > 1 {
        x[1]
    } else {
        if n == 0 {
            return vm.type_err("Reduce of empty array with no initial value");
        }
        k = 1;
        at(vm, o, ix(0))
    };
    while k < n {
        let i = ix(k);
        let v = at(vm, o, i);
        acc = vm.call(x[0], Value::UNDEF, &[acc, v, Value::from(i), t])?;
        k += 1;
    }
    Ok(acc)
}
/// Copies `src` elements into `d` starting at `off`.
fn set(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    let Some(d) = t.to_obj().filter(|o| o.class == Class::Typed) else {
        return vm.type_err("this is not a typed array.");
    };
    writable(vm, d.typed().buf)?;
    let off = vm.to_integer(arg(x, 1))?;
    if off < 0.0 {
        return vm.range_err("offset is out of bounds");
    }
    let Some(n) = d.typed_len() else {
        return vm.type_err("Cannot perform %TypedArray%.prototype.set on a detached ArrayBuffer");
    };
    if let Some(s) = arg(x, 0).to_obj().filter(|s| s.class == Class::Typed) {
        let Some(m) = s.typed_len() else { return vm.type_err("Source typed array is detached") };
        if s.typed().ty.is_big() != d.typed().ty.is_big() {
            return vm.type_err("Cannot mix BigInt and other types, use explicit conversions");
        }
        if off + m as f64 > n as f64 {
            return vm.range_err("offset is out of bounds");
        }
        let off = off as usize;
        let (st, dt) = (s.typed(), d.typed());
        let sz = dt.ty.size();
        if st.ty == dt.ty {
            let b = st.buf.buf().data[st.off..st.off + m * sz].to_vec();
            let a1 = dt.off + off * sz;
            dt.buf.buf().data[a1..a1 + b.len()].copy_from_slice(&b);
            return Ok(Value::UNDEF);
        }
        let v: Vec<Value> = (0..m).map(|i| at(vm, s, i)).collect();
        for (i, y) in v.into_iter().enumerate() {
            let e = enc(vm, dt.ty, y)?;
            put(d, off + i, &e);
        }
        return Ok(Value::UNDEF);
    }
    let s = vm.to_object(arg(x, 0))?;
    let m = vm.length_of(s)?;
    if off + m > n as f64 {
        return vm.range_err("offset is out of bounds");
    }
    for i in 0..m as usize {
        let v = vm.get(s, PropKey::index(i as u32))?;
        set_elem(vm, d, off as usize + i, v)?;
    }
    Ok(Value::UNDEF)
}
fn proto(vm: &mut Vm) {
    let p = vm.protos[P::TypedArray as usize];
    vm.method(p, "at", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        let i = vm.to_integer(arg(x, 0))?;
        let i = if i < 0.0 { n as f64 + i } else { i };
        if i < 0.0 || i >= n as f64 {
            return Ok(Value::UNDEF);
        }
        Ok(at(vm, o, i as usize))
    });
    fn view(vm: &mut Vm, t: Value) -> Res<Obj> {
        match t.to_obj().filter(|o| o.class == Class::Typed) {
            Some(o) => Ok(o),
            None => vm.type_err("this is not a typed array."),
        }
    }
    vm.getter(p, "buffer", |vm, t, _| Ok(Value::obj(view(vm, t)?.typed().buf)));
    vm.getter(p, "byteLength", |vm, t, _| {
        let o = view(vm, t)?;
        Ok(Value::from(o.typed_len().unwrap_or(0) * o.typed().ty.size()))
    });
    vm.getter(p, "byteOffset", |vm, t, _| {
        let o = view(vm, t)?;
        Ok(Value::from(if o.typed_len().is_some() { o.typed().off } else { 0 }))
    });
    vm.getter(p, "length", |vm, t, _| Ok(Value::from(view(vm, t)?.typed_len().unwrap_or(0))));
    vm.method(p, "copyWithin", 2, |vm, t, x| {
        let (o, n) = this_mut(vm, t)?;
        let l = n as f64;
        let (to, from, end) =
            (vm.rel_index(arg(x, 0), l, 0.0)?, vm.rel_index(arg(x, 1), l, 0.0)?, vm.rel_index(arg(x, 2), l, l)?);
        let c = (end - from).min(l - to);
        if c > 0.0 {
            let Some(n) = o.typed_len() else {
                return vm.type_err("Cannot perform copyWithin on a detached ArrayBuffer");
            };
            let (to, from) = (to as usize, from as usize);
            let c = (c as usize).min(n.saturating_sub(from)).min(n.saturating_sub(to));
            let td = o.typed();
            let s = td.ty.size();
            if c > 0 {
                td.buf.buf().data.copy_within(td.off + from * s..td.off + (from + c) * s, td.off + to * s);
            }
        }
        Ok(t)
    });
    vm.method(p, "every", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        func(vm, arg(x, 0))?;
        for i in 0..n {
            let v = at(vm, o, i);
            if !vm.call(x[0], arg(x, 1), &[v, Value::from(i), t])?.truthy() {
                return Ok(Value::FALSE);
            }
        }
        Ok(Value::TRUE)
    });
    vm.method(p, "some", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        func(vm, arg(x, 0))?;
        for i in 0..n {
            let v = at(vm, o, i);
            if vm.call(x[0], arg(x, 1), &[v, Value::from(i), t])?.truthy() {
                return Ok(Value::TRUE);
            }
        }
        Ok(Value::FALSE)
    });
    vm.method(p, "forEach", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        func(vm, arg(x, 0))?;
        for i in 0..n {
            let v = at(vm, o, i);
            vm.call(x[0], arg(x, 1), &[v, Value::from(i), t])?;
        }
        Ok(Value::UNDEF)
    });
    vm.method(p, "fill", 1, |vm, t, x| {
        let (o, n) = this_mut(vm, t)?;
        let e = enc(vm, o.typed().ty, arg(x, 0))?;
        let (b, f) = (vm.rel_index(arg(x, 1), n as f64, 0.0)?, vm.rel_index(arg(x, 2), n as f64, n as f64)?);
        let Some(m) = o.typed_len() else { return vm.type_err("Cannot perform fill on a detached ArrayBuffer") };
        for i in b as usize..(f as usize).min(m) {
            put(o, i, &e);
        }
        Ok(t)
    });
    vm.method(p, "filter", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        func(vm, arg(x, 0))?;
        let mut k = RVec::new();
        for i in 0..n {
            let v = at(vm, o, i);
            if vm.call(x[0], arg(x, 1), &[v, Value::from(i), t])?.truthy() {
                k.push(v);
            }
        }
        let r = species_create(vm, o, &[Value::from(k.len())], Some(k.len()))?;
        for i in 0..k.len() {
            set_elem(vm, r, i, k[i])?;
        }
        Ok(Value::obj(r))
    });
    vm.method(p, "find", 1, |vm, t, x| finds(vm, t, x, false, false));
    vm.method(p, "findIndex", 1, |vm, t, x| finds(vm, t, x, false, true));
    vm.method(p, "findLast", 1, |vm, t, x| finds(vm, t, x, true, false));
    vm.method(p, "findLastIndex", 1, |vm, t, x| finds(vm, t, x, true, true));
    vm.method(p, "includes", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        if n == 0 {
            return Ok(Value::FALSE);
        }
        let b = vm.rel_index(arg(x, 1), n as f64, 0.0)? as usize;
        for i in b..n {
            let v = at(vm, o, i);
            if Vm::same_value_zero(v, arg(x, 0)) {
                return Ok(Value::TRUE);
            }
        }
        Ok(Value::FALSE)
    });
    vm.method(p, "indexOf", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        if n == 0 {
            return Ok(Value::int(-1));
        }
        let b = vm.rel_index(arg(x, 1), n as f64, 0.0)? as usize;
        for i in b..n {
            if let Some(v) = get_elem(vm, o, i) {
                if Vm::strict_eq(v, arg(x, 0)) {
                    return Ok(Value::from(i));
                }
            }
        }
        Ok(Value::int(-1))
    });
    vm.method(p, "lastIndexOf", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        if n == 0 {
            return Ok(Value::int(-1));
        }
        let f = if x.len() > 1 { vm.to_integer(x[1])? } else { n as f64 - 1.0 };
        let mut i = if f < 0.0 { n as f64 + f } else { f.min(n as f64 - 1.0) };
        while i >= 0.0 {
            if let Some(v) = get_elem(vm, o, i as usize) {
                if Vm::strict_eq(v, arg(x, 0)) {
                    return Ok(Value::num(i));
                }
            }
            i -= 1.0;
        }
        Ok(Value::int(-1))
    });
    vm.method(p, "join", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        let sep: Vec<u16> = if arg(x, 0).is_undef() { vec![44] } else { vm.to_str(x[0])?.view().iter().collect() };
        let mut s = vec![];
        for i in 0..n {
            if i > 0 {
                s.extend_from_slice(&sep);
            }
            let v = at(vm, o, i);
            if !v.is_undef() {
                s.extend(vm.to_str(v)?.view().iter());
            }
        }
        Ok(vm.str16(s))
    });
    vm.method(p, "map", 1, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        func(vm, arg(x, 0))?;
        let r = species_create(vm, o, &[Value::from(n)], Some(n))?;
        for i in 0..n {
            let v = at(vm, o, i);
            let y = vm.call(x[0], arg(x, 1), &[v, Value::from(i), t])?;
            set_elem(vm, r, i, y)?;
        }
        Ok(Value::obj(r))
    });
    vm.method(p, "reduce", 1, |vm, t, x| reduce(vm, t, x, false));
    vm.method(p, "reduceRight", 1, |vm, t, x| reduce(vm, t, x, true));
    vm.method(p, "reverse", 0, |vm, t, _| {
        let (o, n) = this_mut(vm, t)?;
        let td = o.typed();
        let s = td.ty.size();
        let d = &mut td.buf.buf().data[td.off..td.off + n * s];
        for i in 0..n / 2 {
            for k in 0..s {
                d.swap(i * s + k, (n - 1 - i) * s + k);
            }
        }
        Ok(t)
    });
    vm.method(p, "toReversed", 0, |vm, t, _| {
        let (o, n) = this(vm, t)?;
        let r = same(vm, o.typed().ty, n)?;
        for i in 0..n {
            let v = at(vm, o, n - 1 - i);
            set_elem(vm, r, i, v)?;
        }
        Ok(Value::obj(r))
    });
    vm.method(p, "set", 1, set);
    vm.method(p, "slice", 2, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        let (b, e) =
            (vm.rel_index(arg(x, 0), n as f64, 0.0)? as usize, vm.rel_index(arg(x, 1), n as f64, n as f64)? as usize);
        let c = e.saturating_sub(b);
        let r = species_create(vm, o, &[Value::from(c)], Some(c))?;
        if c > 0 {
            let Some(m) = o.typed_len() else { return vm.type_err("Cannot perform slice on a detached ArrayBuffer") };
            let e = e.min(m);
            let (st, dt) = (o.typed(), r.typed());
            if st.ty == dt.ty {
                let s = st.ty.size();
                for k in 0..e.saturating_sub(b) * s {
                    let v = st.buf.buf().data[st.off + b * s + k];
                    let d = &mut dt.buf.buf().data;
                    if dt.off + k < d.len() {
                        d[dt.off + k] = v;
                    }
                }
            } else {
                for i in b..e {
                    let v = at(vm, o, i);
                    set_elem(vm, r, i - b, v)?;
                }
            }
        }
        Ok(Value::obj(r))
    });
    vm.method(p, "sort", 1, |vm, t, x| {
        if !arg(x, 0).is_undef() {
            func(vm, x[0])?;
        }
        let (o, n) = this_mut(vm, t)?;
        let v = sorted(vm, o, n, arg(x, 0))?;
        for i in 0..n {
            set_elem(vm, o, i, v[i])?;
        }
        Ok(t)
    });
    vm.method(p, "toSorted", 1, |vm, t, x| {
        if !arg(x, 0).is_undef() {
            func(vm, x[0])?;
        }
        let (o, n) = this(vm, t)?;
        let r = same(vm, o.typed().ty, n)?;
        let v = sorted(vm, o, n, arg(x, 0))?;
        for i in 0..n {
            set_elem(vm, r, i, v[i])?;
        }
        Ok(Value::obj(r))
    });
    vm.method(p, "subarray", 2, |vm, t, x| {
        let Some(o) = t.to_obj().filter(|o| o.class == Class::Typed) else {
            return vm.type_err("this is not a typed array.");
        };
        let n = o.typed_len().unwrap_or(0) as f64;
        let b = vm.rel_index(arg(x, 0), n, 0.0)?;
        let td = o.typed();
        let off = Value::from(td.off + b as usize * td.ty.size());
        if td.len.is_none() && arg(x, 1).is_undef() {
            return Ok(Value::obj(species_create(vm, o, &[Value::obj(td.buf), off], None)?));
        }
        let e = vm.rel_index(arg(x, 1), n, n)?;
        Ok(Value::obj(species_create(vm, o, &[Value::obj(td.buf), off, Value::num((e - b).max(0.0))], None)?))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, _| {
        let (o, n) = this(vm, t)?;
        let mut s = vec![];
        for i in 0..n {
            if i > 0 {
                s.push(44);
            }
            let v = at(vm, o, i);
            if !v.is_undef() {
                let k = vm.intern("toLocaleString");
                let r = vm.invoke(v, k, &[])?;
                s.extend(vm.to_str(r)?.view().iter());
            }
        }
        Ok(vm.str16(s))
    });
    vm.method(p, "with", 2, |vm, t, x| {
        let (o, n) = this(vm, t)?;
        let i = vm.to_integer(arg(x, 0))?;
        let i = if i < 0.0 { n as f64 + i } else { i };
        let v = if o.typed().ty.is_big() {
            let b = vm.to_big(arg(x, 1))?;
            vm.new_big(b)
        } else {
            Value::num(vm.to_num(arg(x, 1))?)
        };
        if i < 0.0 || !o.typed_len().is_some_and(|m| i < m as f64) {
            return vm.range_err("Invalid typed array index");
        }
        let r = same(vm, o.typed().ty, n)?;
        for k in 0..n {
            let y = if k as f64 == i { v } else { at(vm, o, k) };
            set_elem(vm, r, k, y)?;
        }
        Ok(Value::obj(r))
    });
    vm.method(p, "keys", 0, |vm, t, _| {
        this(vm, t)?;
        Ok(iterator::new_iter(vm, P::ArrayIter, 0, t, vec![]))
    });
    vm.method(p, "entries", 0, |vm, t, _| {
        this(vm, t)?;
        Ok(iterator::new_iter(vm, P::ArrayIter, 2, t, vec![]))
    });
    let v = vm.method(p, "values", 0, |vm, t, _| {
        this(vm, t)?;
        Ok(iterator::new_iter(vm, P::ArrayIter, 1, t, vec![]))
    });
    let k = vm.sym.iterator.key;
    vm.define(p, k, Value::obj(v), WC);
    let ap = vm.protos[P::Array as usize];
    if let Some(Prop::Data(f, _)) = vm.own_raw(ap, a::to_string) {
        vm.define(p, a::to_string, f, WC);
    }
    let k = vm.sym.to_string_tag.key;
    vm.accessor(
        p,
        k,
        Some(|vm, t, _| {
            Ok(match t.to_obj().filter(|o| o.class == Class::Typed) {
                Some(o) => vm.str(TYS[o.typed().ty as usize].1),
                None => Value::UNDEF,
            })
        }),
        None,
    );
}
fn data_view(vm: &mut Vm) {
    ctor(
        vm,
        "DataView",
        1,
        |vm, _, x| {
            let nt = vm.nt;
            if nt.is_undef() {
                return vm.type_err("Constructor DataView requires 'new'");
            }
            let Some(b) = arg(x, 0).to_obj().filter(|o| o.class == Class::ArrayBuffer) else {
                return vm.type_err("First argument to DataView constructor must be an ArrayBuffer");
            };
            let off = vm.to_index(arg(x, 1))?;
            if b.buf().detached {
                return vm.type_err("Cannot construct a DataView on a detached ArrayBuffer");
            }
            if off > b.buf().data.len() {
                return vm.range_err("Start offset is outside the bounds of the buffer");
            }
            let len = if arg(x, 2).is_undef() {
                if b.buf().max.is_some() {
                    None
                } else {
                    Some(b.buf().data.len() - off)
                }
            } else {
                Some(vm.to_index(x[2])?)
            };
            if len.is_some_and(|l| off + l > b.buf().data.len()) {
                return vm.range_err("Invalid DataView length");
            }
            let pr = vm.proto_from_ctor(nt, P::DataView)?;
            if b.buf().detached {
                return vm.type_err("Cannot construct a DataView on a detached ArrayBuffer");
            }
            if off + len.unwrap_or(0) > b.buf().data.len() {
                return vm.range_err("Invalid DataView length");
            }
            Ok(Value::obj(vm.new_obj_with(
                Some(pr),
                Class::DataView,
                Internal::Typed(Box::new(Typed { ty: Ty::U8, buf: b, off, len })),
            )))
        },
        P::DataView,
    );
    let p = vm.protos[P::DataView as usize];
    fn dv(vm: &mut Vm, t: Value) -> Res<Obj> {
        match t.to_obj().filter(|o| o.class == Class::DataView) {
            Some(o) => Ok(o),
            None => vm.type_err("DataView method called on incompatible receiver"),
        }
    }
    fn live(vm: &mut Vm, o: Obj) -> Res<usize> {
        match o.typed_len() {
            Some(n) => Ok(n),
            None => vm.type_err("Cannot perform DataView method on a detached or out-of-bounds ArrayBuffer"),
        }
    }
    vm.getter(p, "buffer", |vm, t, _| Ok(Value::obj(dv(vm, t)?.typed().buf)));
    vm.getter(p, "byteLength", |vm, t, _| {
        let o = dv(vm, t)?;
        Ok(Value::from(o.typed_len().unwrap_or(0)))
    });
    vm.getter(p, "byteOffset", |vm, t, _| {
        let o = dv(vm, t)?;
        Ok(Value::from(if o.typed_len().is_some() { o.typed().off } else { 0 }))
    });
    fn gt(vm: &mut Vm, t: Value, x: &[Value], ty: Ty) -> Res {
        let o = dv(vm, t)?;
        let i = vm.to_index(arg(x, 0))?;
        let le = arg(x, 1).truthy();
        let n = live(vm, o)?;
        let s = ty.size();
        if i + s > n {
            return vm.range_err("Offset is outside the bounds of the DataView");
        }
        let d = o.typed();
        let mut b = d.buf.buf().data[d.off + i..d.off + i + s].to_vec();
        if !le {
            b.reverse();
        }
        Ok(dec(vm, ty, &b))
    }
    fn st(vm: &mut Vm, t: Value, x: &[Value], ty: Ty) -> Res {
        let o = dv(vm, t)?;
        writable(vm, o.typed().buf)?;
        let i = vm.to_index(arg(x, 0))?;
        let mut b = enc(vm, ty, arg(x, 1))?;
        let le = arg(x, 2).truthy();
        let n = live(vm, o)?;
        let s = ty.size();
        if i + s > n {
            return vm.range_err("Offset is outside the bounds of the DataView");
        }
        if !le {
            b[..s].reverse();
        }
        let d = o.typed();
        d.buf.buf().data[d.off + i..d.off + i + s].copy_from_slice(&b[..s]);
        Ok(Value::UNDEF)
    }
    macro_rules! acc { ($($n:literal $t:expr),*) => { $(vm.method(p, concat!("get", $n), 1, |vm, t, x| gt(vm, t, x, $t)); vm.method(p, concat!("set", $n), 2, |vm, t, x| st(vm, t, x, $t));)* }; }
    acc!("Int8" Ty::I8, "Uint8" Ty::U8, "Int16" Ty::I16, "Uint16" Ty::U16, "Int32" Ty::I32, "Uint32" Ty::U32, "Float16" Ty::F16, "Float32" Ty::F32, "Float64" Ty::F64, "BigInt64" Ty::I64, "BigUint64" Ty::U64);
    tag(vm, p, "DataView");
}
fn hexes(vm: &mut Vm, u8c: Obj, p: Obj) {
    fn u8t(vm: &mut Vm, t: Value) -> Res<Obj> {
        match t.to_obj().filter(|o| o.class == Class::Typed && o.typed().ty == Ty::U8) {
            Some(o) => Ok(o),
            None => vm.type_err("this is not a Uint8Array"),
        }
    }
    fn syn<T>(vm: &mut Vm, m: &str) -> Res<T> {
        Err(vm.new_error(P::SyntaxError, m))
    }
    /// Decodes whole chunks up to `max` bytes; returns (chars read, bytes, failed).
    fn unhex(v: View, max: usize) -> (usize, Vec<u8>, bool) {
        let d = |i: usize| char::from_u32(v.at(i) as u32).and_then(|c| c.to_digit(16));
        let (mut o, mut i) = (vec![], 0);
        while i < v.len() && o.len() < max {
            match (d(i), d(i + 1)) {
                (Some(a), Some(b)) => o.push((a * 16 + b) as u8),
                _ => return (i, o, true),
            }
            i += 2;
        }
        (i, o, false)
    }
    fn unb64(v: View, url: bool, last: u8, max: usize) -> (usize, Vec<u8>, bool) {
        let (mut o, mut rd, mut ch, mut n, mut i): (Vec<u8>, usize, u32, usize, usize) = (vec![], 0, 0, 0, 0);
        if max == 0 {
            return (0, o, false);
        }
        let ws = |mut i: usize| {
            while i < v.len() && matches!(v.at(i), 9 | 10 | 12 | 13 | 32) {
                i += 1;
            }
            i
        };
        loop {
            i = ws(i);
            if i == v.len() {
                if n > 0 {
                    if last == 2 {
                        return (rd, o, false);
                    }
                    if last == 1 || n == 1 {
                        return (rd, o, true);
                    }
                    ch <<= 6 * (4 - n);
                    let b = ch.to_be_bytes();
                    o.extend_from_slice(&b[1..n]);
                }
                return (v.len(), o, false);
            }
            let c = v.at(i);
            i += 1;
            if c == 61 {
                if n < 2 {
                    return (rd, o, true);
                }
                i = ws(i);
                if n == 2 {
                    if i == v.len() {
                        return (rd, o, last != 2);
                    }
                    if v.at(i) == 61 {
                        i = ws(i + 1);
                    } else {
                        return (rd, o, true);
                    }
                }
                if i < v.len() {
                    return (rd, o, true);
                }
                if last == 1 && ch & ((1 << (6 * n - 8 * (n - 1))) - 1) != 0 {
                    return (rd, o, true);
                }
                ch <<= 6 * (4 - n);
                o.extend_from_slice(&ch.to_be_bytes()[1..n]);
                return (v.len(), o, false);
            }
            let k = match c {
                65..=90 => c - 65,
                97..=122 => c - 71,
                48..=57 => c + 4,
                43 if !url => 62,
                47 if !url => 63,
                45 if url => 62,
                95 if url => 63,
                _ => return (rd, o, true),
            };
            let rem = max - o.len();
            if rem == 1 && n == 2 || rem == 2 && n == 3 {
                return (rd, o, false);
            }
            ch = ch << 6 | k as u32;
            n += 1;
            if n == 4 {
                o.extend_from_slice(&ch.to_be_bytes()[1..]);
                ch = 0;
                n = 0;
                rd = i;
                if o.len() >= max {
                    return (rd, o, false);
                }
            }
        }
    }
    fn opts(vm: &mut Vm, v: Value) -> Res<(bool, u8)> {
        if v.is_undef() {
            return Ok((false, 0));
        }
        let Some(o) = v.to_obj() else { return vm.type_err("options must be an object") };
        let al = vm.get_str(o, "alphabet")?;
        let url = if al.is_undef() {
            false
        } else if al.is_str() {
            match &*al.as_str().to_rust() {
                "base64" => false,
                "base64url" => true,
                _ => return vm.type_err("Invalid alphabet"),
            }
        } else {
            return vm.type_err("Invalid alphabet");
        };
        let l = vm.get_str(o, "lastChunkHandling")?;
        Ok((
            url,
            if l.is_undef() {
                0
            } else if l.is_str() {
                match &*l.as_str().to_rust() {
                    "loose" => 0,
                    "strict" => 1,
                    "stop-before-partial" => 2,
                    _ => return vm.type_err("Invalid lastChunkHandling"),
                }
            } else {
                return vm.type_err("Invalid lastChunkHandling");
            },
        ))
    }
    vm.method(u8c, "fromHex", 1, |vm, _, x| {
        if !arg(x, 0).is_str() {
            return vm.type_err("fromHex requires a string");
        }
        let s = x[0].as_str();
        if s.len() % 2 != 0 {
            return syn(vm, "Hex string must have an even length");
        }
        let (_, b, e) = unhex(s.view(), usize::MAX);
        if e {
            return syn(vm, "Invalid hex string");
        }
        Ok(Value::obj(new_typed(vm, Ty::U8, b)))
    });
    vm.method(u8c, "fromBase64", 1, |vm, _, x| {
        if !arg(x, 0).is_str() {
            return vm.type_err("fromBase64 requires a string");
        }
        let (u, l) = opts(vm, arg(x, 1))?;
        let (_, b, e) = unb64(x[0].as_str().view(), u, l, usize::MAX);
        if e {
            return syn(vm, "Invalid base64 string");
        }
        Ok(Value::obj(new_typed(vm, Ty::U8, b)))
    });
    fn res(vm: &mut Vm, r: usize, w: usize) -> Value {
        let o = vm.new_object();
        for (n, v) in [("read", r), ("written", w)] {
            let k = vm.intern(n);
            vm.add_prop(o, k, Value::from(v), WEC);
        }
        Value::obj(o)
    }
    fn write(o: Obj, b: &[u8]) {
        let t = o.typed();
        t.buf.buf().data[t.off..t.off + b.len()].copy_from_slice(b);
    }
    vm.method(p, "setFromHex", 1, |vm, t, x| {
        let o = u8t(vm, t)?;
        writable(vm, o.typed().buf)?;
        if !arg(x, 0).is_str() {
            return vm.type_err("setFromHex requires a string");
        }
        let (_, n) = this(vm, t)?;
        let s = x[0].as_str();
        if s.len() % 2 != 0 {
            return syn(vm, "Hex string must have an even length");
        }
        let (r, b, e) = unhex(s.view(), n);
        write(o, &b);
        if e {
            return syn(vm, "Invalid hex string");
        }
        Ok(res(vm, r, b.len()))
    });
    vm.method(p, "setFromBase64", 1, |vm, t, x| {
        let o = u8t(vm, t)?;
        writable(vm, o.typed().buf)?;
        if !arg(x, 0).is_str() {
            return vm.type_err("setFromBase64 requires a string");
        }
        let (u, l) = opts(vm, arg(x, 1))?;
        let (_, n) = this(vm, t)?;
        let (r, b, e) = unb64(x[0].as_str().view(), u, l, n);
        write(o, &b);
        if e {
            return syn(vm, "Invalid base64 string");
        }
        Ok(res(vm, r, b.len()))
    });
    vm.method(p, "toHex", 0, |vm, t, _| {
        u8t(vm, t)?;
        this(vm, t)?;
        let s: String = bytes_of(t).unwrap().iter().map(|b| format!("{b:02x}")).collect();
        Ok(vm.str(&s))
    });
    vm.method(p, "toBase64", 0, |vm, t, x| {
        u8t(vm, t)?;
        let (url, _) = if let Some(o) = arg(x, 0).to_obj() {
            let al = vm.get_str(o, "alphabet")?;
            let w = vm.new_object();
            let k = vm.intern("alphabet");
            vm.define(w, k, al, WEC);
            opts(vm, Value::obj(w))?
        } else {
            opts(vm, arg(x, 0))?
        };
        let omit = if let Some(o) = arg(x, 0).to_obj() { vm.get_str(o, "omitPadding")?.truthy() } else { false };
        this(vm, t)?;
        let s = base64(&bytes_of(t).unwrap(), url, !omit);
        Ok(vm.str(&s))
    });
}
pub fn base64(b: &[u8], url: bool, pad: bool) -> String {
    let al: &[u8] = if url {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
    } else {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
    };
    let mut o = String::with_capacity(b.len() * 4 / 3 + 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                o.push(al[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else if pad {
                o.push('=');
            }
        }
    }
    o
}
pub fn init(vm: &mut Vm) {
    buffers(vm, false);
    buffers(vm, true);
    let tp = vm.protos[P::TypedArray as usize];
    let tc = ctor_with(
        vm,
        "TypedArray",
        0,
        |vm, _, _| vm.type_err("Abstract class TypedArray not directly constructable"),
        tp,
    );
    species_getter(vm, tc);
    vm.method(tc, "of", 0, |vm, t, x| {
        if !vm.is_ctor(t) {
            return vm.type_err("this is not a constructor");
        }
        let r = create(vm, t.as_obj(), &[Value::from(x.len())], Some(x.len()))?;
        for (i, v) in x.iter().enumerate() {
            vm.put(r, PropKey::index(i as u32), *v)?;
        }
        Ok(Value::obj(r))
    });
    vm.method(tc, "from", 1, |vm, t, x| {
        if !vm.is_ctor(t) {
            return vm.type_err("this is not a constructor");
        }
        let f = arg(x, 1);
        if !f.is_undef() {
            func(vm, f)?;
        }
        let k = vm.sym.iterator.key;
        let m = vm.get_method(arg(x, 0), k)?;
        if !m.is_undef() {
            let it = vm.iter_from(x[0], m)?;
            let mut v = RVec::new();
            while let Some(y) = vm.iter_step(it)? {
                v.push(y);
            }
            let r = create(vm, t.as_obj(), &[Value::from(v.len())], Some(v.len()))?;
            for i in 0..v.len() {
                let y = if f.is_undef() { v[i] } else { vm.call(f, arg(x, 2), &[v[i], Value::from(i)])? };
                vm.put(r, PropKey::index(i as u32), y)?;
            }
            return Ok(Value::obj(r));
        }
        let s = vm.to_object(x[0])?;
        let n = vm.length_of(s)? as usize;
        let r = create(vm, t.as_obj(), &[Value::from(n)], Some(n))?;
        for i in 0..n {
            let k = PropKey::index(i as u32);
            let mut y = vm.get(s, k)?;
            if !f.is_undef() {
                y = vm.call(f, arg(x, 2), &[y, Value::from(i)])?;
            }
            vm.put(r, k, y)?;
        }
        Ok(Value::obj(r))
    });
    proto(vm);
    let fs: [NativeFn; 12] = [
        |vm, _, x| construct(vm, x, Ty::I8),
        |vm, _, x| construct(vm, x, Ty::U8),
        |vm, _, x| construct(vm, x, Ty::U8C),
        |vm, _, x| construct(vm, x, Ty::I16),
        |vm, _, x| construct(vm, x, Ty::U16),
        |vm, _, x| construct(vm, x, Ty::I32),
        |vm, _, x| construct(vm, x, Ty::U32),
        |vm, _, x| construct(vm, x, Ty::F16),
        |vm, _, x| construct(vm, x, Ty::F32),
        |vm, _, x| construct(vm, x, Ty::F64),
        |vm, _, x| construct(vm, x, Ty::I64),
        |vm, _, x| construct(vm, x, Ty::U64),
    ];
    for (i, (ty, n)) in TYS.iter().enumerate() {
        let p = vm.new_obj_with(Some(tp), Class::Object, Internal::None);
        vm.protos[P::Typed0 as usize + i] = p;
        let c = ctor_with(vm, n, 3, fs[i], p);
        let _ = vm.set_proto(c, Some(tc));
        let g = vm.global;
        let k = vm.intern(n);
        vm.define(g, k, Value::obj(c), WC);
        let k = vm.intern("BYTES_PER_ELEMENT");
        for o in [c, p] {
            vm.define(o, k, Value::from(ty.size()), 0);
        }
        vm.intr.typed.push(c);
        if *ty == Ty::U8 {
            hexes(vm, c, p);
        }
    }
    data_view(vm);
    atomics::init(vm);
}
