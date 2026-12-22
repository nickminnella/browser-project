//! Generators, async functions, async generators and explicit resource stacks.
use super::*;
use crate::interp::Signal;
use promise::*;

impl Vm {
    /// Suspends `gen` until `v` settles.
    fn await_value(&mut self, gen: Obj, v: Value) -> Res<()> {
        let c = intrinsic(self);
        let p = promise_resolve(self, c, v)?;
        let g = Value::obj(gen);
        perform_then(
            self,
            p.as_obj(),
            Reaction { ok: g, err: g, resolve: Value::UNDEF, reject: Value::UNDEF, promise: Value::UNDEF },
        );
        Ok(())
    }
    /// Runs an async function or async generator until its next suspension.
    pub(crate) fn async_step(&mut self, gen: Obj, mut mode: u8, mut v: Value) {
        let is_gen = gen.class == Class::AsyncGenerator;
        loop {
            let r = self.resume(gen, mode, v);
            match (r, self.signal) {
                (Ok(x), Signal::Await) => match self.await_value(gen, x) {
                    Ok(()) => return,
                    Err(e) => {
                        mode = 1;
                        v = e;
                    }
                },
                (Ok(x), Signal::Yield | Signal::YieldRaw) => {
                    gen.gen().state = 1;
                    let r = self.iter_result(x, false);
                    let q = gen.gen().queue.remove(0);
                    resolve_promise(self, q.2.as_obj(), r);
                    return self.ag_drain(gen);
                }
                (r, _) => {
                    if !is_gen {
                        let p = gen.gen().promise.as_obj();
                        return match r {
                            Ok(x) => resolve_promise(self, p, x),
                            Err(e) => reject_promise(self, p, e),
                        };
                    }
                    gen.gen().state = 4;
                    let q = gen.gen().queue.remove(0);
                    match r {
                        Ok(x) => {
                            let x = self.iter_result(x, true);
                            resolve_promise(self, q.2.as_obj(), x)
                        }
                        Err(e) => reject_promise(self, q.2.as_obj(), e),
                    }
                    return self.ag_drain(gen);
                }
            }
        }
    }
    fn ag_drain(&mut self, gen: Obj) {
        let g = gen.gen();
        while !g.queue.is_empty() {
            if g.state == 2 || g.state == 3 {
                return;
            }
            let (m, v, p) = g.queue[0];
            if g.state == 0 && m != 0 {
                g.state = 4;
                g.frame = None;
                g.regs = vec![];
            }
            if g.state != 4 {
                g.state = 2;
                return self.async_step(gen, m, v);
            }
            match m {
                0 => {
                    g.queue.remove(0);
                    let r = self.iter_result(Value::UNDEF, true);
                    resolve_promise(self, p.as_obj(), r);
                }
                1 => {
                    g.queue.remove(0);
                    reject_promise(self, p.as_obj(), v);
                }
                _ => {
                    g.state = 3;
                    let c = intrinsic(self);
                    match promise_resolve(self, c, v) {
                        Err(e) => {
                            g.state = 4;
                            g.queue.remove(0);
                            reject_promise(self, p.as_obj(), e);
                        }
                        Ok(w) => {
                            fn end(vm: &mut Vm, x: &[Value], rej: bool) -> Res {
                                let gen = vm.callee.as_obj().native().data[0].as_obj();
                                gen.gen().state = 4;
                                let q = gen.gen().queue.remove(0);
                                if rej {
                                    reject_promise(vm, q.2.as_obj(), arg(x, 0));
                                } else {
                                    let r = vm.iter_result(arg(x, 0), true);
                                    resolve_promise(vm, q.2.as_obj(), r);
                                }
                                vm.ag_drain(gen);
                                Ok(Value::UNDEF)
                            }
                            let a1 = self.native_fn(a::empty, 1, |vm, _, x| end(vm, x, false), vec![Value::obj(gen)]);
                            let b1 = self.native_fn(a::empty, 1, |vm, _, x| end(vm, x, true), vec![Value::obj(gen)]);
                            perform_then(
                                self,
                                w.as_obj(),
                                Reaction {
                                    ok: Value::obj(a1),
                                    err: Value::obj(b1),
                                    resolve: Value::UNDEF,
                                    reject: Value::UNDEF,
                                    promise: Value::UNDEF,
                                },
                            );
                            return;
                        }
                    }
                }
            }
        }
    }
    /// GetIterator(async): falls back to wrapping a sync iterator.
    pub(crate) fn get_async_iter(&mut self, v: Value) -> Res<(Value, Value)> {
        let k = self.sym.async_iterator.key;
        let f = self.get_method(v, k)?;
        if !f.is_undef() {
            let it = self.call(f, v, &[])?;
            if !it.is_obj() {
                return self.type_err("Result of the Symbol.asyncIterator method is not an object");
            }
            let n = self.get(it.as_obj(), a::next)?;
            return Ok((it, n));
        }
        let (it, n) = self.get_iter(v)?;
        let w = iterator::new_iter(self, P::AsyncFromSync, 30, it, vec![n]);
        let n = self.get(w.as_obj(), a::next)?;
        Ok((w, n))
    }
}
/// AsyncFromSyncIterator methods: 0 next, 1 throw, 2 return.
fn from_sync(vm: &mut Vm, t: Value, x: &[Value], m: u8) -> Res {
    let d = t.as_obj().iter();
    let (it, nx) = (d.src, d.extra[0]);
    let p = new_promise(vm);
    let r = (|| -> Res<Option<Value>> {
        let r = if m == 0 {
            vm.call(nx, it, x)?
        } else {
            let f = vm.get_method(it, if m == 1 { a::throw } else { a::return_ })?;
            if f.is_undef() {
                if m == 2 {
                    let r = vm.iter_result(arg(x, 0), true);
                    return Ok(Some(r));
                }
                vm.iter_close(it)?;
                return vm.type_err("The iterator does not provide a 'throw' method");
            }
            vm.call(f, it, x)?
        };
        let Some(o) = r.to_obj() else { return vm.type_err("Iterator result is not an object") };
        let done = vm.get(o, a::done)?.truthy();
        let v = vm.get(o, a::value)?;
        let c = intrinsic(vm);
        let close = !done && m != 2;
        let w = match promise_resolve(vm, c, v) {
            Ok(w) => w,
            Err(e) => return Err(if close { vm.iter_close_err(it, e) } else { e }),
        };
        let ok = vm.native_fn(
            a::empty,
            1,
            |vm, _, x| {
                let d = vm.callee.as_obj().native().data[0];
                Ok(vm.iter_result(arg(x, 0), d.truthy()))
            },
            vec![Value::bool(done)],
        );
        let err = if close {
            Value::obj(vm.native_fn(
                a::empty,
                1,
                |vm, _, x| {
                    let it = vm.callee.as_obj().native().data[0];
                    Err(vm.iter_close_err(it, arg(x, 0)))
                },
                vec![it],
            ))
        } else {
            Value::UNDEF
        };
        perform_then(
            vm,
            w.as_obj(),
            Reaction { ok: Value::obj(ok), err, resolve: Value::UNDEF, reject: Value::UNDEF, promise: Value::obj(p) },
        );
        Ok(None)
    })();
    match r {
        Ok(None) => {}
        Ok(Some(v)) => resolve_promise(vm, p, v),
        Err(e) => reject_promise(vm, p, e),
    }
    Ok(Value::obj(p))
}
fn gen_step(vm: &mut Vm, t: Value, mode: u8, v: Value) -> Res {
    let Some(o) = t.to_obj().filter(|o| o.class == Class::Generator && matches!(o.int, Internal::Gen(_))) else {
        let m = format!(
            "{} method called on incompatible receiver {}",
            ["next", "throw", "return"][mode as usize],
            vm.inspect(t)
        );
        return vm.type_err(&m);
    };
    let g = o.gen();
    if g.state == 2 {
        return vm.type_err("Generator is already running");
    }
    if g.state == 0 && mode != 0 {
        g.state = 4;
        g.frame = None;
        g.regs = vec![];
    }
    if g.state == 4 {
        return match mode {
            0 => Ok(vm.iter_result(Value::UNDEF, true)),
            1 => Err(v),
            _ => Ok(vm.iter_result(v, true)),
        };
    }
    g.state = 2;
    match vm.resume(o, mode, v) {
        Err(e) => {
            g.state = 4;
            g.regs = vec![];
            Err(e)
        }
        Ok(x) => match vm.signal {
            Signal::Yield => {
                g.state = 1;
                Ok(vm.iter_result(x, false))
            }
            Signal::YieldRaw => {
                g.state = 1;
                Ok(x)
            }
            _ => {
                g.state = 4;
                g.regs = vec![];
                Ok(vm.iter_result(x, true))
            }
        },
    }
}
fn ag_enqueue(vm: &mut Vm, t: Value, mode: u8, v: Value) -> Res {
    let p = new_promise(vm);
    match t.to_obj().filter(|o| o.class == Class::AsyncGenerator && matches!(o.int, Internal::Gen(_))) {
        None => {
            let e = vm.new_error(P::TypeError, "Async generator method called on incompatible receiver");
            reject_promise(vm, p, e);
        }
        Some(o) => {
            o.gen().queue.push((mode, v, Value::obj(p)));
            vm.ag_drain(o);
        }
    }
    Ok(Value::obj(p))
}
/// Runs a library function written in JavaScript, compiled on first use and
/// cached on the native wrapper.
fn hosted(vm: &mut Vm, src: &str, t: Value, x: &[Value]) -> Res {
    let c = vm.callee.as_obj();
    if c.native().data.is_empty() {
        let f = vm.eval(src, "native")?;
        let s = &vm.sym;
        let args = [s.async_iterator, s.iterator].map(Value::sym);
        let f = vm.call(f, Value::UNDEF, &args)?;
        c.native().data.push(f);
    }
    let f = c.native().data[0];
    vm.call(f, t, x)
}
pub fn array_from_async(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    hosted(
        vm,
        r#"(function (AI, SI) { "use strict"; const def = Object.defineProperty, TE = TypeError, A = Array, floor = Math.floor, min = Math.min;
const put = (o, k, v) => def(o, k, { __proto__: null, value: v, writable: true, enumerable: true, configurable: true });
const isCtor = (c) => { if (typeof c !== "function") return false; try { Reflect.construct(Object, [], c); return true; } catch { return false; } };
return async function fromAsync(items, mapper, thisArg) {
  if (mapper !== undefined && typeof mapper !== "function") throw new TE(String(mapper) + " is not a function");
  const C = isCtor(this) ? this : undefined;
  let usingAsync = items[AI]; if (usingAsync === null) usingAsync = undefined;
  let usingSync; if (usingAsync === undefined) { usingSync = items[SI]; if (usingSync === null) usingSync = undefined; }
  if (usingAsync !== undefined || usingSync !== undefined) {
    const m = usingAsync !== undefined ? usingAsync : usingSync;
    if (typeof m !== "function") throw new TE("iterator method is not callable");
    const r = C ? new C() : [];
    let k = 0;
    const src = { __proto__: null, [usingAsync !== undefined ? AI : SI]: () => m.call(items) };
    for await (let v of src) { if (mapper) v = await mapper.call(thisArg, v, k); put(r, k, v); k++; }
    r.length = k; return r;
  }
  const o = Object(items); let n = +o.length; n = n > 0 ? min(floor(n), 9007199254740991) : 0;
  const r = C ? new C(n) : A(n);
  for (let k = 0; k < n; k++) { let v = await o[k]; if (mapper) v = await mapper.call(thisArg, v, k); put(r, k, v); }
  r.length = n; return r; }; })"#,
        t,
        x,
    )
}
// DisposableStack layout: [disposed, (kind, value, method)*]; kind 0 dispose method, 1 adopt, 2 defer
fn dstack(vm: &mut Vm, t: Value, asy: bool, open: bool) -> Res<Obj> {
    let want = if asy { Value::TRUE } else { Value::FALSE };
    let Some(o) = t.to_obj().filter(|o| o.class == Class::Disposable && o.vals()[1] == want) else {
        return vm.type_err("DisposableStack method called on incompatible receiver");
    };
    if open && o.vals()[0].truthy() {
        return Err(vm.new_error(P::ReferenceError, "Cannot use a disposed stack"));
    }
    Ok(o)
}
fn disposable(vm: &mut Vm, name: &str, p: P, asy: bool) {
    fn make(vm: &mut Vm, p: P, asy: bool) -> Res {
        let nt = vm.nt;
        if nt.is_undef() {
            return vm.type_err("Constructor requires 'new'");
        }
        Ok(Value::obj(vm.from_ctor(
            nt,
            p,
            Class::Disposable,
            Internal::Vals(Box::new(vec![Value::FALSE, Value::bool(asy)])),
        )?))
    }
    ctor(
        vm,
        name,
        0,
        if asy {
            |vm, _, _| make(vm, P::AsyncDisposableStack, true)
        } else {
            |vm, _, _| make(vm, P::DisposableStack, false)
        },
        p,
    );
    let o = vm.protos[p as usize];
    fn use_(vm: &mut Vm, t: Value, x: &[Value], asy: bool) -> Res {
        let s = dstack(vm, t, asy, true)?;
        let v = arg(x, 0);
        if v.is_nullish() {
            if asy {
                s.vals().extend([Value::int(3), Value::UNDEF, Value::UNDEF]);
            }
            return Ok(v);
        }
        if !v.is_obj() {
            return vm.type_err("The value is not an object");
        }
        let mut f = Value::UNDEF;
        let mut kind = 0;
        if asy {
            f = vm.get_method(v, vm.sym.async_dispose.key)?;
        }
        if f.is_undef() {
            f = vm.get_method(v, vm.sym.dispose.key)?;
            if asy {
                kind = 4;
            }
        }
        if f.is_undef() {
            return vm.type_err("The object is not disposable");
        }
        s.vals().extend([Value::int(kind), v, f]);
        Ok(v)
    }
    vm.method(o, "use", 1, if asy { |vm, t, x| use_(vm, t, x, true) } else { |vm, t, x| use_(vm, t, x, false) });
    fn adopt(vm: &mut Vm, t: Value, x: &[Value], asy: bool) -> Res {
        let s = dstack(vm, t, asy, true)?;
        let f = arg(x, 1);
        if !vm.is_callable(f) {
            return vm.type_err("onDispose is not a function");
        }
        s.vals().extend([Value::int(1), x[0], f]);
        Ok(x[0])
    }
    vm.method(o, "adopt", 2, if asy { |vm, t, x| adopt(vm, t, x, true) } else { |vm, t, x| adopt(vm, t, x, false) });
    fn defer(vm: &mut Vm, t: Value, x: &[Value], asy: bool) -> Res {
        let s = dstack(vm, t, asy, true)?;
        let f = arg(x, 0);
        if !vm.is_callable(f) {
            return vm.type_err("onDispose is not a function");
        }
        s.vals().extend([Value::int(2), Value::UNDEF, f]);
        Ok(Value::UNDEF)
    }
    vm.method(o, "defer", 1, if asy { |vm, t, x| defer(vm, t, x, true) } else { |vm, t, x| defer(vm, t, x, false) });
    fn mv(vm: &mut Vm, t: Value, asy: bool, p: P) -> Res {
        let s = dstack(vm, t, asy, true)?;
        let mut v = std::mem::replace(s.vals(), vec![Value::TRUE, Value::bool(asy)]);
        v[0] = Value::FALSE;
        let pr = vm.protos[p as usize];
        Ok(Value::obj(vm.new_obj_with(Some(pr), Class::Disposable, Internal::Vals(Box::new(v)))))
    }
    vm.method(
        o,
        "move",
        0,
        if asy {
            |vm, t, _| mv(vm, t, true, P::AsyncDisposableStack)
        } else {
            |vm, t, _| mv(vm, t, false, P::DisposableStack)
        },
    );
    let k = vm.intern("disposed");
    vm.accessor(
        o,
        k,
        Some(if asy {
            |vm, t, _| Ok(dstack(vm, t, true, false)?.vals()[0])
        } else {
            |vm, t, _| Ok(dstack(vm, t, false, false)?.vals()[0])
        }),
        None,
    );
    if !asy {
        let d = vm.method(o, "dispose", 0, |vm, t, _| {
            let s = dstack(vm, t, false, false)?;
            if s.vals()[0].truthy() {
                return Ok(Value::UNDEF);
            }
            let v = crate::gc::RVec::from(std::mem::replace(s.vals(), vec![Value::TRUE, Value::FALSE]));
            let mut err: Option<Value> = None;
            for e in v[2..].chunks(3).rev() {
                let r = match e[0].as_int() {
                    0 => vm.call(e[2], e[1], &[]),
                    1 => vm.call(e[2], Value::UNDEF, &[e[1]]),
                    _ => vm.call(e[2], Value::UNDEF, &[]),
                };
                if let Err(x) = r {
                    err = Some(match err {
                        None => x,
                        Some(p) => {
                            let s = vm.new_error(P::SuppressedError, "An error was suppressed during disposal");
                            vm.define(s.as_obj(), a::error, x, WC);
                            vm.define(s.as_obj(), a::suppressed, p, WC);
                            s
                        }
                    });
                }
            }
            err.map_or(Ok(Value::UNDEF), Err)
        });
        let k = vm.sym.dispose.key;
        vm.define(o, k, Value::obj(d), WC);
    } else {
        let d = vm.method(o, "disposeAsync", 0, |vm, t, _| {
            let list = match dstack(vm, t, true, false) {
                Err(e) => { let p = new_promise(vm); reject_promise(vm, p, e); return Ok(Value::obj(p)); }
                Ok(s) => { let v = std::mem::replace(s.vals(), vec![Value::TRUE, Value::TRUE]); if v[0].truthy() { vec![] } else { v[2..].to_vec() } }
            };
            let l = Value::obj(vm.new_array(list));
            hosted(vm, r#"(function () { "use strict"; const { apply } = Reflect, SE = SuppressedError;
return async function (l) { let has = false, err, need = false, did = false;
  for (let i = l.length - 3; i >= 0; i -= 3) { const k = l[i], v = l[i + 1], f = l[i + 2];
    if (k === 3) { need = true; continue; }
    try { let r = k === 1 ? apply(f, undefined, [v]) : k === 2 ? apply(f, undefined, []) : apply(f, v, []); if (k === 4) r = undefined; did = true; await r; } catch (e) { if (has) { const s = new SE(e, err); err = s; } else err = e; has = true; } }
  if (need && !did) await undefined;
  if (has) throw err; }; })"#, Value::UNDEF, &[l])
        });
        let k = vm.sym.async_dispose.key;
        vm.define(o, k, Value::obj(d), WC);
    }
    tag(vm, o, name);
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Generator as usize];
    vm.method(p, "next", 1, |vm, t, x| gen_step(vm, t, 0, arg(x, 0)));
    vm.method(p, "return", 1, |vm, t, x| gen_step(vm, t, 2, arg(x, 0)));
    vm.method(p, "throw", 1, |vm, t, x| gen_step(vm, t, 1, arg(x, 0)));
    tag(vm, p, "Generator");
    let p = vm.protos[P::AsyncGenerator as usize];
    vm.method(p, "next", 1, |vm, t, x| ag_enqueue(vm, t, 0, arg(x, 0)));
    vm.method(p, "return", 1, |vm, t, x| ag_enqueue(vm, t, 2, arg(x, 0)));
    vm.method(p, "throw", 1, |vm, t, x| ag_enqueue(vm, t, 1, arg(x, 0)));
    tag(vm, p, "AsyncGenerator");
    let p = vm.protos[P::AsyncFromSync as usize];
    vm.method(p, "next", 1, |vm, t, x| from_sync(vm, t, x, 0));
    vm.method(p, "return", 1, |vm, t, x| from_sync(vm, t, x, 2));
    vm.method(p, "throw", 1, |vm, t, x| from_sync(vm, t, x, 1));
    disposable(vm, "DisposableStack", P::DisposableStack, false);
    disposable(vm, "AsyncDisposableStack", P::AsyncDisposableStack, true);
}
