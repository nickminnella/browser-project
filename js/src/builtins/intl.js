(function (zoneAt, zoneNames) {
  "use strict";
  const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
  const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
  const CUR = { USD: "$", EUR: "€", GBP: "£", JPY: "¥", INR: "₹", CNY: "CN¥", KRW: "₩", BRL: "R$", CAD: "CA$", AUD: "A$", MXN: "MX$", NZD: "NZ$", HKD: "HK$", ILS: "₪", VND: "₫", TWD: "NT$", XAF: "FCFA", PHP: "₱" };
  const CURNAME = { USD: "US dollars", EUR: "euros", GBP: "British pounds", JPY: "Japanese yen" };
  const ZERO = new Set(["JPY", "KRW", "VND", "CLP", "ISK", "XAF", "XOF", "PYG", "UGX"]);
  const own = (o, d) => Object.fromEntries(Object.entries(d).map(([k, v]) => [k, o && o[k] !== undefined ? o[k] : v]).filter((e) => e[1] !== undefined));
  const canon = (t) => {
    if (typeof t !== "string" && typeof t !== "object" || t === null) throw new TypeError("Incorrect locale information provided");
    t = String(t);
    if (!/^[a-z]{2,3}(-[a-z]{4})?(-([a-z]{2}|\d{3}))?(-([a-z\d]{5,8}|\d[a-z\d]{3}))*(-[a-z\d](-[a-z\d]{2,8})+)*$/i.test(t)) throw new RangeError("Incorrect locale information provided");
    let ext = false;
    return t.split("-").map((p, i) => (p.length === 1 && (ext = true), i === 0 || ext ? p.toLowerCase() : p.length === 4 && /^[a-z]/i.test(p) ? p[0].toUpperCase() + p.slice(1).toLowerCase() : p.length === 2 ? p.toUpperCase() : p.toLowerCase())).join("-");
  };
  const locales = (l) => l === undefined ? [] : [...new Set((typeof l === "string" || l instanceof Locale ? [l] : Array.from(Object(l))).map(canon))];
  const pick = (l) => locales(l)[0] ?? "en-US";
  const digits = (o, dmin, dmax) => {
    const get = (k, lo, hi) => { if (o[k] === undefined) return undefined; const v = Number(o[k]); if (!(v >= lo && v <= hi)) throw new RangeError(k + " value is out of range."); return Math.floor(v); };
    let mi = get("minimumFractionDigits", 0, 100), ma = get("maximumFractionDigits", 0, 100);
    if (mi === undefined && ma === undefined) { mi = dmin; ma = dmax; } else if (mi === undefined) mi = Math.min(dmin, ma); else if (ma === undefined) ma = Math.max(dmax, mi);
    if (mi > ma) throw new RangeError("maximumFractionDigits value is out of range.");
    return { mi, ma, si: get("minimumSignificantDigits", 1, 21), sa: get("maximumSignificantDigits", 1, 21), int: get("minimumIntegerDigits", 1, 21) ?? 1 };
  };
  const fixed = (n, d) => {
    if (typeof n === "bigint") return n.toString();
    let s;
    if (d.sa !== undefined || d.si !== undefined) {
      s = n === 0 ? "0" : Number(n.toPrecision(d.sa ?? 21)).toString();
      if (/e/.test(s)) s = BigInt(Math.round(Number(s))).toString();
      const sig = s.replace(/^0\.0*|\./g, "").length, need = (d.si ?? 1) - sig;
      if (need > 0) s += (s.includes(".") ? "" : ".") + "0".repeat(need);
    } else {
      s = n >= 1e21 ? BigInt(n).toString() : n.toFixed(d.ma);
      // Correct binary artefacts such as 1.005 so halves round away from zero.
      if (n < 1e15 && d.ma < 15) { const e = Number(Math.round(Number(n + "e" + d.ma)) + "e-" + d.ma); if (Number.isFinite(e) && !/e/.test(String(e))) s = e.toFixed(d.ma); }
      if (s.includes(".")) { let k = s.length; const lo = s.indexOf(".") + 1 + d.mi; while (k > lo && s[k - 1] === "0") k--; s = s.slice(0, k).replace(/\.$/, ""); }
    }
    const [i, f] = s.split("."); return i.padStart(d.int, "0") + (f ? "." + f : "");
  };
  class NumberFormat {
    #o; #l; #d; #f;
    constructor(l, o) {
      this.#l = pick(l); o = o === undefined ? {} : Object(o);
      const st = o.style ?? "decimal"; if (!["decimal", "percent", "currency", "unit"].includes(st)) throw new RangeError("Value " + st + " out of range for Intl.NumberFormat options property style");
      if (st === "currency" && o.currency === undefined) throw new TypeError("Currency code is required with currency style.");
      if (o.currency !== undefined && !/^[a-z]{3}$/i.test(o.currency)) throw new RangeError("Invalid currency code : " + o.currency);
      const c = o.currency && String(o.currency).toUpperCase(), cd = ZERO.has(c) ? 0 : 2, compact = o.notation === "compact";
      this.#d = digits(o, st === "currency" ? cd : 0, st === "currency" ? cd : st === "percent" || compact ? 0 : 3);
      if (compact && o.maximumFractionDigits === undefined && o.minimumFractionDigits === undefined && this.#d.sa === undefined) this.#d.auto = true;
      this.#o = { style: st, currency: c, notation: o.notation ?? "standard", compactDisplay: o.compactDisplay ?? "short", signDisplay: o.signDisplay ?? "auto", useGrouping: o.useGrouping ?? (compact ? "min2" : "auto"), currencyDisplay: o.currencyDisplay ?? "symbol", currencySign: o.currencySign ?? "standard", unit: o.unit, unitDisplay: o.unitDisplay ?? "short" };
    }
    get format() { return this.#f ??= (n) => this.formatToParts(n).map((p) => p.value).join(""); }
    formatToParts(n) {
      const o = this.#o, parts = [];
      if (typeof n !== "bigint") n = Number(n);
      const neg = n < 0 || Object.is(n, -0); let v = neg ? -n : n, exp = "", body = [];
      const add = (type, value) => body.push({ type, value });
      if (v !== v) add("nan", "NaN"); else if (v === Infinity) add("infinity", "∞"); else {
        if (o.style === "percent") v = typeof v === "bigint" ? v * 100n : v * 100;
        let d = this.#d, tail;
        if (o.notation === "compact") { v = Number(v); let k = 0; while (v >= 999.5 && k < 4) { v /= 1000; k++; } if (d.auto) d = { ...d, sa: v < 100 ? 2 : 3, si: 1 }; tail = k && (o.compactDisplay === "long" ? " " + ["", "thousand", "million", "billion", "trillion"][k] : ["", "K", "M", "B", "T"][k]); }
        if (o.notation === "scientific" || o.notation === "engineering") { v = Number(v); let e = v ? Math.floor(Math.log10(v)) : 0; if (o.notation === "engineering") e = Math.floor(e / 3) * 3; v /= 10 ** e; exp = e; }
        const [i, f] = fixed(v, d).split(".");
        const g = o.useGrouping; const on = g === false || g === "false" ? false : g === "min2" ? i.length > 4 : true;
        if (on) { const h = i.length % 3 || 3; add("integer", i.slice(0, h)); for (let k = h; k < i.length; k += 3) { add("group", ","); add("integer", i.slice(k, k + 3)); } } else add("integer", i);
        if (f) { add("decimal", "."); add("fraction", f); }
        if (exp !== "") { add("exponentSeparator", "E"); if (exp < 0) add("exponentMinusSign", "-"); add("exponentInteger", String(Math.abs(exp))); }
        if (tail) { if (tail[0] === " ") { add("literal", " "); tail = tail.slice(1); } add("compact", tail); }
      }
      const zero = body.every((p) => !["integer", "fraction"].includes(p.type) || /^0*$/.test(p.value)) && v === v, sd = o.signDisplay;
      const sign = sd === "never" ? "" : neg && !(zero && (sd === "exceptZero" || sd === "negative")) ? "-" : !neg && (sd === "always" || sd === "exceptZero" && !zero && v === v) ? "+" : "";
      const acct = o.style === "currency" && o.currencySign === "accounting" && sign === "-";
      if (acct) parts.push({ type: "literal", value: "(" }); else if (sign) parts.push({ type: sign === "-" ? "minusSign" : "plusSign", value: sign });
      if (o.style === "currency" && o.currencyDisplay !== "name") { const s = o.currencyDisplay === "code" ? o.currency : o.currencyDisplay === "narrowSymbol" && /\$$/.test(CUR[o.currency] ?? "") ? "$" : CUR[o.currency] ?? o.currency; parts.push({ type: "currency", value: s }); if (/[A-Za-z]$/.test(s)) parts.push({ type: "literal", value: "\u00a0" }); }
      parts.push(...body);
      if (o.style === "percent") parts.push({ type: "percentSign", value: "%" });
      if (o.style === "currency" && o.currencyDisplay === "name") parts.push({ type: "literal", value: " " }, { type: "currency", value: CURNAME[o.currency] ?? o.currency });
      if (o.style === "unit") {
        const one = v === 1, S = { kilometer: "km", meter: "m", centimeter: "cm", mile: "mi", foot: "ft", inch: "in", kilogram: "kg", gram: "g", pound: "lb", liter: "L", celsius: "°C", fahrenheit: "°F", percent: "%", second: "sec", minute: "min", hour: "hr", day: one ? "day" : "days", week: one ? "wk" : "wks", month: one ? "mth" : "mths", year: one ? "yr" : "yrs", byte: "byte", kilobyte: "kB", megabyte: "MB", gigabyte: "GB", terabyte: "TB", bit: "bit", "kilometer-per-hour": "km/h", "mile-per-hour": "mph", millisecond: "ms" };
        const u = o.unitDisplay === "long" ? o.unit.replace(/-per-/, " per ") + (one ? "" : "s") : S[o.unit] ?? o.unit;
        if (o.unitDisplay !== "narrow" && !u.startsWith("°") && u !== "%") parts.push({ type: "literal", value: " " }); parts.push({ type: "unit", value: u });
      }
      if (acct) parts.push({ type: "literal", value: ")" });
      return parts;
    }
    formatRange(a, b) { const x = this.format(a), y = this.format(b); return x === y ? "~" + x : x + "–" + y; }
    resolvedOptions() { const d = this.#d; return own({ locale: this.#l, numberingSystem: "latn", ...this.#o, minimumIntegerDigits: d.int, ...(d.sa === undefined && d.si === undefined ? { minimumFractionDigits: d.mi, maximumFractionDigits: d.ma } : { minimumSignificantDigits: d.si ?? 1, maximumSignificantDigits: d.sa ?? 21 }), roundingIncrement: 1, roundingMode: "halfExpand", roundingPriority: "auto", trailingZeroDisplay: "auto" }, { locale: 0, numberingSystem: 0, style: 0, currency: undefined, currencyDisplay: undefined, unit: undefined, minimumIntegerDigits: 1, minimumFractionDigits: undefined, maximumFractionDigits: undefined, minimumSignificantDigits: undefined, maximumSignificantDigits: undefined, useGrouping: 0, notation: 0, compactDisplay: undefined, signDisplay: 0, roundingIncrement: 1, roundingMode: 0, roundingPriority: 0, trailingZeroDisplay: 0 }); }
  }
  const pad = (n) => String(n).padStart(2, "0");
  const offsetOf = (tz) => { const m = /^(?:UTC|GMT)?([+-])(\d\d?):?(\d\d)?$/.exec(tz); return m ? (m[1] === "-" ? -1 : 1) * (Number(m[2]) * 60 + Number(m[3] ?? 0)) : undefined; };
  const zoneOffset = (tz, t) => {
    if (tz === undefined) return -new Date(t).getTimezoneOffset(); if (/^(UTC|GMT|Etc\/(UTC|GMT))$/i.test(tz)) return 0;
    return offsetOf(tz) ?? zoneAt(tz, t)[1];
  };
  const DK = ["weekday", "year", "month", "day"], TK = ["dayPeriod", "hour", "minute", "second", "fractionalSecondDigits"];
  class DateTimeFormat {
    #o; #l; #f;
    constructor(l, o, need = "any", def = "date") {
      this.#l = pick(l); o = o === undefined ? {} : Object(o);
      const r = {}; for (const k of ["weekday", "era", "year", "month", "day", "dayPeriod", "hour", "minute", "second", "fractionalSecondDigits", "timeZoneName", "hour12", "hourCycle", "dateStyle", "timeStyle"]) if (o[k] !== undefined) r[k] = o[k];
      if (o.timeZone !== undefined) { const z = String(o.timeZone); r.timeZone = offsetOf(z) !== undefined ? z : zoneAt(z, 0)?.[0]; if (!r.timeZone) throw new RangeError("Invalid time zone specified: " + z); }
      if (r.dateStyle || r.timeStyle) {
        if ([...DK, ...TK].some((k) => r[k] !== undefined)) throw new TypeError("Can't set option when dateStyle or timeStyle is used");
        const D = { full: { weekday: "long", month: "long", day: "numeric", year: "numeric" }, long: { month: "long", day: "numeric", year: "numeric" }, medium: { month: "short", day: "numeric", year: "numeric" }, short: { month: "numeric", day: "numeric", year: "2-digit" } }[r.dateStyle];
        const T = { full: { hour: "numeric", minute: "2-digit", second: "2-digit", timeZoneName: "long" }, long: { hour: "numeric", minute: "2-digit", second: "2-digit", timeZoneName: "short" }, medium: { hour: "numeric", minute: "2-digit", second: "2-digit" }, short: { hour: "numeric", minute: "2-digit" } }[r.timeStyle];
        r.p = { ...D, ...T, join: r.dateStyle === "full" || r.dateStyle === "long" ? " at " : ", " };
      } else {
        const has = (ks) => ks.some((k) => r[k] !== undefined), d = need !== "time" && has(DK), t = need !== "date" && has(TK);
        if (!d && !t) { if (def !== "time") Object.assign(r, { year: "numeric", month: "numeric", day: "numeric" }); if (def !== "date") Object.assign(r, { hour: "numeric", minute: "2-digit", second: "2-digit" }); }
        r.p = { ...r, join: r.month === "long" ? " at " : ", " };
      }
      this.#o = r;
    }
    get format() { return this.#f ??= (d) => this.formatToParts(d).map((p) => p.value).join(""); }
    formatToParts(d) {
      const t = d === undefined ? Date.now() : Number(d); if (!Number.isFinite(t)) throw new RangeError("Invalid time value");
      const o = this.#o, p = o.p, off = zoneOffset(o.timeZone, t), x = new Date(t + off * 6e4), out = [], add = (type, value) => out.push({ type, value: String(value) }), lit = (v) => out.length && add("literal", v);
      const wd = p.weekday && (p.weekday === "long" ? DAYS[x.getUTCDay()] : p.weekday === "narrow" ? DAYS[x.getUTCDay()][0] : DAYS[x.getUTCDay()].slice(0, 3));
      const y = p.year && (p.year === "2-digit" ? pad(x.getUTCFullYear() % 100) : x.getUTCFullYear()), dd = p.day && (p.day === "2-digit" ? pad(x.getUTCDate()) : x.getUTCDate());
      if (wd) add("weekday", wd);
      if (p.month === "long" || p.month === "short" || p.month === "narrow") { const m = MONTHS[x.getUTCMonth()]; lit(", "); add("month", p.month === "long" ? m : p.month === "narrow" ? m[0] : m.slice(0, 3)); if (dd) { lit(" "); add("day", dd); } if (y) { lit(dd ? ", " : " "); add("year", y); } }
      else { let first = true; const sep = () => { lit(first ? ", " : "/"); first = false; }; if (p.month) { sep(); add("month", p.month === "2-digit" ? pad(x.getUTCMonth() + 1) : x.getUTCMonth() + 1); } if (dd) { if (wd && !p.month && !y) lit(" "); else sep(); add("day", dd); } if (y) { sep(); add("year", y); } }
      const h24 = o.hour12 === false || o.hour12 === undefined && (o.hourCycle === "h23" || o.hourCycle === "h24"), H = x.getUTCHours();
      if (p.hour || p.minute || p.second) {
        lit(p.join); let any = false; const c = () => { if (any) add("literal", ":"); any = true; };
        if (p.hour) { c(); const h = h24 ? H : H % 12 || 12; add("hour", p.hour === "2-digit" || h24 ? pad(h) : h); }
        if (p.minute) { c(); add("minute", p.hour || p.minute === "2-digit" && p.second ? pad(x.getUTCMinutes()) : x.getUTCMinutes()); }
        if (p.second) { c(); add("second", p.minute ? pad(x.getUTCSeconds()) : x.getUTCSeconds()); if (p.fractionalSecondDigits) { add("literal", "."); add("fractionalSecond", String(x.getUTCMilliseconds()).padStart(3, "0").slice(0, p.fractionalSecondDigits)); } }
        if (p.hour && !h24) { add("literal", "\u202f"); add("dayPeriod", H < 12 ? "AM" : "PM"); }
      }
      if (p.timeZoneName) { lit(" "); const s = off < 0 ? "-" : "+", a = Math.abs(off); add("timeZoneName", off === 0 ? (p.timeZoneName === "long" ? "Coordinated Universal Time" : "UTC") : "GMT" + s + Math.floor(a / 60) + (a % 60 ? ":" + pad(a % 60) : "")); }
      return out;
    }
    formatRange(a, b) { return this.format(a) + " – " + this.format(b); }
    resolvedOptions() { const { p, ...o } = this.#o; return { locale: this.#l, calendar: "gregory", numberingSystem: "latn", timeZone: "UTC", ...o }; }
  }
  class Collator {
    #o; #l; #f;
    constructor(l, o = {}) { this.#l = pick(l); this.#o = { usage: o.usage ?? "sort", sensitivity: o.sensitivity ?? "variant", ignorePunctuation: o.ignorePunctuation ?? false, collation: "default", numeric: !!o.numeric, caseFirst: o.caseFirst ?? "false" }; }
    get compare() {
      const { sensitivity: s, numeric } = this.#o; const strip = (x) => { x = String(x); if (s === "base" || s === "case") x = x.normalize("NFD").replace(/[\u0300-\u036f]/g, ""); if (s === "base" || s === "accent") x = x.toLowerCase(); return x; };
      return this.#f ??= (a, b) => { a = strip(a); b = strip(b); if (!numeric) return a.localeCompare(b); const x = a.match(/\d+|\D+/g) ?? [], y = b.match(/\d+|\D+/g) ?? []; for (let i = 0; i < Math.min(x.length, y.length); i++) { const r = /^\d/.test(x[i]) && /^\d/.test(y[i]) ? Math.sign(x[i] - y[i]) : x[i].localeCompare(y[i]); if (r) return r; } return Math.sign(x.length - y.length); };
    }
    resolvedOptions() { return { locale: this.#l, ...this.#o }; }
  }
  class PluralRules {
    #o; #l; #d;
    constructor(l, o = {}) { this.#l = pick(l); this.#o = { type: o.type ?? "cardinal" }; this.#d = digits(o, 0, 3); }
    select(n) { n = Math.abs(Number(n)); if (this.#o.type === "ordinal") { const a = n % 10, b = n % 100; return a === 1 && b !== 11 ? "one" : a === 2 && b !== 12 ? "two" : a === 3 && b !== 13 ? "few" : "other"; } return fixed(n, this.#d) === "1" ? "one" : "other"; }
    selectRange(a, b) { return "other"; }
    resolvedOptions() { return { locale: this.#l, ...this.#o, minimumIntegerDigits: this.#d.int, minimumFractionDigits: this.#d.mi, maximumFractionDigits: this.#d.ma, pluralCategories: this.#o.type === "ordinal" ? ["few", "one", "two", "other"] : ["one", "other"] }; }
  }
  class ListFormat {
    #o; #l;
    constructor(l, o = {}) { this.#l = pick(l); this.#o = { type: o.type ?? "conjunction", style: o.style ?? "long" }; }
    formatToParts(list) { const v = Array.from(list), out = [], { type, style } = this.#o; v.forEach((e, i) => { if (typeof e !== "string") throw new TypeError("Iterable yielded a non-String value"); if (i) { const w = type === "unit" ? "" : type === "disjunction" ? "or " : style === "long" ? "and " : style === "short" ? "& " : ""; const last = i === v.length - 1; out.push({ type: "literal", value: style === "narrow" && type === "unit" ? " " : last && w ? (v.length === 2 ? " " : ", ") + w : ", " }); } out.push({ type: "element", value: e }); }); return out; }
    format(list) { return this.formatToParts(list).map((p) => p.value).join(""); }
    resolvedOptions() { return { locale: this.#l, ...this.#o }; }
  }
  class RelativeTimeFormat {
    #o; #l; #n;
    constructor(l, o = {}) { this.#l = pick(l); this.#o = { style: o.style ?? "long", numeric: o.numeric ?? "always" }; this.#n = new NumberFormat(l); }
    format(v, u) { v = Number(v); u = String(u).replace(/s$/, ""); if (!["second", "minute", "hour", "day", "week", "month", "quarter", "year"].includes(u)) throw new RangeError("Invalid unit argument for format() '" + u + "'"); if (!Number.isFinite(v)) throw new RangeError("Invalid time value"); if (this.#o.numeric === "auto") { const s = { day: { "-1": "yesterday", 0: "today", 1: "tomorrow" }, second: { 0: "now" } }[u]?.[v] ?? (u !== "second" && u !== "day" && { "-1": ["hour", "minute"].includes(u) ? undefined : "last " + u, 0: "this " + u, 1: ["hour", "minute"].includes(u) ? undefined : "next " + u }[v]); if (s) return s; } const a = Math.abs(v), n = this.#n.format(a), neg = v < 0 || Object.is(v, -0); const S = { second: "sec.", minute: "min.", hour: "hr.", day: a === 1 ? "day" : "days", week: "wk.", month: "mo.", quarter: a === 1 ? "qtr." : "qtrs.", year: "yr." }; const w = this.#o.style === "long" ? u + (a === 1 ? "" : "s") : S[u]; return neg ? `${n} ${w} ago` : `in ${n} ${w}`; }
    formatToParts(v, u) { return [{ type: "literal", value: this.format(v, u) }]; }
    resolvedOptions() { return { locale: this.#l, ...this.#o, numberingSystem: "latn" }; }
  }
  class Segmenter {
    #o; #l;
    constructor(l, o = {}) { this.#l = pick(l); this.#o = { granularity: o.granularity ?? "grapheme" }; }
    segment(s) {
      s = String(s); const g = this.#o.granularity;
      const re = g === "word" ? /[\p{L}\p{N}\p{M}_]+(?:['’.][\p{L}\p{N}\p{M}_]+)*|\s+|[^]/gu : g === "sentence" ? /[^.!?]*(?:[.!?]+\s*|$)/gu : /\r\n|\p{Script=Hangul}|(?:[\u{1F1E6}-\u{1F1FF}]{2}|\P{M}(?:[\p{M}\u200d\ufe0f\u{1F3FB}-\u{1F3FF}](?:(?<=\u200d)\P{M})?)*|\p{M}+)/gsu;
      const all = () => [...s.matchAll(re)].filter((m) => m[0]).map((m) => ({ segment: m[0], index: m.index, input: s, ...(g === "word" ? { isWordLike: /[\p{L}\p{N}]/u.test(m[0]) } : {}) }));
      return { containing: (i = 0) => all().find((x) => i >= x.index && i < x.index + x.segment.length), [Symbol.iterator]: () => all()[Symbol.iterator]() };
    }
    resolvedOptions() { return { locale: this.#l, ...this.#o }; }
  }
  class Locale {
    #t;
    constructor(t, o = {}) { if (typeof t !== "string" && !(t instanceof Object)) throw new TypeError("First argument to Intl.Locale constructor can't be empty or missing"); this.#t = canon(t); if (o.language || o.region || o.script) this.#t = [o.language ?? this.language, o.script ?? this.script, o.region ?? this.region].filter(Boolean).join("-"); }
    get baseName() { return this.#t.split(/-[a-z\d]-/)[0]; } get language() { return this.#t.split("-")[0]; } get script() { return /-([A-Z][a-z]{3})\b/.exec(this.#t)?.[1]; } get region() { return /-([A-Z]{2}|\d{3})\b/.exec(this.baseName)?.[1]; }
    maximize() { return this; } minimize() { return this; } toString() { return this.#t; }
  }
  class DisplayNames {
    #o; #l;
    constructor(l, o) { if (!o || !o.type) throw new TypeError("Required option \"type\" must not be undefined"); this.#l = pick(l); this.#o = { style: o.style ?? "long", type: o.type, fallback: o.fallback ?? "code" }; }
    of(c) { const T = { language: { en: "English", "en-US": "American English", "en-GB": "British English", fr: "French", de: "German", es: "Spanish", it: "Italian", pt: "Portuguese", ja: "Japanese", zh: "Chinese", ko: "Korean", ru: "Russian", ar: "Arabic", hi: "Hindi", nl: "Dutch", pl: "Polish", tr: "Turkish" }, region: { US: "United States", GB: "United Kingdom", FR: "France", DE: "Germany", ES: "Spain", IT: "Italy", JP: "Japan", CN: "China", KR: "South Korea", IN: "India", BR: "Brazil", CA: "Canada", AU: "Australia", MX: "Mexico" }, currency: { USD: "US Dollar", EUR: "Euro", GBP: "British Pound", JPY: "Japanese Yen" } }; return T[this.#o.type]?.[c] ?? (this.#o.fallback === "code" ? String(c) : undefined); }
    resolvedOptions() { return { locale: this.#l, ...this.#o }; }
  }
  const I = {};
  const def = (o, k, v) => Object.defineProperty(o, k, { value: v, writable: true, enumerable: false, configurable: true });
  for (const C of [NumberFormat, DateTimeFormat, Collator, PluralRules, ListFormat, RelativeTimeFormat, Segmenter, Locale, DisplayNames]) {
    const callable = C === NumberFormat || C === DateTimeFormat || C === Collator;
    const F = callable ? new Proxy(C, { apply: (t, _, a) => new t(...a) }) : C;
    def(I, C.name, F); if (callable) def(C.prototype, "constructor", F);
    if (C !== Locale) def(C, "supportedLocalesOf", (l) => locales(l));
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: "Intl." + C.name, configurable: true });
  }
  def(I, "getCanonicalLocales", (l) => locales(l));
  def(I, "supportedValuesOf", (k) => { const v = { calendar: ["gregory"], collation: ["default"], currency: Object.keys(CUR).sort(), numberingSystem: ["latn"], timeZone: zoneNames().sort(), unit: ["day", "hour", "kilometer", "meter", "minute", "second"] }[k]; if (!v) throw new RangeError("Invalid key : " + k); return v; });
  def(I, "%date", (d, l, o, kind) => Number.isNaN(d.getTime()) ? "Invalid Date" : new DateTimeFormat(l, o, kind, kind === "any" ? "all" : kind).format(d));
  def(I, "%temporal", (t, l, o, kind, timeZone) => {
    o = o === undefined ? {} : Object(o);
    if (timeZone !== undefined) { if (kind === "any" && o.timeZone !== undefined) throw new TypeError("The time zone comes from the object"); o = { ...o, timeZone }; }
    const month = kind === "year-month" ? { year: "numeric", month: "numeric" } : kind === "month-day" ? { month: "numeric", day: "numeric" } : undefined;
    if (!month) return new DateTimeFormat(l, o, kind, kind === "any" ? "all" : kind).format(t);
    return new DateTimeFormat(l, DK.some((k) => o[k] !== undefined) ? o : { ...o, ...month }, "date", "date").format(t);
  });
  return I;
})
