const tag = C => Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
const defer = () => { const d = Promise.withResolvers(); d.promise.catch(() => {}); return d; };
const S = new WeakMap(), quiet = p => { p.catch(() => {}); return p; };
// Readable state: queue, size, state, error, reader, waiting reads.
const st = s => { const x = S.get(s); if (!x) throw new TypeError('Illegal invocation'); return x; };
const closeNow = x => { x.state = 'closed'; for (const r of x.reads.splice(0)) r.resolve({ value: undefined, done: true }); x.reader?.d.resolve(); };
const fail = (x, e) => { if (x.state !== 'readable') return; x.state = 'errored'; x.error = e; x.q = []; x.size = 0; for (const r of x.reads.splice(0)) r.reject(e); x.reader?.d.reject(e); };
const want = x => x.hwm - x.size;
const pull = x => {
  if (x.state !== 'readable' || x.closing || !x.started || !(x.reads.length || want(x) > 0)) return; if (x.pulling) { x.again = true; return; } if (!x.src.pull) return; x.pulling = true;
  let p; try { p = Promise.resolve(x.src.pull.call(x.raw, x.ctl)); } catch (e) { p = Promise.reject(e); } p.then(() => { x.pulling = false; if (x.again) { x.again = false; pull(x); } }, e => fail(x, e));
};
let key = false;
class ReadableStreamDefaultController {
  #x; constructor(x) { if (!key) throw new TypeError('Illegal constructor'); this.#x = x; }
  get desiredSize() { const x = this.#x; return x.state === 'errored' ? null : x.state === 'closed' ? 0 : want(x); }
  get byobRequest() { return null; }
  enqueue(c) { const x = this.#x; if (x.closing || x.state !== 'readable') throw new TypeError(`Failed to execute 'enqueue' on 'ReadableStreamDefaultController': Cannot enqueue a chunk into a ${x.state === 'readable' ? 'closing' : x.state} readable stream`); if (x.bytes) { if (!ArrayBuffer.isView(c)) throw new TypeError("parameter 1 is not of type 'ArrayBufferView'."); if (!c.byteLength) throw new TypeError('chunk is empty'); if (!(c instanceof Uint8Array)) c = new Uint8Array(c.buffer, c.byteOffset, c.byteLength); } if (x.reads.length) x.reads.shift().resolve({ value: c, done: false }); else { let n; try { n = x.bytes ? c.byteLength : +x.measure(c); if (!(n >= 0) || n === Infinity) throw new RangeError('The return value of a queuing strategy\'s size function must be a finite, non-NaN, non-negative number'); } catch (e) { fail(x, e); throw e; } x.q.push([c, n]); x.size += n; } pull(x); }
  close() { const x = this.#x; if (x.closing || x.state !== 'readable') throw new TypeError("Failed to execute 'close' on 'ReadableStreamDefaultController': Cannot close a stream that is not readable"); x.closing = true; if (!x.q.length) closeNow(x); }
  error(e) { fail(this.#x, e); }
}
tag(ReadableStreamDefaultController);
const cancel = (x, r) => { x.used = true; if (x.state === 'closed') return Promise.resolve(); if (x.state === 'errored') return Promise.reject(x.error); x.q = []; x.size = 0; closeNow(x); try { return Promise.resolve(x.src.cancel?.call(x.raw, r)).then(() => {}); } catch (e) { return Promise.reject(e); } };
const read = x => { x.used = true; if (x.state === 'errored') return Promise.reject(x.error); if (x.q.length) { const [c, n] = x.q.shift(); x.size = Math.max(0, x.size - n); if (x.closing && !x.q.length) closeNow(x); else pull(x); return Promise.resolve({ value: c, done: false }); } if (x.state === 'closed') return Promise.resolve({ value: undefined, done: true }); const d = Promise.withResolvers(); x.reads.push(d); pull(x); return d.promise; };
class ReadableStreamDefaultReader {
  #x; d = defer();
  constructor(s) { const x = st(s); if (x.reader) throw new TypeError('ReadableStreamDefaultReader constructor can only accept readable streams that are not yet locked to a reader'); this.#x = x; Object.defineProperty(this, 'd', { enumerable: false }); x.reader = this; if (x.state === 'closed') this.d.resolve(); else if (x.state === 'errored') this.d.reject(x.error); }
  get closed() { return this.d.promise; }
  read() { return this.#x ? read(this.#x) : Promise.reject(new TypeError('This readable stream reader has been released and cannot be used to read from its previous owner stream')); }
  cancel(r) { return this.#x ? cancel(this.#x, r) : Promise.reject(new TypeError('This readable stream reader has been released')); }
  releaseLock() { const x = this.#x; if (!x) return; const e = new TypeError('Releasing Default reader'); for (const r of x.reads.splice(0)) r.reject(e); x.reader = null; this.#x = null; if (x.state === 'readable') this.d.reject(e); else { this.d = defer(); this.d.reject(e); } }
}
tag(ReadableStreamDefaultReader);
class ReadableStream {
  constructor(src = {}, str = {}) {
    if (src === null) throw new TypeError("Failed to construct 'ReadableStream': parameter 1 is not of type 'object'."); const bytes = src.type === 'bytes'; const x = { src, raw: src, bytes, q: [], size: 0, state: 'readable', reads: [], reader: null, hwm: str?.highWaterMark ?? (bytes ? 0 : 1), measure: str?.size ? c => str.size(c) : () => 1, started: false, pulling: false }; if (!(x.hwm = +x.hwm, x.hwm >= 0)) throw new RangeError('Invalid highWaterMark'); S.set(this, x); key = true; try { x.ctl = new ReadableStreamDefaultController(x); } finally { key = false; }
    const r = src.start?.(x.ctl); Promise.resolve(r).then(() => { x.started = true; pull(x); }, e => fail(x, e));
  }
  static { $.disturbed = s => st(s).used === true; }
  static from(it) { if (it instanceof ReadableStream) return it; const i = it[Symbol.asyncIterator]?.() ?? it[Symbol.iterator](); return new ReadableStream({ async pull(c) { const { value, done } = await i.next(); if (done) c.close(); else c.enqueue(await value); }, async cancel(r) { await i.return?.(r); } }, { highWaterMark: 0 }); }
  get locked() { return !!st(this).reader; }
  getReader(o) { if (o?.mode === 'byob') { if (!st(this).bytes) throw new TypeError("Failed to execute 'getReader' on 'ReadableStream': Cannot use a BYOB reader with a non-byte stream"); const r = new ReadableStreamDefaultReader(this); let left = null; const base = r.read.bind(r); r.read = async v => { let c = left; left = null; if (!c) { const n = await base(); if (n.done) return { value: new v.constructor(v.buffer, v.byteOffset, 0), done: true }; c = n.value; } const u = new Uint8Array(v.buffer.transfer?.() ?? v.buffer, v.byteOffset, v.byteLength), k = Math.min(u.length, c.length); u.set(c.subarray(0, k)); if (k < c.length) left = c.subarray(k); return { value: new Uint8Array(u.buffer, u.byteOffset, k), done: false }; }; return r; } return new ReadableStreamDefaultReader(this); }
  cancel(r) { return this.locked ? Promise.reject(new TypeError("Failed to execute 'cancel' on 'ReadableStream': Cannot cancel a locked stream")) : cancel(st(this), r); }
  tee() {
    const r = this.getReader(), c = []; let going = false, gone = [false, false], why = []; const done = defer(); const next = async () => { if (going) return; going = true; try { const v = await r.read(); going = false; for (const i of [0, 1]) if (!gone[i]) try { v.done ? c[i].close() : c[i].enqueue(i && v.value instanceof Uint8Array ? v.value.slice() : v.value); } catch {} if (v.done) done.resolve(); } catch (e) { for (const i of [0, 1]) if (!gone[i]) c[i].error(e); done.resolve(); } };
    return [0, 1].map(i => new ReadableStream({ type: st(this).bytes ? 'bytes' : undefined, start(k) { c[i] = k; }, pull: next, cancel(e) { gone[i] = true; why[i] = e; if (gone[0] && gone[1]) r.cancel(why).then(done.resolve, done.reject); return done.promise; } }, st(this).bytes ? undefined : { highWaterMark: 0 }));
  }
  async pipeTo(dst, { preventClose, preventAbort, preventCancel, signal } = {}) {
    if (this.locked || dst.locked) throw new TypeError("Failed to execute 'pipeTo' on 'ReadableStream': Cannot pipe a locked stream"); const r = this.getReader(), w = dst.getWriter(); let stop = null; const ab = signal && new Promise((_, no) => { stop = () => no(signal.reason); if (signal.aborted) stop(); else signal.addEventListener('abort', stop); }); ab?.catch(() => {});
    try { for (;;) { await (ab ? Promise.race([w.ready, ab]) : w.ready); let v; try { v = await (ab ? Promise.race([r.read(), ab]) : r.read()); } catch (e) { if (!preventAbort) await w.abort(e).catch(() => {}); throw e; } if (v.done) break; quiet(w.write(v.value)); } if (!preventClose) await w.close(); } catch (e) { if (!preventCancel) r.cancel(e).catch(() => {}); if (signal?.aborted && !preventAbort) await w.abort(e).catch(() => {}); throw e; } finally { signal?.removeEventListener('abort', stop); r.releaseLock(); w.releaseLock(); }
  }
  pipeThrough({ readable, writable }, o) { if (this.locked) throw new TypeError("Failed to execute 'pipeThrough' on 'ReadableStream': Cannot pipe a locked stream"); quiet(this.pipeTo(writable, o)); return readable; }
  values({ preventCancel = false } = {}) { const r = this.getReader(); return { async next() { const v = await r.read(); if (v.done) r.releaseLock(); return v; }, async return(v) { if (!preventCancel) { const p = r.cancel(v); r.releaseLock(); await p; } else r.releaseLock(); return { value: v, done: true }; }, [Symbol.asyncIterator]() { return this; } }; }
  [Symbol.asyncIterator](o) { return this.values(o); }
}
tag(ReadableStream);

const wfail = (x, e) => { if (x.state !== 'writable' && x.state !== 'closing') return; x.state = 'errored'; x.error = e; for (const w of x.q.splice(0)) w.d?.reject(e); x.size = 0; x.ready.reject(e); x.ready.promise.catch(() => {}); x.done.reject(e); x.ac.abort(e); };
const run = x => {
  if (x.busy || !x.started || !x.q.length || x.state === 'errored') return; const w = x.q[0]; x.busy = true; let p; try { p = Promise.resolve(w.close ? x.sink.close?.() : x.sink.write?.(w.c, x.ctl)); } catch (e) { p = Promise.reject(e); }
  p.then(() => { x.busy = false; if (x.state === 'errored') { w.d.resolve(); return; } x.q.shift(); x.size -= w.n; w.d.resolve(); if (w.close) { x.state = 'closed'; x.done.resolve(); x.ready.resolve(); } else { if (x.size < x.hwm) x.ready.resolve(); run(x); } }, e => { x.busy = false; w.d.reject(e); wfail(x, e); });
};
class WritableStream {
  constructor(sink = {}, str = {}) { const x = { sink, q: [], size: 0, hwm: str?.highWaterMark ?? 1, measure: str?.size ?? (() => 1), state: 'writable', writer: null, ready: defer(), done: defer(), ac: new AbortController(), started: false, busy: false }; if (x.hwm > 0) x.ready.resolve(); S.set(this, x); x.ctl = { error: e => wfail(x, e), get signal() { return x.ac.signal; } }; const r = sink.start?.(x.ctl); Promise.resolve(r).then(() => { x.started = true; run(x); }, e => wfail(x, e)); }
  get locked() { return !!st(this).writer; }
  getWriter() { return new WritableStreamDefaultWriter(this); }
  close() { return this.locked ? Promise.reject(new TypeError('Cannot close a locked stream')) : wclose(st(this)); }
  abort(r) { return this.locked ? Promise.reject(new TypeError('Cannot abort a locked stream')) : wabort(st(this), r); }
}
tag(WritableStream);
const wclose = x => { if (x.state !== 'writable') return Promise.reject(x.state === 'errored' ? x.error : new TypeError('Cannot close a stream that is closing or closed')); x.state = 'closing'; const d = Promise.withResolvers(); x.q.push({ close: true, n: 0, d }); run(x); return d.promise; };
const wabort = (x, r) => { if (x.state === 'closed' || x.state === 'errored') return Promise.resolve(); wfail(x, r); try { return Promise.resolve(x.sink.abort?.(r)).then(() => {}); } catch (e) { return Promise.reject(e); } };
class WritableStreamDefaultWriter {
  #x; constructor(s) { const x = st(s); if (x.writer) throw new TypeError('Cannot create writer when WritableStream is locked'); x.writer = this; this.#x = x; }
  #g() { if (!this.#x) throw new TypeError('This writable stream writer has been released'); return this.#x; }
  get closed() { return this.#g().done.promise; }
  get ready() { return this.#g().ready.promise; }
  get desiredSize() { const x = this.#g(); return x.state === 'errored' ? null : x.state === 'closed' ? 0 : x.hwm - x.size; }
  write(c) { let x; try { x = this.#g(); } catch (e) { return Promise.reject(e); } if (x.state === 'errored') return Promise.reject(x.error); if (x.state !== 'writable') return Promise.reject(new TypeError('Cannot write to a closing or closed stream')); let n; try { n = x.measure(c); } catch (e) { wfail(x, e); return Promise.reject(e); } const d = Promise.withResolvers(); x.q.push({ c, n, d }); x.size += n; if (x.size >= x.hwm && x.state === 'writable') { x.ready = defer(); } run(x); return d.promise; }
  close() { try { return wclose(this.#g()); } catch (e) { return Promise.reject(e); } }
  abort(r) { try { return wabort(this.#g(), r); } catch (e) { return Promise.reject(e); } }
  releaseLock() { if (this.#x) { this.#x.writer = null; this.#x = null; } }
}
tag(WritableStreamDefaultWriter);
class TransformStream {
  #r; #w;
  constructor(t = {}, ws = {}, rs = {}) {
    let c, open = defer(); const ctl = { enqueue: v => c.enqueue(v), error: e => { c.error(e); wfail(st(this.#w), e); }, terminate: () => { c.close(); wfail(st(this.#w), new TypeError('The transform stream has been terminated')); }, get desiredSize() { return c.desiredSize; } };
    this.#r = new ReadableStream({ start(k) { c = k; }, pull() { open.resolve(); }, cancel: r => { wfail(st(this.#w), r); return t.cancel?.(r); } }, { highWaterMark: 0, ...rs });
    this.#w = new WritableStream({ start: () => t.start?.(ctl), write: async v => { if (c.desiredSize <= 0) { open = defer(); if (c.desiredSize <= 0) { pull(st(this.#r)); await Promise.race([open.promise, st(this.#w).ac.signal.aborted ? 0 : open.promise]); } } try { if (t.transform) await t.transform(v, ctl); else ctl.enqueue(v); } catch (e) { c.error(e); throw e; } }, close: async () => { try { await t.flush?.(ctl); try { c.close(); } catch {} } catch (e) { c.error(e); throw e; } }, abort: async r => { c.error(r); await t.cancel?.(r); } }, ws);
  }
  get readable() { return this.#r; }
  get writable() { return this.#w; }
}
tag(TransformStream);
class ByteLengthQueuingStrategy { constructor(o) { this.highWaterMark = o.highWaterMark; } get size() { return c => c.byteLength; } }
class CountQueuingStrategy { constructor(o) { this.highWaterMark = o.highWaterMark; } get size() { return () => 1; } }

class TextEncoder {
  get encoding() { return 'utf-8'; }
  encode(s = '') { return $.encode(`${s}`); }
  encodeInto(s, u) { let r = 0, w = 0; for (const c of `${s}`) { const b = $.encode(c); if (w + b.length > u.length) break; u.set(b, w); w += b.length; r += c.length; } return { read: r, written: w }; }
}
tag(TextEncoder);
const NAMES = { utf8: 'utf-8', 'unicode-1-1-utf-8': 'utf-8', latin1: 'windows-1252', 'iso-8859-1': 'windows-1252', ascii: 'windows-1252', 'us-ascii': 'windows-1252', 'utf-16': 'utf-16le', cp1252: 'windows-1252', sjis: 'shift_jis', 'x-sjis': 'shift_jis', gb2312: 'gbk' };
class TextDecoder {
  #e; #f; #b; #rest = null; #seen = false;
  constructor(l = 'utf-8', o = {}) { l = `${l}`.trim().toLowerCase(); l = NAMES[l] ?? l; if (!/^(utf-(8|16le|16be)|windows-(874|125\d)|iso-8859-\d+|shift_jis|gbk|gb18030|big5|euc-(jp|kr)|koi8-[ru]|macintosh|iso-2022-jp|ibm866)$/.test(l)) throw new RangeError(`Failed to construct 'TextDecoder': The encoding label provided ('${l}') is invalid.`); this.#e = l; this.#f = !!o?.fatal; this.#b = !!o?.ignoreBOM; }
  get encoding() { return this.#e; }
  get fatal() { return this.#f; }
  get ignoreBOM() { return this.#b; }
  decode(v, { stream = false } = {}) {
    let b = v === undefined ? new Uint8Array(0) : $.bytesOf?.(v) ?? (ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : new Uint8Array(v)); if (this.#rest) { const n = new Uint8Array(this.#rest.length + b.length); n.set(this.#rest); n.set(b, this.#rest.length); b = n; this.#rest = null; }
    if (stream) { let k = 0; if (this.#e === 'utf-8') { for (let i = 1; i <= 3 && i <= b.length; i++) { const c = b[b.length - i]; if ((c & 0xc0) === 0x80) continue; if (c >= 0xc0 && (c >= 0xf0 ? 4 : c >= 0xe0 ? 3 : 2) > i) k = i; break; } } else if (this.#e.startsWith('utf-16')) k = b.length % 2; if (k) { this.#rest = b.slice(b.length - k); b = b.subarray(0, b.length - k); } }
    let s = $.decode(b, this.#e, this.#f, true); if (s === null) { this.#seen = false; throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The encoded data was not valid."); } if (!this.#seen && !this.#b && s.charCodeAt(0) === 0xfeff) s = s.slice(1); this.#seen = stream && (this.#seen || b.length > 0); return s;
  }
}
tag(TextDecoder);
class TextEncoderStream { constructor() { const t = new TransformStream({ transform(c, k) { const b = $.encode(`${c}`); if (b.length) k.enqueue(b); } }); this.readable = t.readable; this.writable = t.writable; } get encoding() { return 'utf-8'; } }
class TextDecoderStream { constructor(l, o) { const d = this.d = new TextDecoder(l, o); const t = new TransformStream({ transform(c, k) { const s = d.decode(c, { stream: true }); if (s) k.enqueue(s); }, flush(k) { const s = d.decode(); if (s) k.enqueue(s); } }); this.readable = t.readable; this.writable = t.writable; } get encoding() { return this.d.encoding; } get fatal() { return this.d.fatal; } get ignoreBOM() { return this.d.ignoreBOM; } }
const zip = (n, un) => class { constructor(f) { if (!['gzip', 'deflate', 'deflate-raw'].includes(f)) throw new TypeError(`Failed to construct '${n}': Unsupported compression format: '${f}'`); const p = []; const t = new TransformStream({ transform(c) { p.push(ArrayBuffer.isView(c) ? new Uint8Array(c.buffer, c.byteOffset, c.byteLength).slice() : new Uint8Array(c)); }, flush(k) { let l = 0; for (const b of p) l += b.length; const a = new Uint8Array(l); l = 0; for (const b of p) { a.set(b, l); l += b.length; } const o = $.zip(a, f, un); if (o.length) k.enqueue(o); } }); this.readable = t.readable; this.writable = t.writable; } static name = n; };
return { ReadableStream, ReadableStreamDefaultReader, ReadableStreamDefaultController, WritableStream, WritableStreamDefaultWriter, TransformStream, ByteLengthQueuingStrategy, CountQueuingStrategy, TextEncoder, TextDecoder, TextEncoderStream, TextDecoderStream, CompressionStream: zip('CompressionStream', false), DecompressionStream: zip('DecompressionStream', true) };
