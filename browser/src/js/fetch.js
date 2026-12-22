const tag = (C, n) => Object.defineProperty(C.prototype, Symbol.toStringTag, { value: n ?? C.name, configurable: true });
const bytesOf = v => ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : new Uint8Array(v);
const join = l => { let n = 0; for (const b of l) n += b.length; const o = new Uint8Array(n); n = 0; for (const b of l) { o.set(b, n); n += b.length; } return o; };
$.join = join; $.bytesOf = bytesOf;

class Blob {
  #b; #t;
  constructor(parts = [], opt = {}) {
    if (parts === null || typeof parts !== 'object' || !parts[Symbol.iterator]) throw new TypeError("Failed to construct 'Blob': The provided value cannot be converted to a sequence.");
    this.#b = join([...parts].map(p => p instanceof Blob ? p.#b : p instanceof ArrayBuffer || ArrayBuffer.isView(p) ? bytesOf(p).slice() : $.encode(`${p}`)));
    const t = `${opt?.type ?? ''}`; this.#t = /[^\x20-\x7e]/.test(t) ? '' : t.toLowerCase();
  }
  static { $.bytes = b => b.#b; }
  get size() { return this.#b.length; }
  get type() { return this.#t; }
  slice(a, b, t = '') { const r = new Blob([], { type: t }); r.#b = this.#b.slice(a, b); return r; }
  async arrayBuffer() { return this.#b.slice().buffer; }
  async bytes() { return this.#b.slice(); }
  async text() { return $.decode(this.#b); }
  stream() { const b = this.#b; return new ReadableStream({ type: 'bytes', start(c) { if (b.length) c.enqueue(b.slice()); c.close(); } }); }
}
tag(Blob);
class File extends Blob {
  #n; #m;
  constructor(parts, name, opt = {}) { if (arguments.length < 2) throw new TypeError("Failed to construct 'File': 2 arguments required."); super(parts, opt); this.#n = `${name}`; this.#m = opt?.lastModified ?? Date.now(); }
  get name() { return this.#n; }
  get lastModified() { return this.#m; }
  get webkitRelativePath() { return ''; }
}
tag(File);
class FileList { constructor(l = []) { l.forEach((f, i) => { this[i] = f; }); Object.defineProperty(this, 'length', { value: l.length }); } item(i) { return this[i] ?? null; } }
Object.defineProperty(FileList.prototype, Symbol.iterator, { value: Array.prototype.values }); tag(FileList);
$.noFiles = () => new FileList();
$.canvasBlob = (b, f) => $.task(f, new Blob([b], { type: 'image/png' }));

class FileReader extends EventTarget {
  readyState = 0; result = null; error = null; #n = 0;
  #go(b, f) { if (!(b instanceof Blob)) throw new TypeError("parameter 1 is not of type 'Blob'."); if (this.readyState === 1) throw $.error('InvalidStateError', 'The object is already busy reading Blobs.'); this.readyState = 1; this.result = null; const n = ++this.#n; const d = { lengthComputable: true, loaded: b.size, total: b.size }; $.task(() => { if (n !== this.#n) return; this.dispatchEvent(new ProgressEvent('loadstart', d)); this.dispatchEvent(new ProgressEvent('progress', d)); this.readyState = 2; this.result = f(bytes(b)); this.dispatchEvent(new ProgressEvent('load', d)); if (this.readyState !== 1) this.dispatchEvent(new ProgressEvent('loadend', d)); }); }
  readAsText(b, e) { this.#go(b, x => $.decode(x, e ?? 'utf-8')); }
  readAsArrayBuffer(b) { this.#go(b, x => x.slice().buffer); }
  readAsDataURL(b) { this.#go(b, x => `data:${b.type || 'application/octet-stream'};base64,${$.base64(x)}`); }
  readAsBinaryString(b) { this.#go(b, x => { let s = ''; for (const c of x) s += String.fromCharCode(c); return s; }); }
  abort() { if (this.readyState === 1) { this.#n++; this.readyState = 2; this.result = null; this.dispatchEvent(new ProgressEvent('abort')); this.dispatchEvent(new ProgressEvent('loadend')); } }
  static { for (const [i, n] of ['EMPTY', 'LOADING', 'DONE'].entries()) this[n] = this.prototype[n] = i; }
}
const bytes = $.bytes; $.handlers(FileReader.prototype, 'loadstart progress load abort error loadend'); tag(FileReader);

class FormData {
  #l = [];
  constructor(form, by) { if (form !== undefined) { if (!(form instanceof HTMLFormElement)) throw new TypeError("parameter 1 is not of type 'HTMLFormElement'."); this.#l = $.entries(form, by ?? undefined); for (const e of form.elements) if (e.type === 'file' && e.name && !e.disabled) for (const f of e.files.length ? e.files : [new File([], '', { type: 'application/octet-stream' })]) this.#l.push([e.name, f]); } }
  static { $.formList = f => f.#l; }
  #v(v, n) { return v instanceof Blob ? v instanceof File && n === undefined ? v : new File([v], n ?? 'blob', { type: v.type }) : `${v}`; }
  append(k, v, n) { this.#l.push([`${k}`, this.#v(v, n)]); }
  delete(k) { k = `${k}`; this.#l = this.#l.filter(p => p[0] !== k); }
  get(k) { k = `${k}`; return this.#l.find(p => p[0] === k)?.[1] ?? null; }
  getAll(k) { k = `${k}`; return this.#l.filter(p => p[0] === k).map(p => p[1]); }
  has(k) { k = `${k}`; return this.#l.some(p => p[0] === k); }
  set(k, v, n) { k = `${k}`; const i = this.#l.findIndex(p => p[0] === k); const e = [k, this.#v(v, n)]; if (i < 0) this.#l.push(e); else { this.#l[i] = e; this.#l = this.#l.filter((p, j) => j <= i || p[0] !== k); } }
  forEach(f, t) { for (const [k, v] of this) f.call(t, v, k, this); }
  *entries() { for (let i = 0; i < this.#l.length; i++) yield [...this.#l[i]]; }
  *keys() { for (const p of this.entries()) yield p[0]; }
  *values() { for (const p of this.entries()) yield p[1]; }
}
Object.defineProperty(FormData.prototype, Symbol.iterator, { value: FormData.prototype.entries, writable: true, configurable: true }); tag(FormData);

const token = /^[!#$%&'*+\-.^_`|~0-9a-zA-Z]+$/;
class Headers {
  #m = new Map(); #lock = false;
  constructor(init) { if (init === undefined) return; if (init === null || typeof init !== 'object') throw new TypeError("Failed to construct 'Headers': The provided value is not of type '(record<ByteString, ByteString> or sequence<sequence<ByteString>>)'."); if (init[Symbol.iterator]) for (const p of init) { const q = [...p]; if (q.length !== 2) throw new TypeError("Failed to construct 'Headers': Invalid value"); this.append(q[0], q[1]); } else for (const k of Object.keys(init)) this.append(k, init[k]); }
  static { $.headerList = h => [...h.#m]; $.lockHeaders = h => { h.#lock = true; return h; }; }
  #n(k) { k = `${k}`; if (!token.test(k)) throw new TypeError('Invalid name'); return k.toLowerCase(); }
  #v(v) { v = `${v}`.replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, ''); if (/[\0\r\n]/.test(v)) throw new TypeError('Invalid value'); return v; }
  #w() { if (this.#lock) throw new TypeError('Headers are immutable'); }
  append(k, v) { k = this.#n(k); v = this.#v(v); this.#w(); const o = this.#m.get(k); this.#m.set(k, o === undefined ? v : `${o}, ${v}`); }
  set(k, v) { k = this.#n(k); v = this.#v(v); this.#w(); this.#m.set(k, v); }
  get(k) { return this.#m.get(this.#n(k)) ?? null; }
  has(k) { return this.#m.has(this.#n(k)); }
  delete(k) { k = this.#n(k); this.#w(); this.#m.delete(k); }
  getSetCookie() { return []; }
  forEach(f, t) { for (const [k, v] of this) f.call(t, v, k, this); }
  *entries() { yield* [...this.#m].sort((a, b) => a[0] < b[0] ? -1 : 1); }
  *keys() { for (const p of this.entries()) yield p[0]; }
  *values() { for (const p of this.entries()) yield p[1]; }
}
Object.defineProperty(Headers.prototype, Symbol.iterator, { value: Headers.prototype.entries, writable: true, configurable: true }); tag(Headers);

// Turns any accepted body value into bytes and a content type.
const extract = b => {
  if (typeof b === 'string') return [$.encode(b), 'text/plain;charset=UTF-8'];
  if (b instanceof Blob) return [bytes(b), b.type || null];
  if (b instanceof ArrayBuffer || ArrayBuffer.isView(b)) return [bytesOf(b).slice(), null];
  if (b instanceof URLSearchParams) return [$.encode(b.toString()), 'application/x-www-form-urlencoded;charset=UTF-8'];
  if (b instanceof FormData) {
    const s = '----FormBoundary' + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2), q = v => v.replace(/\r\n?|\n/g, '%0D%0A').replaceAll('"', '%22'), o = [];
    for (const [k, v] of $.formList(b)) if (typeof v === 'string') o.push($.encode(`--${s}\r\nContent-Disposition: form-data; name="${q(k)}"\r\n\r\n${v.replace(/\r\n?|\n/g, '\r\n')}\r\n`)); else o.push($.encode(`--${s}\r\nContent-Disposition: form-data; name="${q(k)}"; filename="${q(v.name)}"\r\nContent-Type: ${v.type || 'application/octet-stream'}\r\n\r\n`), bytes(v), $.encode('\r\n'));
    o.push($.encode(`--${s}--\r\n`)); return [join(o), 'multipart/form-data; boundary=' + s];
  }
  return [$.encode(`${b}`), 'text/plain;charset=UTF-8'];
};
$.extract = extract;
const readAll = async s => { const r = s.getReader(), o = []; for (;;) { const { done, value } = await r.read(); if (done) return join(o); if (!(value instanceof Uint8Array)) throw new TypeError('Received non-Uint8Array chunk'); o.push(value); } };
$.readAll = readAll;
const multipart = (b, type) => {
  const m = /boundary="?([^";]+)"?/i.exec(type), f = new FormData(); if (!m) throw new TypeError('Failed to fetch'); let s = ''; for (let i = 0; i < b.length; i += 8192) s += String.fromCharCode(...b.subarray(i, i + 8192)); const raw = x => Uint8Array.from(x, c => c.charCodeAt(0));
  for (const p of s.split('--' + m[1]).slice(1, -1)) { const i = p.indexOf('\r\n\r\n'), h = $.decode(raw(p.slice(0, i))), v = raw(p.slice(i + 4, -2)), n = /name="([^"]*)"/.exec(h)?.[1] ?? '', fn = /filename="([^"]*)"/.exec(h); f.append(n, fn ? new File([v], fn[1], { type: /content-type:\s*(.+)/i.exec(h)?.[1].trim() ?? 'text/plain' }) : $.decode(v)); }
  return f;
};
// Body state: {bytes} or {stream}, plus whether it was used.
class Body {
  #s = null; #used = false;
  static { $.setBody = (o, s) => { o.#s = s; }; $.getBody = o => o.#s; $.useBody = o => { o.#used = true; }; }
  get body() { const s = this.#s; if (!s) return null; if (!s.stream) { const b = s.bytes; s.stream = new ReadableStream({ type: 'bytes', start(c) { if (b.length) c.enqueue(b.slice()); c.close(); } }); } return s.stream; }
  get bodyUsed() { return this.#used || !!this.#s?.stream && $.disturbed(this.#s.stream); }
  async #take() { if (this.bodyUsed || this.#s?.stream?.locked) throw new TypeError('body stream already read'); const s = this.#s; if (!s) return new Uint8Array(0); this.#used = true; if (s.wait) return s.wait(); return s.stream ? readAll(s.stream) : s.bytes; }
  async arrayBuffer() { const b = await this.#take(); return b.byteLength === b.buffer.byteLength ? b.buffer : b.slice().buffer; }
  async bytes() { return this.#take(); }
  async text() { return $.decode(await this.#take()); }
  async json() { return JSON.parse($.decode(await this.#take())); }
  async blob() { return new Blob([await this.#take()], { type: this.headers.get('content-type') ?? '' }); }
  async formData() { const t = this.headers.get('content-type') ?? '', b = await this.#take(); if (/^multipart/i.test(t)) return multipart(b, t); if (!/urlencoded/i.test(t)) throw new TypeError('Failed to fetch'); const f = new FormData(); for (const [k, v] of new URLSearchParams($.decode(b))) f.append(k, v); return f; }
}
const init = (o, b, h) => { if (b === null || b === undefined) return; if (b instanceof ReadableStream) { if (b.locked) throw new TypeError('ReadableStream is locked'); $.setBody(o, { stream: b }); return; } const [x, t] = extract(b); $.setBody(o, { bytes: x }); if (t && !h.has('content-type')) h.set('content-type', t); };
const copy = o => { const s = $.getBody(o); if (!s) return null; if (s.wait && !s.stream) { let w; const g = () => w ??= s.wait(); const a = { get stream() { return this.s ??= lazy(g); }, set stream(v) {}, wait: g }; $.setBody(o, a); return { get stream() { return this.s ??= lazy(g); }, set stream(v) {}, wait: g }; } if (s.stream) { const [a, b] = s.stream.tee(); $.setBody(o, { stream: a }); return { stream: b }; } return { bytes: s.bytes }; };
const lazy = g => new ReadableStream({ async pull(c) { const b = await g(); if (b.length) c.enqueue(b.slice()); c.close(); } });
const METHODS = /^(delete|get|head|options|post|put|patch)$/i;
class Request extends Body {
  #o;
  constructor(input, o = {}) {
    super(); o ??= {}; const p = input instanceof Request ? input : null; if (p?.bodyUsed && o.body === undefined) throw new TypeError("Failed to construct 'Request': Cannot construct a Request with a Request object that has already been used."); const u = p ? p.url : $.url(`${input}`, $.base()); if (u === null) throw new TypeError(`Failed to construct 'Request': Failed to parse URL from ${input}`);
    let m = `${o.method ?? p?.method ?? 'GET'}`; if (!token.test(m) || /^(connect|trace|track)$/i.test(m)) throw new TypeError(`Failed to construct 'Request': '${m}' is not a valid HTTP method.`); if (METHODS.test(m) && !/^patch$/i.test(m)) m = m.toUpperCase();
    const pick = (k, d) => o[k] !== undefined ? o[k] : p ? p[k] : d; this.#o = { url: u, method: m, headers: new Headers(o.headers ?? p?.headers), mode: pick('mode', 'cors'), credentials: pick('credentials', 'same-origin'), cache: pick('cache', 'default'), redirect: pick('redirect', 'follow'), referrer: pick('referrer', 'about:client'), referrerPolicy: pick('referrerPolicy', ''), integrity: pick('integrity', ''), keepalive: !!pick('keepalive', false), signal: o.signal ?? p?.signal ?? new AbortController().signal, destination: '', duplex: 'half' };
    const b = o.body !== undefined ? o.body : null; if ((b !== null || p && $.getBody(p) && o.body === undefined) && (m === 'GET' || m === 'HEAD')) throw new TypeError("Failed to construct 'Request': Request with GET/HEAD method cannot have body."); if (b !== null) init(this, b, this.#o.headers); else if (p && $.getBody(p)) { $.setBody(this, $.getBody(p)); $.useBody(p); }
  }
  static { for (const k of ['url', 'method', 'headers', 'mode', 'credentials', 'cache', 'redirect', 'referrer', 'referrerPolicy', 'integrity', 'keepalive', 'signal', 'destination', 'duplex']) Object.defineProperty(this.prototype, k, { get() { return this.#o[k]; }, enumerable: true, configurable: true }); }
  clone() { if (this.bodyUsed) throw new TypeError("Failed to execute 'clone' on 'Request': Request body is already used"); const s = copy(this), r = new Request(this.url, { ...this.#o, method: this.method }); $.setBody(r, s); return r; }
}
tag(Request);
const nobody = s => s === 101 || s === 204 || s === 205 || s === 304;
class Response extends Body {
  #o = { url: '', status: 200, statusText: '', headers: null, type: 'default', redirected: false };
  constructor(b = null, o = {}) { super(); o ??= {}; const s = o.status === undefined ? 200 : +o.status; if (!(s >= 200 && s <= 599)) throw new RangeError(`Failed to construct 'Response': The status provided (${o.status}) is outside the range [200, 599].`); this.#o.status = s; this.#o.statusText = `${o.statusText ?? ''}`; this.#o.headers = new Headers(o.headers); if (b !== null && nobody(s)) throw new TypeError("Failed to construct 'Response': Response with null body status cannot have body"); init(this, b, this.#o.headers); }
  static { for (const k of ['url', 'status', 'statusText', 'headers', 'type', 'redirected']) Object.defineProperty(this.prototype, k, { get() { return this.#o[k]; }, enumerable: true, configurable: true }); $.makeResponse = (o, s) => { const r = new Response(); Object.assign(r.#o, o); $.setBody(r, s); return r; }; }
  get ok() { return this.status >= 200 && this.status < 300; }
  clone() { if (this.bodyUsed || $.getBody(this)?.stream?.locked) throw new TypeError("Failed to execute 'clone' on 'Response': Response body is already used"); return $.makeResponse({ ...this.#o, headers: new Headers(this.headers) }, copy(this)); }
  static error() { return $.makeResponse({ status: 0, type: 'error', headers: $.lockHeaders(new Headers()) }, null); }
  static json(v, o = {}) { const h = new Headers(o.headers); if (!h.has('content-type')) h.set('content-type', 'application/json'); const s = JSON.stringify(v); if (s === undefined) throw new TypeError('The data is not JSON serializable'); return new Response(s, { ...o, headers: h }); }
  static redirect(u, s = 302) { const h = $.url(`${u}`, $.base()); if (h === null) throw new TypeError('Failed to parse URL'); if (![301, 302, 303, 307, 308].includes(s)) throw new RangeError('Invalid status code'); return $.makeResponse({ status: s, headers: $.lockHeaders(new Headers({ location: h })) }, null); }
}
tag(Response);

const FORBID = /^(accept-charset|accept-encoding|access-control-request-headers|access-control-request-method|connection|content-length|cookie|cookie2|date|dnt|expect|host|keep-alive|origin|referer|te|trailer|transfer-encoding|upgrade|via|user-agent|proxy-.*|sec-.*)$/i;
async function fetch(input, o) {
  const r = new Request(input, o), sig = r.signal; if (sig.aborted) throw sig.reason; const s = $.getBody(r); const body = s ? s.stream && !s.bytes ? await readAll(s.stream) : s.bytes : undefined; if (s) $.useBody(r);
  const same = $.urlPart(r.url, 'origin') === location.origin || r.url.startsWith('blob:') || r.url.startsWith('data:'); if (r.mode === 'same-origin' && !same) throw new TypeError('Failed to fetch');
  return new Promise((ok, no) => {
    const start = $.now(); let id = 0, ctl = null, res = null, parts = [], end = null, dead = null, wake = null; const stop = () => { dead = sig.reason; if (id) $.cancel(id); $.drop(cb); no(dead); if (ctl) try { ctl.error(dead); } catch {} wake?.(); };
    // Chunks collect here until someone asks for a stream or for everything.
    const state = { get stream() { return this.s ??= new ReadableStream({ type: 'bytes', start: c => { ctl = c; for (const p of parts) c.enqueue(p); parts = []; if (dead) c.error(dead); else if (end) c.close(); }, cancel: () => { if (!end) $.cancel(id); } }); }, set stream(v) { this.s = v; }, wait() { if (this.s) return readAll(this.s); return new Promise((y, n) => { wake = () => dead ? n(dead) : y(parts.length === 1 ? parts[0] : join(parts)); if (end || dead) wake(); }); } };
    const cb = (k, a, b) => {
      if (k === 'head') { const none = r.method === 'HEAD' || nobody(a.status); const opaque = r.mode === 'no-cors' && !same; res = $.makeResponse(opaque ? { status: 0, type: 'opaque', headers: $.lockHeaders(new Headers()) } : { url: a.url.split('#')[0], status: a.status, statusText: a.statusText, headers: $.lockHeaders(new Headers(a.headers)), redirected: a.redirected, type: same ? 'basic' : 'cors' }, none ? null : state); ok(res); }
      else if (k === 'chunk') { const u = new Uint8Array(a); if (ctl) try { ctl.enqueue(u); } catch {} else parts.push(u); }
      else if (k === 'done') { if (!res) cb('head', a); const u = new Uint8Array(b ?? 0); if (u.length) cb('chunk', u); end = true; $.timing?.(r.url, start, 'fetch'); $.drop(cb); sig.removeEventListener('abort', stop); if (ctl) try { ctl.close(); } catch {} wake?.(); }
      else { dead = new TypeError('Failed to fetch'); $.drop(cb); sig.removeEventListener('abort', stop); no(dead); if (ctl) try { ctl.error(dead); } catch {} wake?.(); }
    };
    $.keep(cb); sig.addEventListener('abort', stop); const h = $.headerList(r.headers).filter(p => !FORBID.test(p[0])); id = $.send(r.url, r.method, h, body, { cookies: r.credentials === 'include' || r.credentials === 'same-origin' && same, redirect: { follow: 0, error: 1, manual: 2 }[r.redirect], stream: true, cors: r.mode === 'cors' }, cb);
  });
}

class XMLHttpRequestEventTarget extends EventTarget {}
$.handlers(XMLHttpRequestEventTarget.prototype, 'loadstart progress abort error load timeout loadend'); tag(XMLHttpRequestEventTarget);
class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
class XMLHttpRequest extends XMLHttpRequestEventTarget {
  #s = 0; #m; #u; #async; #h = []; #id = 0; #r = null; #b = null; #cb = null; #mime = null; #sent = false; #cache; #type = ''; #t = 0;
  timeout = 0; withCredentials = false; upload = new XMLHttpRequestUpload();
  open(m, u, a = true) { const h = $.url(`${u}`, $.base()); if (h === null) throw $.error('SyntaxError', "Failed to execute 'open' on 'XMLHttpRequest': Invalid URL"); if (!token.test(m)) throw $.error('SyntaxError', `'${m}' is not a valid HTTP method.`); this.#stop(); this.#m = METHODS.test(m) ? `${m}`.toUpperCase() : `${m}`; this.#u = h; this.#async = !!a; this.#h = []; this.#r = this.#b = null; this.#sent = false; this.#cache = undefined; this.#to(1); }
  setRequestHeader(k, v) { if (this.#s !== 1 || this.#sent) throw $.error('InvalidStateError', "The object's state must be OPENED."); if (!token.test(k)) throw $.error('SyntaxError', `'${k}' is not a valid HTTP header field name.`); if (FORBID.test(k)) return; const e = this.#h.find(p => p[0].toLowerCase() === `${k}`.toLowerCase()); if (e) e[1] += `, ${v}`; else this.#h.push([`${k}`, `${v}`.trim()]); }
  overrideMimeType(m) { this.#mime = `${m}`; }
  #to(s) { this.#s = s; this.dispatchEvent(new Event('readystatechange')); }
  #ev(n, l = 0, t = 0) { this.dispatchEvent(new ProgressEvent(n, { lengthComputable: t > 0, loaded: l, total: t })); }
  #stop() { if (this.#id) $.cancel(this.#id); this.#id = 0; clearTimeout(this.#t); if (this.#cb) $.drop(this.#cb); this.#cb = null; }
  #fail(n) { this.#stop(); this.#r = null; this.#b = null; this.#sent = false; this.#to(4); if (this.#async) { this.#ev(n); this.#ev('loadend'); } }
  send(body = null) {
    if (this.#s !== 1 || this.#sent) throw $.error('InvalidStateError', "Failed to execute 'send' on 'XMLHttpRequest': The object's state must be OPENED."); let b; if (body !== null && body !== undefined && this.#m !== 'GET' && this.#m !== 'HEAD') { if (body instanceof Document) body = new XMLSerializer().serializeToString(body); const [x, t] = extract(body); b = x; if (t && !this.#h.some(p => p[0].toLowerCase() === 'content-type')) this.#h.push(['Content-Type', t]); }
    this.#sent = true; const same = $.urlPart(this.#u, 'origin') === location.origin; let got = [], n = 0; const start = $.now();
    const cb = this.#cb = (k, a, c) => {
      if (k === 'head') { this.#r = a; this.#to(2); } else if (k === 'chunk') { const u = new Uint8Array(a); got.push(u); n += u.length; if (this.#s < 3) this.#s = 3; this.#cache = undefined; this.#b = got; this.dispatchEvent(new Event('readystatechange')); this.#ev('progress', n, +(this.getResponseHeader('content-length') ?? 0)); }
      else if (k === 'done') { this.#stop(); $.timing?.(this.#u, start, 'xmlhttprequest'); if (!this.#r) { this.#r = a; if (this.#async) this.#to(2); } if (c?.byteLength) { got.push(new Uint8Array(c)); if (this.#async) { this.#b = got; this.#to(3); } } this.#b = join(got); n = this.#b.length; got = null; this.#cache = undefined; this.#sent = false; if (this.#async) this.#ev('progress', n, n); this.#to(4); if (this.#async) { this.#ev('load', n, n); this.#ev('loadend', n, n); } }
      else this.#fail('error');
    };
    if (this.#async) { $.keep(cb); this.#ev('loadstart'); if (b?.length) { this.upload.dispatchEvent(new ProgressEvent('loadstart', { total: b.length })); this.upload.dispatchEvent(new ProgressEvent('progress', { lengthComputable: true, loaded: b.length, total: b.length })); this.upload.dispatchEvent(new ProgressEvent('load', { lengthComputable: true, loaded: b.length, total: b.length })); this.upload.dispatchEvent(new ProgressEvent('loadend')); } if (this.timeout > 0) this.#t = setTimeout(() => this.#fail('timeout'), this.timeout); }
    this.#id = $.send(this.#u, this.#m, this.#h, b, { cookies: same || this.withCredentials, cors: true, stream: this.#async, sync: !this.#async }, cb); if (!this.#async) { this.#id = 0; if (!this.#r) throw $.error('NetworkError', `Failed to execute 'send' on 'XMLHttpRequest': Failed to load '${this.#u}'.`); }
  }
  abort() { const live = this.#sent && this.#s < 4; this.#stop(); if (live) this.#fail('abort'); this.#s = 0; this.#r = null; }
  get readyState() { return this.#s; }
  get status() { return this.#r?.status ?? 0; }
  get statusText() { return this.#r?.statusText ?? ''; }
  get responseURL() { return this.#r?.url?.split('#')[0] ?? ''; }
  getResponseHeader(k) { k = `${k}`.toLowerCase(); const l = (this.#r?.headers ?? []).filter(p => p[0].toLowerCase() === k); return l.length ? l.map(p => p[1]).join(', ') : null; }
  getAllResponseHeaders() { return (this.#r?.headers ?? []).map(p => `${p[0].toLowerCase()}: ${p[1]}`).sort().map(l => l + '\r\n').join(''); }
  get responseType() { return this.#type; }
  set responseType(v) { if (['', 'arraybuffer', 'blob', 'document', 'json', 'text'].includes(v)) { this.#type = v; this.#cache = undefined; } }
  #bytes() { if (Array.isArray(this.#b)) this.#b = [join(this.#b)]; return Array.isArray(this.#b) ? this.#b[0] : this.#b ?? new Uint8Array(0); }
  #text() { const t = this.#mime ?? this.getResponseHeader('content-type') ?? ''; return $.decode(this.#bytes(), /charset="?([^";]+)/i.exec(t)?.[1]); }
  get responseText() { if (this.#type && this.#type !== 'text') throw $.error('InvalidStateError', "The value is only accessible if the object's 'responseType' is '' or 'text'."); return this.#s < 3 ? '' : this.#text(); }
  get response() { if (!this.#type || this.#type === 'text') return this.#s < 3 ? '' : this.#text(); if (this.#s !== 4 || !this.#r) return null; if (this.#cache !== undefined) return this.#cache; const b = this.#bytes(); switch (this.#type) { case 'arraybuffer': return this.#cache = b.slice().buffer; case 'blob': return this.#cache = new Blob([b], { type: this.#mime ?? this.getResponseHeader('content-type') ?? '' }); case 'json': try { return this.#cache = JSON.parse($.decode(b)); } catch { return this.#cache = null; } default: return this.#cache = this.responseXML; } }
  get responseXML() { if (this.#s !== 4 || !this.#r) return null; const t = this.#mime ?? this.getResponseHeader('content-type') ?? 'text/xml'; if (/html/.test(t) && this.#type !== 'document') return null; return /xml|html/.test(t) ? new DOMParser().parseFromString(this.#text(), /html/.test(t) ? 'text/html' : 'text/xml') : null; }
  static { for (const [i, n] of ['UNSENT', 'OPENED', 'HEADERS_RECEIVED', 'LOADING', 'DONE'].entries()) this[n] = this.prototype[n] = i; }
}
$.handlers(XMLHttpRequest.prototype, 'readystatechange'); tag(XMLHttpRequest);

let inner = false;
class AbortSignal extends EventTarget {
  #r; #a = false;
  constructor() { if (!inner) throw new TypeError('Illegal constructor'); super(); }
  static { $.signal = () => { inner = true; try { return new AbortSignal(); } finally { inner = false; } }; $.abort = (s, r) => { if (s.#a) return; s.#a = true; s.#r = r === undefined ? $.error('AbortError', 'signal is aborted without reason') : r; s.dispatchEvent(new Event('abort')); }; }
  get aborted() { return this.#a; }
  get reason() { return this.#r; }
  throwIfAborted() { if (this.#a) throw this.#r; }
  static abort(r) { const s = $.signal(); s.#a = true; s.#r = r === undefined ? $.error('AbortError', 'signal is aborted without reason') : r; return s; }
  static timeout(ms) { const s = $.signal(); setTimeout(() => $.abort(s, $.error('TimeoutError', 'signal timed out')), ms); return s; }
  static any(l) { const s = $.signal(); for (const q of l) if (q.aborted) { s.#a = true; s.#r = q.reason; return s; } for (const q of l) q.addEventListener('abort', () => $.abort(s, q.reason), { once: true }); return s; }
}
$.handlers(AbortSignal.prototype, 'abort'); tag(AbortSignal);
class AbortController { #s = $.signal(); get signal() { return this.#s; } abort(r) { $.abort(this.#s, r); } }
tag(AbortController);
return { fetch, Headers, Request, Response, Blob, File, FileList, FileReader, FormData, XMLHttpRequest, XMLHttpRequestEventTarget, XMLHttpRequestUpload, AbortController, AbortSignal };
