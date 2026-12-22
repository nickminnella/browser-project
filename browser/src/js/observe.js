const tag = C => Object.defineProperty(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
const func = (f, n) => { if (typeof f !== 'function') throw new TypeError(`Failed to construct '${n}': parameter 1 is not of type 'Function'.`); return f; };
const call = (o, f, l) => { try { f.call(o, l, o); } catch (e) { reportError(e); } };
class MutationRecord {}
tag(MutationRecord);
const watch = new Set();
const flush = () => {
  const rec = $.records(); if (!rec.length) return;
  for (const r of rec) {
    const old = r.oldValue; const m = Object.assign(new MutationRecord(), r, { oldValue: null });
    for (const o of watch) { let hit = false, keep = false; for (const [t, c] of o.on) { if (t !== r.target && !(c.subtree && (t.contains(r.target) || t.nodeType === 9 && r.target.getRootNode() === t))) continue; if (!c[r.type]) continue; if (r.type === 'attributes' && c.attributeFilter && !c.attributeFilter.includes(r.attributeName)) continue; hit = true; if (r.type === 'attributes' && c.attributeOldValue || r.type === 'characterData' && c.characterDataOldValue) keep = true; } if (hit) o.q.push(keep ? Object.assign(new MutationRecord(), m, { oldValue: old }) : m); }
  }
};
const deliver = () => { flush(); for (const o of [...watch]) if (o.q.length) call(o.me, o.f, o.q.splice(0)); };
class MutationObserver {
  #o;
  constructor(f) { this.#o = { f: func(f, 'MutationObserver'), me: this, on: new Map(), q: [] }; }
  observe(t, c = {}) { if (!(t instanceof Node)) throw new TypeError("Failed to execute 'observe' on 'MutationObserver': parameter 1 is not of type 'Node'."); c = { ...c }; if (c.attributes === undefined && (c.attributeOldValue !== undefined || c.attributeFilter !== undefined)) c.attributes = true; if (c.characterData === undefined && c.characterDataOldValue !== undefined) c.characterData = true; if (!c.childList && !c.attributes && !c.characterData) throw new TypeError("Failed to execute 'observe' on 'MutationObserver': The options object must set at least one of 'attributes', 'characterData', or 'childList' to true."); flush(); this.#o.on.set(t, c); watch.add(this.#o); $.observe(deliver); }
  disconnect() { flush(); this.#o.on.clear(); this.#o.q = []; watch.delete(this.#o); if (!watch.size) $.observe(); }
  takeRecords() { flush(); return this.#o.q.splice(0); }
}
tag(MutationObserver);

const rect = a => $.makeRect ? $.makeRect(...a) : new DOMRectReadOnly(...a);
class IntersectionObserverEntry { constructor(o) { Object.assign(this, o); } }
tag(IntersectionObserverEntry);
const live = new Set(); const tick = () => { for (const f of [...live]) f(); }; const sync = () => $.hook(tick, live.size > 0);
class IntersectionObserver {
  #f; #t = new Map(); #run; #m;
  constructor(f, o = {}) { this.#f = func(f, 'IntersectionObserver'); this.root = o?.root ?? null; const t = o?.threshold ?? 0; this.thresholds = Object.freeze((Array.isArray(t) ? t.length ? [...t] : [0] : [t]).map(Number).sort((a, b) => a - b)); if (this.thresholds.some(v => !(v >= 0 && v <= 1))) throw new RangeError("Failed to construct 'IntersectionObserver': Threshold values must be numbers between 0.0 and 1.0"); const p = `${o?.rootMargin ?? '0px'}`.trim().split(/\s+/).filter(Boolean); if (p.some(v => !/^[-+]?[\d.]+(px|%)?$/.test(v))) throw $.error('SyntaxError', "Failed to construct 'IntersectionObserver': rootMargin must be specified in pixels or percent."); const q = p.length ? p : ['0px']; this.#m = [q[0], q[1] ?? q[0], q[2] ?? q[0], q[3] ?? q[1] ?? q[0]]; this.rootMargin = this.#m.join(' '); this.#run = () => this.#check(); }
  #check() {
    const el = this.root && this.root.nodeType === 1 ? this.root : null, b = el ? $.rect(el) : [0, 0, innerWidth, innerHeight], m = this.#m.map((v, i) => v.endsWith('%') ? parseFloat(v) / 100 * (i % 2 ? b[2] : b[3]) : parseFloat(v)), rb = [b[0] - m[3], b[1] - m[0], b[2] + m[1] + m[3], b[3] + m[0] + m[2]], out = [];
    for (const [t, was] of this.#t) {
      const r = $.rect(t); let [x0, y0, x1, y1] = [r[0], r[1], r[0] + r[2], r[1] + r[3]]; let on = t.isConnected && t.checkVisibility() && (!el || el.contains(t) && el !== t);
      if (on) { for (let p = t.parentElement; p && p !== el && p !== document.documentElement && p !== document.body; p = p.parentElement) { const s = getComputedStyle(p); if (s.overflowX !== 'visible' || s.overflowY !== 'visible') { const q = $.rect(p); x0 = Math.max(x0, q[0]); y0 = Math.max(y0, q[1]); x1 = Math.min(x1, q[0] + q[2]); y1 = Math.min(y1, q[1] + q[3]); if (x1 < x0 || y1 < y0) { on = false; break; } } } x0 = Math.max(x0, rb[0]); y0 = Math.max(y0, rb[1]); x1 = Math.min(x1, rb[0] + rb[2]); y1 = Math.min(y1, rb[1] + rb[3]); if (x1 < x0 || y1 < y0) on = false; }
      const ir = on ? [x0, y0, x1 - x0, y1 - y0] : [0, 0, 0, 0], area = r[2] * r[3], ratio = on ? area > 0 ? Math.min(1, ir[2] * ir[3] / area) : 1 : 0; let k = -1; if (on) k = this.thresholds.filter(v => v <= ratio).length; if (k !== was) { this.#t.set(t, k); out.push(new IntersectionObserverEntry({ time: $.now(), target: t, isIntersecting: on && k > 0 || on && this.thresholds[0] === 0, intersectionRatio: ratio, boundingClientRect: rect(r), intersectionRect: rect(ir), rootBounds: rect(rb), isVisible: false })); }
    }
    this.#q.push(...out); if (this.#q.length) $.task(() => { const l = this.#q.splice(0); if (l.length) call(this, this.#f, l); });
  }
  #q = [];
  observe(t) { if (!(t instanceof Element)) throw new TypeError("Failed to execute 'observe' on 'IntersectionObserver': parameter 1 is not of type 'Element'."); if (!this.#t.has(t)) this.#t.set(t, null); live.add(this.#run); sync(); }
  unobserve(t) { this.#t.delete(t); if (!this.#t.size) { live.delete(this.#run); sync(); } }
  disconnect() { this.#t.clear(); live.delete(this.#run); sync(); }
  takeRecords() { return this.#q.splice(0); }
}
tag(IntersectionObserver);
class ResizeObserverEntry { constructor(o) { Object.assign(this, o); } }
tag(ResizeObserverEntry);
class ResizeObserver {
  #f; #t = new Map(); #run;
  constructor(f) { this.#f = func(f, 'ResizeObserver'); this.#run = () => { const out = []; for (const [t, w] of this.#t) { const b = t.isConnected ? $.box(t) : [0, 0, 0, 0, 0, 0], k = w.box === 'border-box' ? [b[4], b[5]] : [b[0], b[1]]; if (w.w === k[0] && w.h === k[1]) continue; w.w = k[0]; w.h = k[1]; const s = (i, z) => Object.freeze([{ inlineSize: i, blockSize: z }]); out.push(new ResizeObserverEntry({ target: t, contentRect: rect([b[2], b[3], b[0], b[1]]), borderBoxSize: s(b[4], b[5]), contentBoxSize: s(b[0], b[1]), devicePixelContentBoxSize: s(b[0] * devicePixelRatio, b[1] * devicePixelRatio) })); } if (out.length) call(this, this.#f, out); }; }
  observe(t, o) { if (!(t instanceof Element)) throw new TypeError("Failed to execute 'observe' on 'ResizeObserver': parameter 1 is not of type 'Element'."); this.#t.set(t, { w: 0, h: 0, box: o?.box, first: true }); live.add(this.#run); sync(); }
  unobserve(t) { this.#t.delete(t); if (!this.#t.size) { live.delete(this.#run); sync(); } }
  disconnect() { this.#t.clear(); live.delete(this.#run); sync(); }
}
tag(ResizeObserver);
const perf = $.perf ??= { list: [], watch: new Set() };
class PerformanceObserver {
  #o; constructor(f) { this.#o = { f: func(f, 'PerformanceObserver'), me: this, types: new Set(), q: [] }; }
  static get supportedEntryTypes() { return Object.freeze(['mark', 'measure', 'navigation', 'paint', 'resource']); }
  observe({ type, entryTypes, buffered } = {}) { for (const t of entryTypes ?? [type]) this.#o.types.add(t); perf.watch.add(this.#o); if (buffered) { const l = performance.getEntriesByType(type); if (l.length) { this.#o.q.push(...l); $.perfSend(this.#o); } } }
  disconnect() { perf.watch.delete(this.#o); this.#o.q = []; }
  takeRecords() { return this.#o.q.splice(0); }
}
$.perfSend = o => { if (o.due) return; o.due = true; $.task(() => { o.due = false; const l = o.q.splice(0); if (l.length) call(o.me, x => o.f.call(o.me, { getEntries: () => x, getEntriesByType: t => x.filter(e => e.entryType === t), getEntriesByName: n => x.filter(e => e.name === n) }, o.me), l); }); };
tag(PerformanceObserver);
class ReportingObserver { observe() {} disconnect() {} takeRecords() { return []; } }
return { MutationObserver, MutationRecord, IntersectionObserver, IntersectionObserverEntry, ResizeObserver, ResizeObserverEntry, PerformanceObserver, ReportingObserver };
