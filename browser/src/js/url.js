const esc = s => $.formText(s);
class URLSearchParams {
  #l = []; #u = null;
  constructor(init = '') {
    if (init !== null && typeof init === 'object' || typeof init === 'function') {
      if (init instanceof URLSearchParams) this.#l = init.#l.map(p => [...p]);
      else if (init[Symbol.iterator]) for (const p of init) { const q = [...p]; if (q.length !== 2) throw new TypeError('Each query pair must be an iterable [name, value] tuple'); this.#l.push([`${q[0]}`.toWellFormed(), `${q[1]}`.toWellFormed()]); }
      else for (const k of Reflect.ownKeys(init)) if (typeof k === 'string' && Object.getOwnPropertyDescriptor(init, k)?.enumerable) this.#l.push([k.toWellFormed(), `${init[k]}`.toWellFormed()]);
    } else this.#l = parse(`${init}`.replace(/^\?/, ''));
  }
  static { $.linkParams = (p, u, q) => { p.#u = u; p.#l = parse(q); }; $.paramList = p => p.#l; $.isParams = p => #l in p; }
  #up() { this.#u?.(this.toString()); }
  append(k, v) { this.#l.push([`${k}`.toWellFormed(), `${v}`.toWellFormed()]); this.#up(); }
  delete(k, v) { k = `${k}`; this.#l = this.#l.filter(p => p[0] !== k || v !== undefined && p[1] !== `${v}`); this.#up(); }
  get(k) { k = `${k}`; return this.#l.find(p => p[0] === k)?.[1] ?? null; }
  getAll(k) { k = `${k}`; return this.#l.filter(p => p[0] === k).map(p => p[1]); }
  has(k, v) { k = `${k}`; return this.#l.some(p => p[0] === k && (v === undefined || p[1] === `${v}`)); }
  set(k, v) { k = `${k}`; const i = this.#l.findIndex(p => p[0] === k); if (i < 0) this.#l.push([k, `${v}`]); else { this.#l[i][1] = `${v}`.toWellFormed(); this.#l = this.#l.filter((p, j) => j <= i || p[0] !== k); } this.#up(); }
  sort() { this.#l.sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0); this.#up(); }
  forEach(f, t) { for (const [k, v] of this) f.call(t, v, k, this); }
  get size() { return this.#l.length; }
  toString() { return $.formEncode(this.#l); }
  *entries() { for (let i = 0; i < this.#l.length; i++) yield [...this.#l[i]]; }
  *keys() { for (const p of this.entries()) yield p[0]; }
  *values() { for (const p of this.entries()) yield p[1]; }
}
const un = s => { s = s.replaceAll('+', ' '); if (!s.includes('%')) return s; try { return decodeURIComponent(s); } catch { return $.percent(s); } };
const parse = s => s ? s.split('&').filter(Boolean).map(p => { const i = p.indexOf('='); return i < 0 ? [un(p), ''] : [un(p.slice(0, i)), un(p.slice(i + 1))]; }) : [];
$.formEncode = l => l.map(p => esc(p[0]) + '=' + esc(p[1])).join('&');
Object.defineProperty(URLSearchParams.prototype, Symbol.iterator, { value: URLSearchParams.prototype.entries, writable: true, configurable: true });
Object.defineProperty(URLSearchParams.prototype, Symbol.toStringTag, { value: 'URLSearchParams', configurable: true });
let blobs = 0;
class URL {
  #h; #p = null;
  constructor(url, base) {
    if (!arguments.length) throw new TypeError("Failed to construct 'URL': 1 argument required, but only 0 present.");
    this.#h = $.url(`${url}`, base === undefined ? undefined : `${base}`);
    if (this.#h === null) throw new TypeError(`Failed to construct 'URL': Invalid ${base !== undefined && $.url(`${base}`) === null ? 'base ' : ''}URL`);
  }
  static canParse(u, b) { return $.url(`${u}`, b === undefined ? undefined : `${b}`) !== null; }
  static parse(u, b) { try { return new URL(u, b); } catch { return null; } }
  static createObjectURL(b) { const u = `blob:${location.origin}/${++blobs}-${Math.random().toString(16).slice(2)}`; if (!(b instanceof Blob)) { if (b && typeof b === 'object') return u; throw new TypeError("Failed to execute 'createObjectURL' on 'URL': Overload resolution failed."); } $.blob(u, $.bytes(b), b.type); return u; }
  static revokeObjectURL(u) { $.blob(`${u}`); }
  get href() { return this.#h; }
  set href(v) { const h = $.url(`${v}`); if (h === null) throw new TypeError("Failed to set the 'href' property on 'URL': Invalid URL"); this.#h = h; this.#sync(); }
  #sync() { if (this.#p) $.linkParams(this.#p, q => { this.#h = $.urlSet(this.#h, 'search', q); }, $.urlPart(this.#h, 'search').slice(1)); }
  get searchParams() { if (!this.#p) { this.#p = new URLSearchParams(); this.#sync(); } return this.#p; }
  get(n) { return $.urlPart(this.#h, n); }
  static { delete this.prototype.get; for (const n of ['protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin']) Object.defineProperty(this.prototype, n, { get() { return $.urlPart(this.#h, n); }, set: n === 'origin' ? undefined : function (v) { this.#h = $.urlSet(this.#h, n, `${v}`); if (n === 'search') this.#sync(); }, enumerable: true, configurable: true }); }
  toString() { return this.#h; }
  toJSON() { return this.#h; }
}
Object.defineProperty(URL.prototype, Symbol.toStringTag, { value: 'URL', configurable: true });
return { URL, URLSearchParams };
