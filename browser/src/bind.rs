//! The bridge between scripts and the page: wrappers, interface objects,
//! events, timers and window. DOM classes live in `node.rs` and `elem.rs`;
//! less common APIs are JavaScript files that are evaluated on first use.
use crate::css::{self, Rule};
use crate::dom::*;
use crate::net::{Request, Response, Url};
use crate::page::*;
pub use js::builtins::arg;
use js::builtins::ctor_with;
use js::gc::{Marker, RVec};
use js::object::Desc;
use js::object::*;

use js::value::*;
use js::{Res, Vm};
use std::rc::Rc;
use std::time::{Duration, Instant};

// Kinds of host object.
pub const T_NODE: u32 = 1;
pub const T_EVENT: u32 = 2;
pub const T_TARGET: u32 = 3;
pub const T_COLL: u32 = 4;
pub const T_TOKENS: u32 = 5;
pub const T_DATASET: u32 = 6;
pub const T_STYLE: u32 = 7;
pub const T_STORE: u32 = 8;
pub const T_CTX: u32 = 9;
pub const T_PATH: u32 = 10;
pub const T_PAINT: u32 = 11;
pub const T_GL: u32 = 12;
pub const T_GLOBJ: u32 = 13;
pub const T_GLLOC: u32 = 14;

pub const BUBBLES: u32 = 1;
pub const CANCEL: u32 = 2;
pub const COMPOSED: u32 = 4;
const STOP: u32 = 8;
const STOP_NOW: u32 = 16;
const PREVENTED: u32 = 32;
const LIVE: u32 = 64;
const TRUSTED: u32 = 256;
const PASSIVE: u32 = 512;

/// Something events can be sent to.
#[derive(Clone, Copy, PartialEq)]
pub enum Tgt {
    Win,
    Node(Id),
    Obj(Obj),
}
/// A defined custom element.
pub struct Custom {
    pub ctor: Value,
    pub observed: Vec<Name>,
    pub cbs: [Value; 4],
    pub extends: Option<Name>,
}

// ---------------------------------------------------------------- helpers
pub fn sarg(vm: &mut Vm, x: &[Value], i: usize) -> Res<String> {
    vm.to_rust(arg(x, i))
}
pub fn farg(vm: &mut Vm, x: &[Value], i: usize) -> Res<f32> {
    let v = arg(x, i);
    Ok(if v.is_undef() { 0.0 } else { vm.to_num(v)? as f32 })
}
/// Optional member of an options object.
pub fn opt(vm: &mut Vm, o: Value, k: &str) -> Res<Value> {
    match o.to_obj() {
        Some(o) => vm.get_str(o, k),
        None => Ok(Value::UNDEF),
    }
}
pub fn put(vm: &mut Vm, o: Obj, k: &str, v: Value) {
    let k = vm.key(k);
    vm.define(o, k, v, WEC);
}
pub fn need(vm: &mut Vm, x: &[Value], n: usize) -> Res<()> {
    if x.len() >= n {
        return Ok(());
    }
    let m = format!("{n} argument{} required, but only {} present.", if n == 1 { "" } else { "s" }, x.len());
    vm.type_err(&m)
}
pub fn dom_err<T>(vm: &mut Vm, name: &str, msg: &str) -> Res<T> {
    let e = dom_exception(vm, name, msg);
    Err(e)
}
fn dom_exception(vm: &mut Vm, name: &str, msg: &str) -> Value {
    let p = proto(vm, "DOMException");
    let e = vm.new_error(js::P::Error, msg);
    let o = e.as_obj();
    vm.set_proto_raw(o, Some(p));
    let n = vm.str(name);
    let k = vm.intern("name");
    vm.define(o, k, n, WC);
    let code = CODES.split(' ').position(|c| c == name).map_or(0, |i| i as i32 + 1);
    let k = vm.intern("code");
    vm.define(o, k, Value::int(code), WC);
    e
}
const CODES: &str = "IndexSizeError - HierarchyRequestError WrongDocumentError InvalidCharacterError - NoModificationAllowedError NotFoundError NotSupportedError InUseAttributeError InvalidStateError SyntaxError InvalidModificationError NamespaceError InvalidAccessError - TypeMismatchError SecurityError NetworkError AbortError URLMismatchError QuotaExceededError TimeoutError InvalidNodeTypeError DataCloneError";

pub fn host(
    vm: &mut Vm,
    proto: Obj,
    ty: u32,
    id: u64,
    ex: Option<&'static Exotic>,
    any: Option<Box<dyn std::any::Any>>,
) -> Obj {
    let x = ex.is_some();
    let mut o =
        vm.new_obj_with(Some(proto), Class::Host, Internal::Host(Box::new(HostData { ty, id, ex, vals: vec![], any })));
    if x {
        o.flags |= F_EXOTIC;
    }
    o
}
/// The host data of `this` when it has the right kind.
pub fn this<'a>(vm: &mut Vm, t: Value, ty: u32) -> Res<&'a mut HostData> {
    if let Some(o) = t.to_obj() {
        if let Some(h) = o.host() {
            if h.ty == ty {
                return Ok(h);
            }
        }
    }
    vm.type_err("Illegal invocation")
}
pub fn node(vm: &mut Vm, t: Value) -> Res<Id> {
    if let Some(h) = t.to_obj().and_then(|o| o.host()) {
        if h.ty == T_NODE {
            return Ok(h.id as Id);
        }
    }
    vm.type_err("Illegal invocation")
}
pub fn node_arg(vm: &mut Vm, x: &[Value], i: usize) -> Res<Id> {
    if let Some(h) = arg(x, i).to_obj().and_then(|o| o.host()) {
        if h.ty == T_NODE {
            return Ok(h.id as Id);
        }
    }
    let m = format!("parameter {} is not of type 'Node'.", i + 1);
    vm.type_err(&m)
}
/// The JavaScript object for a node; null for 0.
pub fn wrap(vm: &mut Vm, i: Id) -> Value {
    let p = pg();
    if i == 0 {
        return Value::NULL;
    }
    if let Some(o) = p.d.n(i).wrap {
        return Value::obj(o);
    }
    let pr = proto(vm, crate::node::interface(&p.d, i));
    let ex = if matches!(p.d.tag(i), "form" | "select") { Some(&crate::elem::NAMED) } else { None };
    let o = host(vm, pr, T_NODE, i as u64, ex, None);
    p.d.m(i).wrap = Some(o);
    Value::obj(o)
}
pub fn wraps(vm: &mut Vm, v: &[Id]) -> Vec<Value> {
    v.iter().map(|i| wrap(vm, *i)).collect()
}
pub fn tgt_value(vm: &mut Vm, t: Tgt) -> Value {
    match t {
        Tgt::Win => Value::obj(vm.global),
        Tgt::Node(i) => wrap(vm, i),
        Tgt::Obj(o) => Value::obj(o),
    }
}

// ---------------------------------------------------------------- interfaces
/// name, parent, tags, reflected attributes ("prop[=attr][:kind[default]]",
/// kinds: B boolean, I integer, U URL, F float, L limited lower-case).
pub static IFACES: &[(&str, &str, &str, &str)] = &[
    ("EventTarget", "", "", ""), ("Node", "EventTarget", "", ""), ("CharacterData", "Node", "", ""), ("Text", "CharacterData", "", ""), ("CDATASection", "Text", "", ""), ("Comment", "CharacterData", "", ""), ("ProcessingInstruction", "CharacterData", "", ""), ("DocumentType", "Node", "", ""), ("DocumentFragment", "Node", "", ""), ("ShadowRoot", "DocumentFragment", "", ""), ("Document", "Node", "", ""), ("HTMLDocument", "Document", "", ""), ("XMLDocument", "Document", "", ""), ("Window", "EventTarget", "", ""),
    ("Element", "Node", "", "id className=class slot ariaLabel=aria-label ariaHidden=aria-hidden ariaExpanded=aria-expanded ariaPressed=aria-pressed ariaSelected=aria-selected ariaChecked=aria-checked ariaDisabled=aria-disabled ariaCurrent=aria-current ariaLive=aria-live ariaModal=aria-modal ariaValueNow=aria-valuenow ariaValueText=aria-valuetext role"),
    ("HTMLElement", "Element", "", "title lang dir:L hidden:B accessKey=accesskey nonce autofocus:B enterKeyHint=enterkeyhint inputMode=inputmode autocapitalize popover:L inert:B translate:L"),
    ("SVGElement", "Element", "", ""), ("SVGGraphicsElement", "SVGElement", "", ""), ("SVGGeometryElement", "SVGGraphicsElement", "", ""), ("SVGSVGElement", "SVGGraphicsElement", "", ""), ("SVGPathElement", "SVGGeometryElement", "", ""), ("MathMLElement", "Element", "", ""), ("HTMLUnknownElement", "HTMLElement", "", ""),
    ("HTMLAnchorElement", "HTMLElement", "a", "target download rel hreflang type ping name referrerPolicy=referrerpolicy"), ("HTMLAreaElement", "HTMLElement", "area", "alt coords shape target rel"), ("HTMLMediaElement", "HTMLElement", "", "src:U autoplay:B loop:B controls:B defaultMuted=muted:B preload:L crossOrigin=crossorigin"), ("HTMLAudioElement", "HTMLMediaElement", "audio", ""), ("HTMLVideoElement", "HTMLMediaElement", "video", "poster:U width:I height:I playsInline=playsinline:B"),
    ("HTMLBRElement", "HTMLElement", "br", "clear"), ("HTMLBaseElement", "HTMLElement", "base", "href:U target"), ("HTMLBodyElement", "HTMLElement", "body", "text link vLink=vlink aLink=alink bgColor=bgcolor background"), ("HTMLButtonElement", "HTMLElement", "button", "disabled:B name value formAction=formaction:U formMethod=formmethod:L formNoValidate=formnovalidate:B formTarget=formtarget"), ("HTMLCanvasElement", "HTMLElement", "canvas", ""), ("HTMLDListElement", "HTMLElement", "dl", ""), ("HTMLDataElement", "HTMLElement", "data", "value"), ("HTMLDataListElement", "HTMLElement", "datalist", ""), ("HTMLDetailsElement", "HTMLElement", "details", "open:B name"), ("HTMLDialogElement", "HTMLElement", "dialog", "open:B"), ("HTMLDivElement", "HTMLElement", "div", "align"), ("HTMLEmbedElement", "HTMLElement", "embed", "src:U type width height"),
    ("HTMLFieldSetElement", "HTMLElement", "fieldset", "disabled:B name"), ("HTMLFontElement", "HTMLElement", "font", "color face size"), ("HTMLFormElement", "HTMLElement", "form", "acceptCharset=accept-charset action:U autocomplete:L enctype:L encoding=enctype:L method:Lget name noValidate=novalidate:B target rel"), ("HTMLHRElement", "HTMLElement", "hr", "align color size width noShade=noshade:B"), ("HTMLHeadElement", "HTMLElement", "head", ""), ("HTMLHeadingElement", "HTMLElement", "h1 h2 h3 h4 h5 h6", "align"), ("HTMLHtmlElement", "HTMLElement", "html", "version"), ("HTMLIFrameElement", "HTMLElement", "iframe", "src:U srcdoc name width height allow allowFullscreen=allowfullscreen:B loading:L referrerPolicy=referrerpolicy frameBorder=frameborder scrolling sandbox"),
    ("HTMLImageElement", "HTMLElement", "img", "alt srcset sizes crossOrigin=crossorigin useMap=usemap isMap=ismap:B decoding:L loading:L fetchPriority=fetchpriority:L referrerPolicy=referrerpolicy name align border hspace:I vspace:I"), ("HTMLInputElement", "HTMLElement", "input", "accept alt autocomplete defaultChecked=checked:B dirName=dirname disabled:B formAction=formaction:U formMethod=formmethod:L formNoValidate=formnovalidate:B max maxLength=maxlength:I-1 min minLength=minlength:I-1 multiple:B name pattern placeholder readOnly=readonly:B required:B size:I20 src:U step defaultValue=value"), ("HTMLLIElement", "HTMLElement", "li", "value:I type"), ("HTMLLabelElement", "HTMLElement", "label", "htmlFor=for"), ("HTMLLegendElement", "HTMLElement", "legend", "align"), ("HTMLLinkElement", "HTMLElement", "link", "href:U crossOrigin=crossorigin rel as:L media integrity hreflang type referrerPolicy=referrerpolicy disabled:B imageSrcset=imagesrcset"), ("HTMLMapElement", "HTMLElement", "map", "name"), ("HTMLMenuElement", "HTMLElement", "menu", ""), ("HTMLMetaElement", "HTMLElement", "meta", "name httpEquiv=http-equiv content scheme media"), ("HTMLMeterElement", "HTMLElement", "meter", "value:F min:F max:F1 low:F high:F1 optimum:F0.5"), ("HTMLModElement", "HTMLElement", "ins del", "cite:U dateTime=datetime"), ("HTMLOListElement", "HTMLElement", "ol", "reversed:B start:I1 type"), ("HTMLObjectElement", "HTMLElement", "object", "data:U type name width height"), ("HTMLOptGroupElement", "HTMLElement", "optgroup", "disabled:B label"), ("HTMLOptionElement", "HTMLElement", "option", "disabled:B defaultSelected=selected:B"), ("HTMLOutputElement", "HTMLElement", "output", "name"), ("HTMLParagraphElement", "HTMLElement", "p", "align"), ("HTMLParamElement", "HTMLElement", "param", "name value"), ("HTMLPictureElement", "HTMLElement", "picture", ""), ("HTMLPreElement", "HTMLElement", "pre listing xmp", ""), ("HTMLProgressElement", "HTMLElement", "progress", "max:F1"), ("HTMLQuoteElement", "HTMLElement", "blockquote q", "cite:U"),
    ("HTMLScriptElement", "HTMLElement", "script", "src:U type noModule=nomodule:B defer:B crossOrigin=crossorigin integrity referrerPolicy=referrerpolicy charset"), ("HTMLSelectElement", "HTMLElement", "select", "autocomplete disabled:B multiple:B name required:B size:I"), ("HTMLSlotElement", "HTMLElement", "slot", "name"), ("HTMLSourceElement", "HTMLElement", "source", "src:U type srcset sizes media width:I height:I"), ("HTMLSpanElement", "HTMLElement", "span", ""), ("HTMLStyleElement", "HTMLElement", "style", "media type"), ("HTMLTableCaptionElement", "HTMLElement", "caption", ""), ("HTMLTableCellElement", "HTMLElement", "td th", "colSpan=colspan:I1 rowSpan=rowspan:I1 headers abbr scope:L align vAlign=valign bgColor=bgcolor width height"), ("HTMLTableColElement", "HTMLElement", "col colgroup", "span:I1 width align"), ("HTMLTableElement", "HTMLElement", "table", "align border bgColor=bgcolor cellPadding=cellpadding cellSpacing=cellspacing width summary"), ("HTMLTableRowElement", "HTMLElement", "tr", "align bgColor=bgcolor vAlign=valign"), ("HTMLTableSectionElement", "HTMLElement", "thead tbody tfoot", "align vAlign=valign"), ("HTMLTemplateElement", "HTMLElement", "template", ""), ("HTMLTextAreaElement", "HTMLElement", "textarea", "autocomplete cols:I20 dirName=dirname disabled:B maxLength=maxlength:I-1 minLength=minlength:I-1 name placeholder readOnly=readonly:B required:B rows:I2 wrap"), ("HTMLTimeElement", "HTMLElement", "time", "dateTime=datetime"), ("HTMLTitleElement", "HTMLElement", "title", ""), ("HTMLTrackElement", "HTMLElement", "track", "kind src:U srclang label default:B"), ("HTMLUListElement", "HTMLElement", "ul", "type"),
    ("HTMLCollection", "", "", ""), ("HTMLOptionsCollection", "HTMLCollection", "", ""), ("HTMLFormControlsCollection", "HTMLCollection", "", ""), ("NodeList", "", "", ""), ("RadioNodeList", "NodeList", "", ""), ("DOMTokenList", "", "", ""), ("DOMStringMap", "", "", ""), ("CSSStyleDeclaration", "", "", ""), ("Storage", "", "", ""), ("CanvasRenderingContext2D", "", "", ""), ("CanvasGradient", "", "", ""), ("CanvasPattern", "", "", ""), ("TextMetrics", "", "", ""), ("DOMException", "", "", ""),
    ("WebGLRenderingContext", "", "", ""), ("WebGL2RenderingContext", "", "", ""), ("WebGLActiveInfo", "", "", ""), ("WebGLUniformLocation", "", "", ""), ("WebGLShaderPrecisionFormat", "", "", ""), ("WebGLObject", "", "", ""), ("WebGLBuffer", "WebGLObject", "", ""), ("WebGLFramebuffer", "WebGLObject", "", ""), ("WebGLProgram", "WebGLObject", "", ""), ("WebGLRenderbuffer", "WebGLObject", "", ""), ("WebGLShader", "WebGLObject", "", ""), ("WebGLTexture", "WebGLObject", "", ""), ("WebGLVertexArrayObject", "WebGLObject", "", ""), ("WebGLQuery", "WebGLObject", "", ""), ("WebGLSampler", "WebGLObject", "", ""), ("WebGLSync", "WebGLObject", "", ""), ("WebGLTransformFeedback", "WebGLObject", "", ""),
];
/// Event interfaces: name, parent, fields with their defaults.
static EVENTS: &[(&str, &str, &str)] = &[
    ("Event", "", ""), ("CustomEvent", "Event", "detail=null"), ("UIEvent", "Event", "view=null detail=0"),
    ("MouseEvent", "UIEvent", "screenX=0 screenY=0 clientX=0 clientY=0 x=clientX=0 y=clientY=0 movementX=0 movementY=0 ctrlKey=f shiftKey=f altKey=f metaKey=f button=0 buttons=0 relatedTarget=null"), ("PointerEvent", "MouseEvent", "pointerId=0 width=1 height=1 pressure=0 tangentialPressure=0 tiltX=0 tiltY=0 twist=0 pointerType= isPrimary=f"), ("DragEvent", "MouseEvent", "dataTransfer=null"), ("WheelEvent", "MouseEvent", "deltaX=0 deltaY=0 deltaZ=0 deltaMode=0"),
    ("KeyboardEvent", "UIEvent", "key= code= location=0 ctrlKey=f shiftKey=f altKey=f metaKey=f repeat=f isComposing=f keyCode=0 charCode=0 which=keyCode=0"), ("FocusEvent", "UIEvent", "relatedTarget=null"), ("InputEvent", "UIEvent", "data=null inputType= isComposing=f dataTransfer=null"), ("CompositionEvent", "UIEvent", "data="), ("TouchEvent", "UIEvent", "touches=null targetTouches=null changedTouches=null ctrlKey=f shiftKey=f altKey=f metaKey=f"),
    ("AnimationEvent", "Event", "animationName= elapsedTime=0 pseudoElement="), ("TransitionEvent", "Event", "propertyName= elapsedTime=0 pseudoElement="), ("MessageEvent", "Event", "data=null origin= lastEventId= source=null ports=null"), ("ErrorEvent", "Event", "message= filename= lineno=0 colno=0 error=null"), ("PromiseRejectionEvent", "Event", "promise=null reason=u"), ("ProgressEvent", "Event", "lengthComputable=f loaded=0 total=0"), ("PopStateEvent", "Event", "state=null"), ("HashChangeEvent", "Event", "oldURL= newURL="), ("PageTransitionEvent", "Event", "persisted=f"), ("StorageEvent", "Event", "key=null oldValue=null newValue=null url= storageArea=null"), ("SubmitEvent", "Event", "submitter=null"), ("FormDataEvent", "Event", "formData=null"), ("CloseEvent", "Event", "wasClean=f code=0 reason="), ("ClipboardEvent", "Event", "clipboardData=null"), ("BeforeUnloadEvent", "Event", "returnValue="), ("MediaQueryListEvent", "Event", "media= matches=f"), ("AnimationPlaybackEvent", "Event", "currentTime=null timelineTime=null"), ("ToggleEvent", "Event", "oldState= newState="), ("TrackEvent", "Event", "track=null"), ("SecurityPolicyViolationEvent", "Event", "blockedURI="),
];
/// Lazily evaluated library parts and the globals each provides.
static CHUNKS: &[(&str, &str)] = &[
    (include_str!("js/url.js"), "URL URLSearchParams"),
    (include_str!("js/fetch.js"), "fetch Headers Request Response Blob File FileList FileReader FormData XMLHttpRequest XMLHttpRequestEventTarget XMLHttpRequestUpload AbortController AbortSignal"),
    (include_str!("js/streams.js"), "ReadableStream ReadableStreamDefaultReader ReadableStreamDefaultController WritableStream WritableStreamDefaultWriter TransformStream ByteLengthQueuingStrategy CountQueuingStrategy TextEncoder TextDecoder TextEncoderStream TextDecoderStream CompressionStream DecompressionStream"),
    (include_str!("js/observe.js"), "MutationObserver MutationRecord IntersectionObserver IntersectionObserverEntry ResizeObserver ResizeObserverEntry PerformanceObserver ReportingObserver"),
    (include_str!("js/dom.js"), "Range StaticRange AbstractRange Selection TreeWalker NodeIterator NodeFilter DOMParser XMLSerializer DOMRect DOMRectReadOnly DOMPoint DOMPointReadOnly DOMMatrix DOMMatrixReadOnly WebKitCSSMatrix DOMQuad NamedNodeMap Attr ValidityState DataTransfer DataTransferItemList CustomElementRegistry ElementInternals getSelection XPathResult XPathEvaluator Image Audio Option Path2D ImageData OffscreenCanvas createImageBitmap ImageBitmap TimeRanges MediaError"),
    (include_str!("js/cssom.js"), "CSSStyleSheet StyleSheet CSSRule CSSRuleList CSSStyleRule CSSMediaRule CSSGroupingRule CSSKeyframesRule CSSKeyframeRule CSSFontFaceRule CSSImportRule CSSSupportsRule CSSLayerBlockRule CSSLayerStatementRule CSSContainerRule StyleSheetList MediaList CSS MediaQueryList matchMedia FontFace FontFaceSet Animation KeyframeEffect AnimationEffect AnimationTimeline DocumentTimeline"),
    (include_str!("js/web.js"), "WebSocket EventSource MessageChannel MessagePort BroadcastChannel Worker crypto Crypto SubtleCrypto CryptoKey indexedDB IDBFactory IDBDatabase IDBTransaction IDBObjectStore IDBIndex IDBRequest IDBOpenDBRequest IDBCursor IDBCursorWithValue IDBKeyRange IDBVersionChangeEvent caches CacheStorage Cache performance Performance PerformanceEntry PerformanceMark PerformanceMeasure PerformanceNavigationTiming PerformanceResourceTiming navigator Navigator screen Screen ScreenOrientation visualViewport VisualViewport history History structuredClone customElements clientInformation scheduler "),
    // Other code refers to the parts by number, so new ones go to the end.
    (include_str!("js/wasm.js"), "WebAssembly"),
    (include_str!("js/audio.js"), "AudioContext webkitAudioContext BaseAudioContext OfflineAudioContext OfflineAudioCompletionEvent AudioNode AudioParam AudioBuffer PeriodicWave AudioDestinationNode AudioListener AudioScheduledSourceNode GainNode OscillatorNode ConstantSourceNode AudioBufferSourceNode BiquadFilterNode IIRFilterNode StereoPannerNode PannerNode DelayNode DynamicsCompressorNode AnalyserNode WaveShaperNode ChannelSplitterNode ChannelMergerNode ConvolverNode MediaElementAudioSourceNode"),
];

/// The prototype object of an interface, created on first use.
pub fn proto(vm: &mut Vm, name: &'static str) -> Obj {
    let p = pg();
    if let Some(o) = p.protos.get(name) {
        return *o;
    }
    if let Some(e) = EVENTS.iter().find(|e| e.0 == name) {
        return event_proto(vm, e);
    }
    let Some(f) = IFACES.iter().find(|f| f.0 == name) else { panic!("no interface {name}") };
    let up = if name == "DOMException" {
        vm.protos[js::P::Error as usize]
    } else if f.1.is_empty() {
        vm.protos[js::P::Object as usize]
    } else {
        proto(vm, f.1)
    };
    let o = vm.new_obj_with(Some(up), Class::Object, Internal::None);
    p.protos.insert(name, o);
    let ctor: NativeFn = match name {
        "EventTarget" => |vm, _, _| {
            let pr = ctor_proto(vm, "EventTarget")?;
            Ok(Value::obj(host(vm, pr, T_TARGET, 0, None, None)))
        },
        "Text" => |vm, _, x| {
            let s = if x.is_empty() { String::new() } else { sarg(vm, x, 0)? };
            let i = pg().d.text(&s);
            Ok(wrap(vm, i))
        },
        "Comment" => |vm, _, x| {
            let s = if x.is_empty() { String::new() } else { sarg(vm, x, 0)? };
            let i = pg().d.alloc(Data::Comment(s));
            Ok(wrap(vm, i))
        },
        "DocumentFragment" => |vm, _, _| {
            let i = pg().d.alloc(Data::Fragment(0));
            Ok(wrap(vm, i))
        },
        "DOMException" => |vm, _, x| {
            let m = if arg(x, 0).is_undef() { String::new() } else { sarg(vm, x, 0)? };
            let n = if arg(x, 1).is_undef() { "Error".into() } else { sarg(vm, x, 1)? };
            Ok(dom_exception(vm, &n, &m))
        },
        n if n.starts_with("HTML") && n.ends_with("Element") => crate::elem::html_ctor,
        _ => |vm, _, _| vm.type_err("Illegal constructor"),
    };
    let c = ctor_with(vm, name, 0, ctor, o);
    if !f.1.is_empty() {
        let cp = proto(vm, f.1);
        let k = js::string::a::constructor;
        if let Ok(v) = vm.get(cp, k) {
            vm.set_proto_raw(c, v.to_obj());
        }
    }
    js::builtins::tag(vm, o, name);
    publish(vm, name, Value::obj(c));
    crate::elem::reflect(vm, o, f.3);
    crate::node::setup(vm, name, o, c);
    crate::elem::setup(vm, name, o);
    crate::gl::api::setup(vm, name, o, c);
    o
}
/// Replaces the lazy accessor of a global by its value.
fn publish(vm: &mut Vm, name: &str, v: Value) {
    let k = vm.intern(name);
    let g = vm.global;
    if let Some(Prop::Acc(f, ..)) = vm.own_raw(g, k) {
        if f.to_obj()
            .is_some_and(|f| matches!(&f.int, Internal::Native(n) if n.f as usize == lazy as *const () as usize))
        {
            vm.define(g, k, v, WC);
        }
    }
}
/// Prototype for objects made by a base constructor or a script subclass.
pub fn ctor_proto(vm: &mut Vm, name: &'static str) -> Res<Obj> {
    if let Some(c) = vm.nt.to_obj() {
        if let Some(o) = vm.get(c, js::string::a::prototype)?.to_obj() {
            return Ok(o);
        }
    } else {
        return vm.type_err("Please use the 'new' operator, this object constructor cannot be called as a function.");
    }
    Ok(proto(vm, name))
}
fn lazy(vm: &mut Vm, _: Value, _: &[Value]) -> Res {
    let n = vm.callee.as_obj().native().data[0];
    let name = n.as_str().to_rust();
    let k = vm.intern(&name);
    let g = vm.global;
    if let Some(f) = IFACES.iter().map(|f| f.0).chain(EVENTS.iter().map(|e| e.0)).find(|f| *f == name) {
        let p = proto(vm, f);
        let v = vm.get(p, js::string::a::constructor)?;
        publish(vm, f, v);
        return Ok(v);
    }
    let c = CHUNKS.iter().position(|c| c.1.split(' ').any(|x| x == name)).unwrap();
    chunk(vm, c)?;
    Ok(match vm.own_raw(g, k) {
        Some(Prop::Data(v, _)) => v,
        _ => Value::UNDEF,
    })
}
/// Evaluates a library part and publishes what it exports.
fn chunk(vm: &mut Vm, i: usize) -> Res<()> {
    let p = pg();
    let key = ["#0", "#1", "#2", "#3", "#4", "#5", "#6", "#7", "#8", "#9"][i];
    if p.protos.contains_key(key) {
        return Ok(());
    }
    let o = vm.new_object();
    p.protos.insert(key, o);
    let h = helpers(vm);
    let f = vm.eval(&format!("(function($){{'use strict';{}\n}})", CHUNKS[i].0), "internal")?;
    let r = vm.call(f, Value::UNDEF, &[Value::obj(h)])?;
    for n in CHUNKS[i].1.split(' ') {
        let v = vm.get_str(r.as_obj(), n)?;
        if v.is_undef() {
            let k = vm.intern(n);
            let g = vm.global;
            if let Some(Prop::Acc(..)) = vm.own_raw(g, k) {
                let _ = vm.delete(g, k);
            }
        } else {
            publish(vm, n, v);
        }
    }
    Ok(())
}
/// Value of a global, unaffected by whether it was loaded yet.
/// Calls a function a library part registered under `name`.
pub fn lib(vm: &mut Vm, part: usize, name: &str, args: &[Value]) -> Res {
    chunk(vm, part)?;
    let h = helpers(vm);
    let f = vm.get_str(h, name)?;
    vm.call(f, Value::UNDEF, args)
}

/// Elements that can be reached as globals through their id or name.
static GLOBALS: Exotic = Exotic {
    get: |vm, _, k| {
        if k.is_index() || vm.key_is_sym(k) {
            return Ok(None);
        }
        let n = vm.key_name(k);
        if n.is_empty() {
            return Ok(None);
        }
        let d = &mut pg().d;
        let mut i = d.by_id(&n);
        if i == 0 {
            i = d
                .descend(DOC)
                .find(|i| {
                    matches!(d.tag(*i), "form" | "img" | "embed" | "object" | "iframe")
                        && d.attr(*i, "name") == Some(&n)
                })
                .unwrap_or(0);
        }
        if i == 0 {
            return Ok(None);
        }
        if d.tag(i) == "iframe" && d.attr(i, "id") != Some(&n) {
            let w = wrap(vm, i);
            return vm.get_str(w.as_obj(), "contentWindow").map(Some);
        }
        Ok(Some(wrap(vm, i)))
    },
    set: |_, _, _, _| Ok(false),
    delete: |_, _, _| Ok(false),
    keys: |_, _| vec![],
};

// ---------------------------------------------------------------- setup
pub fn init(vm: &mut Vm) {
    let me: *mut Page = pg();
    HOST_TRACE.with(|t| t.set(Some(trace)));
    vm.host_sweep = Some(sweep);
    vm.host_roots = Some(Box::new(move |m| {
        let p = unsafe { &mut *me };
        p.alive.clear();
        roots(p, m);
    }));
    vm.tz_offset = crate::zone::offset;
    let g = vm.global;
    let w = proto(vm, "Window");
    vm.set_proto_raw(g, Some(w));
    let up = proto(vm, "EventTarget");
    let np = host(vm, up, 0, 0, Some(&GLOBALS), None);
    vm.set_proto_raw(w, Some(np));
    for n in
        IFACES.iter().map(|f| f.0).chain(EVENTS.iter().map(|e| e.0)).chain(CHUNKS.iter().flat_map(|c| c.1.split(' ')))
    {
        let k = vm.intern(n);
        if vm.own_raw(g, k).is_some() || matches!(n, "XMLHttpRequestUpload") && false {
            continue;
        }
        let s = vm.str(n);
        let get = vm.native_fn(k, 0, lazy, vec![s]);
        let set = vm.native_fn(
            k,
            1,
            |vm, _, x| {
                let n = vm.callee.as_obj().native().data[0];
                let k = vm.key_of_str(n.as_str());
                let g = vm.global;
                vm.define(g, k, arg(x, 0), WEC);
                Ok(Value::UNDEF)
            },
            vec![s],
        );
        let _ = vm.define_own(
            g,
            k,
            Desc { get: Some(Value::obj(get)), set: Some(Value::obj(set)), mask: C | E, bits: C, ..Default::default() },
        );
    }
    for n in ["EventTarget", "Window"] {
        let p = proto(vm, n);
        let v = vm.get(p, js::string::a::constructor).unwrap();
        publish(vm, n, v);
    }
    window(vm, g);
    vm.loader = Some(Box::new(|spec, referrer| {
        let p = pg();
        let u = resolve(p, spec, referrer).ok_or_else(|| format!("Failed to resolve module specifier \"{spec}\""))?;
        let r = p.fetch_now(&u)?;
        if r.status / 100 != 2 {
            return Err(format!("{u} answered {}", r.status));
        }
        Ok((u, r.body.to_vec()))
    }));
}
/// Turns a fresh page into a worker's global scope.
pub fn start_worker(vm: &mut Vm, id: u32, name: &str) {
    let g = vm.global;
    for n in [
        "window",
        "document",
        "frames",
        "parent",
        "top",
        "frameElement",
        "opener",
        "localStorage",
        "sessionStorage",
        "alert",
        "confirm",
        "prompt",
        "open",
        "print",
        "requestIdleCallback",
        "getComputedStyle",
        "matchMedia",
        "history",
        "screen",
        "visualViewport",
        "customElements",
        "Document",
        "HTMLElement",
        "Element",
        "Window",
        "innerWidth",
        "innerHeight",
    ] {
        let k = vm.intern(n);
        let _ = vm.delete(g, k);
    }
    let s = vm.str(name);
    match lib(vm, 6, "workerStart", &[Value::int(id as i32), s]) {
        Ok(f) => {
            if let Some(e) = pg().sockets.get_mut(&id) {
                e.1 = f;
            }
        }
        Err(e) => report(vm, e),
    }
}
fn resolve(p: &Page, spec: &str, referrer: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for (k, v) in &p.import_map {
        if k == spec {
            return Some(v.clone());
        }
        if k.ends_with('/') && spec.starts_with(k.as_str()) && best.as_ref().is_none_or(|b| b.0 < k.len()) {
            best = Some((k.len(), format!("{v}{}", &spec[k.len()..])));
        }
    }
    if let Some(b) = best {
        return Some(b.1);
    }
    if spec.starts_with(['/', '.']) {
        return Url::parse(spec, Url::parse(referrer, None).as_ref().or(Some(&p.base))).map(|u| u.href());
    }
    Url::parse(spec, None).map(|u| u.href())
}
pub fn import_map(vm: &mut Vm, s: &str) {
    let v = vm.str(s);
    let Ok(o) = js::builtins::json::parse(vm, v.as_str()) else { return };
    let Some(m) = opt(vm, o, "imports").ok().and_then(|v| v.to_obj()) else { return };
    for k in vm.own_keys(m).unwrap_or_default() {
        let n = vm.key_name(k);
        if let Ok(v) = vm.get(m, k) {
            if v.is_str() {
                let t = v.as_str().to_rust();
                if let Some(u) = Url::parse(&t, Some(&pg().base)) {
                    pg().import_map.push((n, u.href()));
                }
            }
        }
    }
}

// ---- garbage collection: a node keeps its whole tree alive
fn trace(h: &HostData, m: &mut Marker) {
    match h.ty {
        T_NODE | T_TOKENS | T_DATASET | T_STYLE => {
            let p = pg();
            let i = h.id as Id;
            if i != 0 {
                let t = p.d.top(i);
                mark_tree(p, t, m);
            }
        }
        T_COLL => {
            if let Some(c) = h.any.as_ref().and_then(|a| a.downcast_ref::<crate::node::Coll>()) {
                let p = pg();
                if c.root != 0 {
                    let t = p.d.top(c.root);
                    mark_tree(p, t, m);
                }
                if c.kind == crate::node::Kind::Static {
                    for i in &c.items {
                        let t = p.d.top(*i);
                        mark_tree(p, t, m);
                    }
                }
            }
        }
        _ => {}
    }
}
fn mark_tree(p: &mut Page, t: Id, m: &mut Marker) {
    if !p.alive.insert(t) {
        return;
    }
    fn go(d: &Dom, r: Id, m: &mut Marker) {
        let mut k = r;
        while k != 0 {
            let n = d.n(k);
            if let Some(o) = n.wrap {
                m.gc(o);
            }
            if let Data::Element(e) = &n.data {
                if let Some(x) = &e.extra {
                    if let Some(g) = &x.gl {
                        // Drawing never collects, so the state is free.
                        let g = g.borrow();
                        g.wraps.values().chain(g.extensions.values()).for_each(|v| m.val(*v));
                    }
                    for s in [x.shadow, x.content] {
                        if s != 0 {
                            go(d, s, m);
                        }
                    }
                }
            }
            k = d.next_in(r, k);
        }
    }
    go(&p.d, t, m);
}
fn roots(p: &mut Page, m: &mut Marker) {
    #[cfg(feature = "v8")]
    if let Some(r) = &p.v8 {
        r.roots(m);
    }
    for o in p.protos.values() {
        m.gc(*o);
    }
    m.vals(&p.win);
    m.vals(&p.keep);
    m.val(p.event);
    m.vals(&p.hooks);
    m.val(p.observer);
    for f in p.sounds.calls.values() {
        m.val(*f);
    }
    for t in &p.timers {
        m.val(t.f);
        m.vals(&t.args);
    }
    for r in p.raf.iter().chain(&p.idle) {
        m.val(r.1);
    }
    for s in p.sockets.values() {
        m.val(s.1);
    }
    for c in p.custom.values() {
        m.val(c.ctor);
        m.vals(&c.cbs);
    }
    p.wants(&mut |v| m.val(v));
    mark_tree(p, DOC, m);
    for i in p.pins() {
        if i != 0 {
            let t = p.d.top(i);
            mark_tree(p, t, m);
        }
    }
}
/// Frees detached trees nobody can reach any more.
fn sweep() {
    let p = pg();
    let mut dead = vec![];
    for i in 1..p.d.nodes.len() as Id {
        let n = p.d.n(i);
        if n.parent != 0 || matches!(n.data, Data::Free) || p.alive.contains(&i) {
            continue;
        }
        if let Data::Fragment(h) = n.data {
            if h != 0
                && !matches!(p.d.n(h).data, Data::Free)
                && p.d.ex(h).is_some_and(|x| x.shadow == i || x.content == i)
            {
                continue;
            }
        }
        dead.push(i);
    }
    for i in dead {
        for k in p.d.descend(i).chain([i]).collect::<Vec<_>>() {
            p.freed(k);
        }
        p.d.release(i);
    }
}

// ---------------------------------------------------------------- running scripts
pub fn run_source(vm: &mut Vm, src: &str, name: &str) {
    let p = pg();
    if !p.env.scripts {
        return;
    }
    p.depth += 1;
    let r = crate::v8run::eval(vm, src, name);
    p.depth -= 1;
    if let Err(e) = r {
        report(vm, e);
    }
    checkpoint(vm);
}
/// Calls a callback, reporting what it throws.
pub fn run_cb(vm: &mut Vm, f: Value, this: Value, args: &[Value]) -> Option<Value> {
    let p = pg();
    p.depth += 1;
    let r = vm.call(f, this, args);
    p.depth -= 1;
    let r = match r {
        Ok(v) => Some(v),
        Err(e) => {
            report(vm, e);
            None
        }
    };
    checkpoint(vm);
    r
}
/// Text for the result of --eval; true when it is a rejected promise.
pub fn show(vm: &mut Vm, v: Value) -> (String, bool) {
    if let Some(o) = v.to_obj().filter(|o| o.class == Class::Promise) {
        let q = o.promise();
        let (s, x) = (q.state, q.value);
        return match s {
            0 => ("(pending promise)".into(), true),
            1 => (show(vm, x).0, false),
            _ => (vm.describe_error(x), true),
        };
    }
    if v.is_str() {
        return (v.as_str().to_rust(), false);
    }
    if v.is_obj() && !vm.is_callable(v) && v.as_obj().class != Class::Error {
        if let Ok(s) = js::builtins::json::stringify(vm, v, Value::UNDEF, Value::int(2)) {
            if s.is_str() {
                return (s.as_str().to_rust(), false);
            }
        }
    }
    (js::builtins::console::inspect(vm, v, 3), false)
}
/// Runs microtasks once no script is on the stack.
pub fn checkpoint(vm: &mut Vm) {
    let p = pg();
    if p.depth > 0 {
        return;
    }
    p.depth += 1;
    let mut n = 0;
    loop {
        crate::v8run::pump(vm);
        if p.d.records.is_empty() || n > 1000 {
            break;
        }
        n += 1;
        if p.observer.is_undef() {
            p.d.records.clear();
            break;
        }
        if let Err(e) = vm.call(p.observer, Value::UNDEF, &[]) {
            report(vm, e);
            p.d.records.clear();
        }
    }
    for q in std::mem::take(&mut vm.unhandled) {
        let v = q.promise().value;
        let e = event(
            vm,
            "PromiseRejectionEvent",
            "unhandledrejection",
            CANCEL | TRUSTED,
            &[("promise", Value::obj(q)), ("reason", v)],
        );
        if dispatch(vm, Tgt::Win, e) {
            let s = vm.describe_error(v);
            (p.env.log)("error", &format!("Uncaught (in promise) {s}"));
        }
    }
    p.depth -= 1;
    after_dom(vm);
}
pub fn report(vm: &mut Vm, e: Value) {
    let p = pg();
    let s = vm.describe_error(e);
    let first = s.lines().next().unwrap_or("").to_string();
    let msg = match e.to_obj() {
        Some(o) if o.class == Class::Error => {
            let n = vm.get(o, js::string::a::name).ok().and_then(|v| vm.to_rust(v).ok()).unwrap_or_default();
            let m = vm.get(o, js::string::a::message).ok().and_then(|v| vm.to_rust(v).ok()).unwrap_or_default();
            format!("Uncaught {n}: {m}")
        }
        _ => format!("Uncaught {first}"),
    };
    if p.event.is_null() {
        (p.env.log)("error", &format!("Uncaught {s}"));
        return;
    }
    let old = std::mem::replace(&mut p.event, Value::NULL);
    let (m, f) = (vm.str(&msg), vm.str(&p.url.href()));
    let ev = event(vm, "ErrorEvent", "error", CANCEL | TRUSTED, &[("message", m), ("filename", f), ("error", e)]);
    let ok = dispatch(vm, Tgt::Win, ev);
    p.event = old;
    if ok {
        (p.env.log)("error", &format!("Uncaught {s}"));
    }
}

// ---------------------------------------------------------------- events
/// Event slots: type, target, current target, fields, path, timestamp.
pub fn event(vm: &mut Vm, iface: &'static str, ty: &str, flags: u32, f: &[(&str, Value)]) -> Obj {
    let pr = proto(vm, iface);
    let o = host(vm, pr, T_EVENT, flags as u64, None, None);
    let t = vm.str(ty);
    let mut d = Value::UNDEF;
    if !f.is_empty() {
        let b = vm.new_object();
        for (k, v) in f {
            put(vm, b, k, *v);
        }
        d = Value::obj(b);
    }
    o.host().unwrap().vals = vec![t, Value::NULL, Value::NULL, d, Value::UNDEF, Value::num(pg().now())];
    o
}
fn event_proto(vm: &mut Vm, e: &'static (&str, &str, &str)) -> Obj {
    let up = if e.1.is_empty() { vm.protos[js::P::Object as usize] } else { proto(vm, e.1) };
    let o = vm.new_obj_with(Some(up), Class::Object, Internal::None);
    pg().protos.insert(e.0, o);
    let c = ctor_with(
        vm,
        e.0,
        1,
        |vm, _, x| {
            let name = vm.get(vm.callee.as_obj(), js::string::a::name)?.as_str().to_rust();
            let e = EVENTS.iter().find(|e| e.0 == name).unwrap();
            let pr = ctor_proto(vm, e.0)?;
            need(vm, x, 1)?;
            let t = vm.to_str(arg(x, 0))?;
            let i = arg(x, 1);
            let mut fl = 0;
            let mut d = Value::UNDEF;
            if let Some(i) = i.to_obj() {
                for (n, b) in [("bubbles", BUBBLES), ("cancelable", CANCEL), ("composed", COMPOSED)] {
                    if vm.get_str(i, n)?.truthy() {
                        fl |= b;
                    }
                }
                if e.0 != "Event" {
                    let b = vm.new_object();
                    let mut q = Some(e);
                    while let Some(z) = q {
                        for f in z.2.split(' ').filter(|f| !f.is_empty()) {
                            let n = f.split('=').next().unwrap();
                            let v = vm.get_str(i, n)?;
                            if !v.is_undef() {
                                put(vm, b, n, v);
                            }
                        }
                        q = EVENTS.iter().find(|e| e.0 == z.1);
                    }
                    d = Value::obj(b);
                }
            }
            let o = host(vm, pr, T_EVENT, fl as u64, None, None);
            o.host().unwrap().vals =
                vec![Value::str(t), Value::NULL, Value::NULL, d, Value::UNDEF, Value::num(pg().now())];
            Ok(Value::obj(o))
        },
        o,
    );
    if !e.1.is_empty() {
        let cp = proto(vm, e.1);
        if let Ok(v) = vm.get(cp, js::string::a::constructor) {
            vm.set_proto_raw(c, v.to_obj());
        }
    }
    js::builtins::tag(vm, o, e.0);
    publish(vm, e.0, Value::obj(c));
    for f in e.2.split(' ').filter(|f| !f.is_empty()) {
        let mut p = f.split('=');
        let n = p.next().unwrap();
        let a = p.next().unwrap_or("");
        let (src, def) = match p.next() {
            Some(d) => (a, d),
            None => (n, a),
        };
        let s = vm.str(src);
        let def = match def {
            "null" => Value::NULL,
            "f" => Value::FALSE,
            "u" => Value::UNDEF,
            "" => vm.str(""),
            d => Value::int(d.parse().unwrap_or(0)),
        };
        let k = vm.intern(n);
        let g = vm.native_fn(
            k,
            0,
            |vm, t, _| {
                let c = vm.callee.as_obj();
                let d = this(vm, t, T_EVENT)?.vals[3];
                if let Some(o) = d.to_obj() {
                    let k = vm.key_of_str(c.native().data[0].as_str());
                    if let Some(Prop::Data(v, _)) = vm.own_raw(o, k) {
                        return Ok(v);
                    }
                }
                Ok(c.native().data[1])
            },
            vec![s, def],
        );
        let _ = vm.define_own(
            o,
            k,
            Desc { get: Some(Value::obj(g)), set: Some(Value::UNDEF), mask: C | E, bits: C | E, ..Default::default() },
        );
    }
    let init: Option<(&str, NativeFn)> = match e.0 {
        "CustomEvent" => Some(("initCustomEvent", |vm, t, x| reinit(vm, t, x, &["detail"]))),
        "UIEvent" => Some(("initUIEvent", |vm, t, x| reinit(vm, t, x, &["view", "detail"]))),
        "MouseEvent" => Some(("initMouseEvent", |vm, t, x| {
            reinit(
                vm,
                t,
                x,
                &[
                    "view",
                    "detail",
                    "screenX",
                    "screenY",
                    "clientX",
                    "clientY",
                    "ctrlKey",
                    "altKey",
                    "shiftKey",
                    "metaKey",
                    "button",
                    "relatedTarget",
                ],
            )
        })),
        "Event" => Some(("initEvent", |vm, t, x| reinit(vm, t, x, &[]))),
        _ => None,
    };
    if let Some((n, f)) = init {
        vm.method(o, n, 3, f);
    }
    match e.0 {
        "Event" => {
            vm.getter(o, "type", |vm, t, _| Ok(this(vm, t, T_EVENT)?.vals[0]));
            vm.getter(o, "target", |vm, t, _| Ok(this(vm, t, T_EVENT)?.vals[1]));
            vm.getter(o, "srcElement", |vm, t, _| Ok(this(vm, t, T_EVENT)?.vals[1]));
            vm.getter(o, "currentTarget", |vm, t, _| Ok(this(vm, t, T_EVENT)?.vals[2]));
            vm.getter(o, "timeStamp", |vm, t, _| Ok(this(vm, t, T_EVENT)?.vals[5]));
            macro_rules! flag {
                ($n:expr, $b:expr) => {
                    vm.getter(o, $n, |vm, t, _| Ok(Value::bool(this(vm, t, T_EVENT)?.id as u32 & $b != 0)));
                };
            }
            flag!("bubbles", BUBBLES);
            flag!("cancelable", CANCEL);
            flag!("composed", COMPOSED);
            flag!("defaultPrevented", PREVENTED);
            flag!("isTrusted", TRUSTED);
            vm.getter(o, "eventPhase", |vm, t, _| Ok(Value::int((this(vm, t, T_EVENT)?.id >> 12 & 3) as i32)));
            for (i, n) in ["NONE", "CAPTURING_PHASE", "AT_TARGET", "BUBBLING_PHASE"].iter().enumerate() {
                let k = vm.intern(n);
                vm.define(o, k, Value::int(i as i32), E);
                vm.define(c, k, Value::int(i as i32), E);
            }
            vm.method(o, "preventDefault", 0, |vm, t, _| {
                let h = this(vm, t, T_EVENT)?;
                if h.id as u32 & CANCEL != 0 && h.id as u32 & PASSIVE == 0 {
                    h.id |= PREVENTED as u64;
                }
                Ok(Value::UNDEF)
            });
            vm.method(o, "stopPropagation", 0, |vm, t, _| {
                this(vm, t, T_EVENT)?.id |= STOP as u64;
                Ok(Value::UNDEF)
            });
            vm.method(o, "stopImmediatePropagation", 0, |vm, t, _| {
                this(vm, t, T_EVENT)?.id |= (STOP | STOP_NOW) as u64;
                Ok(Value::UNDEF)
            });
            vm.method(o, "composedPath", 0, |vm, t, _| {
                let v = match this(vm, t, T_EVENT)?.vals[4].to_obj() {
                    Some(a) => a.elements.clone(),
                    None => vec![],
                };
                Ok(Value::obj(vm.new_array(v)))
            });
            let k = vm.intern("cancelBubble");
            vm.accessor(
                o,
                k,
                Some(|vm, t, _| Ok(Value::bool(this(vm, t, T_EVENT)?.id as u32 & STOP != 0))),
                Some(|vm, t, x| {
                    if arg(x, 0).truthy() {
                        this(vm, t, T_EVENT)?.id |= STOP as u64;
                    }
                    Ok(Value::UNDEF)
                }),
            );
            let k = vm.intern("returnValue");
            vm.accessor(
                o,
                k,
                Some(|vm, t, _| Ok(Value::bool(this(vm, t, T_EVENT)?.id as u32 & PREVENTED == 0))),
                Some(|vm, t, x| {
                    let h = this(vm, t, T_EVENT)?;
                    if !arg(x, 0).truthy() && h.id as u32 & CANCEL != 0 {
                        h.id |= PREVENTED as u64;
                    }
                    Ok(Value::UNDEF)
                }),
            );
        }
        "MouseEvent" => {
            fn num(vm: &mut Vm, t: Value, k: &str) -> Res<f32> {
                let d = this(vm, t, T_EVENT)?.vals[3];
                let v = opt(vm, d, k)?;
                Ok(if v.is_num() { v.as_num() as f32 } else { 0.0 })
            }
            vm.getter(o, "pageX", |vm, t, _| Ok(Value::num((num(vm, t, "clientX")? + pg().scroll.0) as f64)));
            vm.getter(o, "pageY", |vm, t, _| Ok(Value::num((num(vm, t, "clientY")? + pg().scroll.1) as f64)));
            fn off(vm: &mut Vm, t: Value, y: bool) -> Res {
                let c = num(vm, t, if y { "clientY" } else { "clientX" })?;
                let tg = this(vm, t, T_EVENT)?.vals[1];
                let Ok(n) = node(vm, tg) else { return Ok(Value::num(c as f64)) };
                let p = pg().layout();
                let r = p.rect(n);
                let b = p.tree.of.get(&n).map_or((0.0, 0.0), |b| {
                    let s = &p.tree.b[*b as usize].style;
                    (s.border(3), s.border(0))
                });
                Ok(Value::num(if y { c - r.y - b.1 } else { c - r.x - b.0 } as f64))
            }
            vm.getter(o, "offsetX", |vm, t, _| off(vm, t, false));
            vm.getter(o, "offsetY", |vm, t, _| off(vm, t, true));
            vm.method(o, "getModifierState", 1, |vm, t, x| {
                let k = sarg(vm, x, 0)?;
                let n = match &k[..] {
                    "Shift" => "shiftKey",
                    "Control" => "ctrlKey",
                    "Alt" => "altKey",
                    "Meta" => "metaKey",
                    _ => return Ok(Value::FALSE),
                };
                let d = this(vm, t, T_EVENT)?.vals[3];
                Ok(Value::bool(opt(vm, d, n)?.truthy()))
            });
        }
        "WheelEvent" => {
            for (i, n) in ["DOM_DELTA_PIXEL", "DOM_DELTA_LINE", "DOM_DELTA_PAGE"].iter().enumerate() {
                let k = vm.intern(n);
                vm.define(o, k, Value::int(i as i32), E);
                vm.define(c, k, Value::int(i as i32), E);
            }
        }
        "PointerEvent" => {
            vm.method(o, "getCoalescedEvents", 0, |vm, _, _| Ok(Value::obj(vm.new_array(vec![]))));
        }
        _ => {}
    }
    o
}
fn reinit(vm: &mut Vm, t: Value, x: &[Value], f: &[&str]) -> Res {
    let ty = vm.to_str(arg(x, 0))?;
    let h = this(vm, t, T_EVENT)?;
    if h.id as u32 & LIVE != 0 {
        return Ok(Value::UNDEF);
    }
    h.id = (arg(x, 1).truthy() as u32 * BUBBLES | arg(x, 2).truthy() as u32 * CANCEL) as u64;
    h.vals[0] = Value::str(ty);
    let b = vm.new_object();
    for (i, n) in f.iter().enumerate() {
        if x.len() > i + 3 {
            put(vm, b, n, x[i + 3]);
        }
    }
    h.vals[3] = Value::obj(b);
    Ok(Value::UNDEF)
}

const L_CAPTURE: i32 = 1;
const L_ONCE: i32 = 2;
const L_PASSIVE: i32 = 4;
const L_HANDLER: i32 = 8;
/// The listener list of a target: triples of type, callback, flags.
fn listeners<'a>(vm: &mut Vm, t: Value) -> Res<&'a mut Vec<Value>> {
    if t.is_nullish() || t == Value::obj(vm.global) {
        return Ok(&mut pg().win);
    }
    if let Some(h) = t.to_obj().and_then(|o| o.host()) {
        if matches!(h.ty, T_NODE | T_TARGET) {
            return Ok(&mut h.vals);
        }
    }
    vm.type_err("Illegal invocation")
}
fn add_listener(vm: &mut Vm, t: Value, ty: &str, f: Value, flags: i32) -> Res<()> {
    let a = vm.intern(ty);
    let l = listeners(vm, t)?;
    let a = Value::int(a.0 as i32);
    if !l
        .chunks(3)
        .any(|c| c[0] == a && c[1] == f && (c[2].as_int() ^ flags) & L_CAPTURE == 0 && c[2].as_int() & L_HANDLER == 0)
    {
        l.extend([a, f, Value::int(flags)]);
        l.shrink_to_fit();
    }
    Ok(())
}
fn remove_listener(vm: &mut Vm, t: Value, ty: &str, f: Value, cap: i32) -> Res<()> {
    let a = vm.intern(ty);
    let l = listeners(vm, t)?;
    let a = Value::int(a.0 as i32);
    if let Some(i) = l.chunks(3).position(|c| {
        c[0] == a && c[1] == f && (c[2].as_int() ^ cap) & L_CAPTURE == 0 && c[2].as_int() & L_HANDLER == 0
    }) {
        l.drain(i * 3..i * 3 + 3);
    }
    Ok(())
}
/// Compiles an inline handler such as onclick="...".
fn inline_handler(vm: &mut Vm, i: Id, ty: &str, win: bool) -> Value {
    let p = pg();
    let Some(s) = p.d.attr(i, &format!("on{ty}")).map(String::from) else { return Value::NULL };
    if !p.env.scripts {
        return Value::NULL;
    }
    let args = if ty == "error" && win { "event,source,lineno,colno,error" } else { "event" };
    let f = wrap(vm, i).as_obj();
    let src = if win {
        format!("(function(){{return function on{ty}({args}){{{s}\n}}}})")
    } else {
        format!("(function($e,$f,$d){{with($d){{with($f){{with($e){{return function on{ty}({args}){{{s}\n}}}}}}}}}})")
    };
    let form = p.d.elem(i).map_or(0, |_| crate::elem::form_of(&p.d, i));
    let doc = wrap(vm, DOC);
    let fm = if form == 0 { Value::obj(vm.new_object()) } else { wrap(vm, form) };
    match crate::v8run::eval(vm, &src, "inline handler")
        .and_then(|w| vm.call(w, Value::UNDEF, &[Value::obj(f), fm, doc]))
    {
        Ok(v) => v,
        Err(e) => {
            report(vm, e);
            Value::NULL
        }
    }
}
/// The on… handler of a target, compiling its attribute if needed.
fn handler(vm: &mut Vm, t: Value, ty: &str) -> Res<Value> {
    let a = Value::int(vm.intern(ty).0 as i32);
    if let Some(c) = listeners(vm, t)?.chunks(3).find(|c| c[0] == a && c[2].as_int() & L_HANDLER != 0) {
        return Ok(c[1]);
    }
    let (i, win) = if t.is_nullish() || t == Value::obj(vm.global) {
        (pg().d.body(), true)
    } else {
        match node(vm, t) {
            Ok(i) => (i, false),
            Err(_) => return Ok(Value::NULL),
        }
    };
    if i == 0 || win && !on_window(ty) || !win && on_window(ty) && pg().d.tag(i) == "body" {
        return Ok(Value::NULL);
    }
    let f = inline_handler(vm, i, ty, win);
    if !f.is_null() {
        let l = listeners(vm, t)?;
        l.extend([a, f, Value::int(L_HANDLER)]);
    }
    Ok(f)
}
fn on_window(ty: &str) -> bool {
    matches!(
        ty,
        "load"
            | "error"
            | "resize"
            | "scroll"
            | "blur"
            | "focus"
            | "hashchange"
            | "popstate"
            | "beforeunload"
            | "unload"
            | "message"
            | "pageshow"
            | "pagehide"
            | "storage"
            | "online"
            | "offline"
            | "languagechange"
            | "unhandledrejection"
            | "rejectionhandled"
            | "beforeprint"
            | "afterprint"
    )
}
fn set_handler(vm: &mut Vm, t: Value, ty: &str, f: Value) -> Res<()> {
    let a = Value::int(vm.intern(ty).0 as i32);
    let f = if f.is_obj() { f } else { Value::NULL };
    let l = listeners(vm, t)?;
    match l.chunks_mut(3).find(|c| c[0] == a && c[2].as_int() & L_HANDLER != 0) {
        Some(c) => c[1] = f,
        None => l.extend([a, f, Value::int(L_HANDLER)]),
    }
    Ok(())
}
/// Forgets a compiled handler after its attribute changed.
pub fn handler_changed(vm: &mut Vm, i: Id, attr: &str) {
    let Some(ty) = attr.strip_prefix("on") else { return };
    let a = Value::int(vm.intern(ty).0 as i32);
    let l = if on_window(ty) && pg().d.tag(i) == "body" {
        &mut pg().win
    } else {
        let Some(o) = pg().d.n(i).wrap else { return };
        &mut o.host().unwrap().vals
    };
    if let Some(k) = l.chunks(3).position(|c| c[0] == a && c[2].as_int() & L_HANDLER != 0) {
        l.drain(k * 3..k * 3 + 3);
    }
}
/// Defines on… accessors for a list of event types.
pub fn handlers(vm: &mut Vm, o: Obj, types: &str) {
    for ty in types.split(' ') {
        let k = vm.intern(&format!("on{ty}"));
        let s = vm.str(ty);
        let g = vm.native_fn(
            k,
            0,
            |vm, t, _| {
                let n = vm.callee.as_obj().native().data[0].as_str().to_rust();
                handler(vm, t, &n)
            },
            vec![s],
        );
        let st = vm.native_fn(
            k,
            1,
            |vm, t, x| {
                let n = vm.callee.as_obj().native().data[0].as_str().to_rust();
                let t = if let (Ok(i), true) = (node(vm, t), on_window(&n)) {
                    if pg().d.tag(i) == "body" {
                        Value::UNDEF
                    } else {
                        t
                    }
                } else {
                    t
                };
                set_handler(vm, t, &n, arg(x, 0))?;
                Ok(Value::UNDEF)
            },
            vec![s],
        );
        let _ = vm.define_own(
            o,
            k,
            Desc {
                get: Some(Value::obj(g)),
                set: Some(Value::obj(st)),
                mask: C | E,
                bits: C | E,
                ..Default::default()
            },
        );
    }
}
pub const GLOBAL_HANDLERS: &str = "abort animationend animationiteration animationstart auxclick beforeinput beforetoggle blur cancel canplay canplaythrough change click close contextmenu copy cuechange cut dblclick drag dragend dragenter dragleave dragover dragstart drop durationchange emptied ended error focus formdata gotpointercapture input invalid keydown keypress keyup load loadeddata loadedmetadata loadstart lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress ratechange reset resize scroll scrollend securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit suspend timeupdate toggle touchcancel touchend touchmove touchstart transitioncancel transitionend transitionrun transitionstart volumechange waiting wheel";

fn event_target(vm: &mut Vm, o: Obj) {
    fn flags(vm: &mut Vm, v: Value) -> Res<(i32, Value)> {
        if let Some(o) = v.to_obj() {
            let mut f = 0;
            for (n, b) in [("capture", L_CAPTURE), ("once", L_ONCE), ("passive", L_PASSIVE)] {
                if vm.get_str(o, n)?.truthy() {
                    f |= b;
                }
            }
            return Ok((f, vm.get_str(o, "signal")?));
        }
        Ok((v.truthy() as i32, Value::UNDEF))
    }
    vm.method(o, "addEventListener", 2, |vm, t, x| {
        need(vm, x, 2)?;
        let ty = sarg(vm, x, 0)?;
        let f = arg(x, 1);
        let (fl, sig) = flags(vm, arg(x, 2))?;
        if f.is_nullish() {
            listeners(vm, t)?;
            return Ok(Value::UNDEF);
        }
        if !f.is_obj() {
            return vm.type_err("parameter 2 is not of type 'Object'.");
        }
        if sig.is_obj() {
            let ab = vm.intern("aborted");
            if vm.get(sig.as_obj(), ab)?.truthy() {
                return Ok(Value::UNDEF);
            }
            let n = vm.intern("abort");
            let tv = vm.str(&ty);
            let g = vm.native_fn(
                n,
                0,
                |vm, _, _| {
                    let d = vm.callee.as_obj().native().data.clone();
                    let ty = d[1].as_str().to_rust();
                    remove_listener(vm, d[0], &ty, d[2], d[3].as_int())?;
                    Ok(Value::UNDEF)
                },
                vec![t, tv, f, Value::int(fl)],
            );
            add_listener(vm, sig, "abort", Value::obj(g), L_ONCE)?;
        }
        add_listener(vm, t, &ty, f, fl)?;
        Ok(Value::UNDEF)
    });
    vm.method(o, "removeEventListener", 2, |vm, t, x| {
        let ty = sarg(vm, x, 0)?;
        let (fl, _) = flags(vm, arg(x, 2))?;
        remove_listener(vm, t, &ty, arg(x, 1), fl)?;
        Ok(Value::UNDEF)
    });
    vm.method(o, "dispatchEvent", 1, |vm, t, x| {
        let e = arg(x, 0);
        let Some(eo) = e.to_obj().filter(|o| o.host().is_some_and(|h| h.ty == T_EVENT)) else {
            return vm.type_err("parameter 1 is not of type 'Event'.");
        };
        if eo.host().unwrap().id as u32 & LIVE != 0 {
            return dom_err(vm, "InvalidStateError", "The event is already being dispatched.");
        }
        eo.host().unwrap().id &= !((TRUSTED) as u64);
        listeners(vm, t)?;
        let tg = if t.is_nullish() || t == Value::obj(vm.global) {
            Tgt::Win
        } else {
            match node(vm, t) {
                Ok(i) => Tgt::Node(i),
                Err(_) => Tgt::Obj(t.as_obj()),
            }
        };
        Ok(Value::bool(dispatch(vm, tg, eo)))
    });
}
fn path(d: &Dom, t: Id, composed: bool) -> Vec<Id> {
    let mut v = vec![t];
    let mut i = t;
    loop {
        let p = d.n(i).parent;
        let n = if let Data::Fragment(h) = d.n(i).data {
            if p == 0 && h != 0 && d.ex(h).is_some_and(|x| x.shadow == i) && (composed || !d.contains(i, t)) {
                h
            } else {
                0
            }
        } else if p != 0 && d.ex(p).is_some_and(|x| x.shadow != 0) {
            let s = crate::style::flat_parent(d, i);
            if s != 0 {
                s
            } else {
                p
            }
        } else {
            p
        };
        if n == 0 {
            return v;
        }
        v.push(n);
        i = n;
    }
}
fn retarget(d: &Dom, mut t: Id, c: Id) -> Id {
    loop {
        let r = d.root(t);
        let h = d.host_of(r);
        if h == 0 {
            return t;
        }
        let mut q = c;
        loop {
            let z = d.root(q);
            if z == r {
                return t;
            }
            q = d.host_of(z);
            if q == 0 {
                break;
            }
        }
        t = h;
    }
}
/// Sends an event along its path. False when its default was prevented.
pub fn dispatch(vm: &mut Vm, t: Tgt, ev: Obj) -> bool {
    let p = pg();
    let h = ev.host().unwrap();
    h.id = h.id & !((STOP | STOP_NOW) as u64) | LIVE as u64;
    let ty = match vm.to_rust(h.vals[0]) {
        Ok(s) => s,
        Err(_) => return true,
    };
    let atom = Value::int(vm.intern(&ty).0 as i32);
    let on = format!("on{ty}");
    let onn = Name::new(&on);
    let bub = h.id as u32 & BUBBLES != 0;
    let nodes = if let Tgt::Node(i) = t { path(&p.d, i, h.id as u32 & COMPOSED != 0) } else { vec![] };
    let mut chain: Vec<Tgt> = if nodes.is_empty() { vec![t] } else { nodes.iter().map(|i| Tgt::Node(*i)).collect() };
    if nodes.last() == Some(&DOC) && ty != "load" {
        chain.push(Tgt::Win);
    }
    // Pre-activation of checkboxes and radio buttons happens before listeners.
    let act = if let (Tgt::Node(i), "click") = (t, &ty[..]) { crate::elem::pre_click(&mut p.d, i) } else { None };
    let live = |t: &Tgt| -> bool {
        let has = |l: &Vec<Value>| l.chunks(3).any(|c| c[0] == atom);
        match t {
            Tgt::Win => {
                has(&p.win)
                    || on_window(&ty) && {
                        let b = p.d.body();
                        b != 0 && p.d.attr_n(b, onn).is_some()
                    }
            }
            Tgt::Node(i) => {
                p.d.n(*i).wrap.is_some_and(|w| has(&w.host().unwrap().vals)) || p.d.attr_n(*i, onn).is_some()
            }
            Tgt::Obj(o) => o.host().is_some_and(|h| has(&h.vals)),
        }
    };
    let tv = tgt_value(vm, t);
    h.vals[1] = tv;
    let hot: Vec<usize> = (0..chain.len()).filter(|i| live(&chain[*i])).collect();
    if !hot.is_empty() {
        let mut v = RVec::new();
        for c in &chain {
            let q = tgt_value(vm, *c);
            v.push(q);
        }
        h.vals[4] = Value::obj(vm.new_array(v.to_vec()));
        let old = std::mem::replace(&mut p.event, Value::obj(ev));
        let steps: Vec<(usize, bool)> =
            hot.iter().rev().map(|i| (*i, true)).chain(hot.iter().map(|i| (*i, false))).collect();
        for (i, cap) in steps {
            if h.id as u32 & STOP != 0 {
                break;
            }
            if let (Tgt::Node(t), Tgt::Node(c)) = (t, chain[i]) {
                let r = retarget(&p.d, t, c);
                h.vals[1] = wrap(vm, r);
            }
            let at = i == 0 || h.vals[1] == v[i];
            if !cap && !at && !bub {
                continue;
            }
            h.id = h.id & !(3 << 12)
                | (if at {
                    2
                } else if cap {
                    1
                } else {
                    3
                }) << 12;
            h.vals[2] = v[i];
            let cur = if matches!(chain[i], Tgt::Win) { Value::obj(vm.global) } else { v[i] };
            let _ = handler(vm, cur, &ty);
            let list = match listeners(vm, cur) {
                Ok(l) => RVec::from(l.clone()),
                Err(_) => continue,
            };
            for c in list.chunks(3) {
                let fl = c[2].as_int();
                if c[0] != atom || (fl & L_CAPTURE != 0) != cap || c[1].is_null() {
                    continue;
                }
                let Ok(l) = listeners(vm, cur) else { break };
                let Some(k) = l.chunks(3).position(|q| q == c) else { continue };
                if fl & L_ONCE != 0 {
                    l.drain(k * 3..k * 3 + 3);
                }
                if fl & L_PASSIVE != 0 {
                    h.id |= PASSIVE as u64;
                }
                let f = c[1];
                if vm.is_callable(f) {
                    if fl & L_HANDLER != 0 && ty == "error" && matches!(chain[i], Tgt::Win) {
                        let d = h.vals[3];
                        let mut a = vec![];
                        for n in ["message", "filename", "lineno", "colno", "error"] {
                            a.push(opt(vm, d, n).unwrap_or(Value::UNDEF));
                        }
                        if run_cb(vm, f, cur, &a) == Some(Value::TRUE) {
                            h.id |= PREVENTED as u64;
                        }
                    } else {
                        let r = run_cb(vm, f, cur, &[Value::obj(ev)]);
                        if fl & L_HANDLER != 0 {
                            if r == Some(Value::FALSE) && h.id as u32 & CANCEL != 0 {
                                h.id |= PREVENTED as u64;
                            }
                            if let ("beforeunload", Some(s)) = (&ty[..], r) {
                                if s.is_str() {
                                    h.id |= PREVENTED as u64;
                                }
                            }
                        }
                    }
                } else if let Some(o) = f.to_obj() {
                    match vm.get_str(o, "handleEvent") {
                        Ok(m) if vm.is_callable(m) => {
                            run_cb(vm, m, f, &[Value::obj(ev)]);
                        }
                        Ok(_) => {}
                        Err(e) => report(vm, e),
                    }
                }
                h.id &= !(PASSIVE as u64);
                if h.id as u32 & STOP_NOW != 0 {
                    break;
                }
            }
        }
        p.event = old;
        if let Tgt::Node(t) = t {
            let r = retarget(&p.d, t, *nodes.last().unwrap());
            h.vals[1] = wrap(vm, r);
        }
        h.vals[4] = Value::UNDEF;
    }
    h.id &= !((LIVE as u64) | 3 << 12);
    h.vals[2] = Value::NULL;
    let ok = h.id as u32 & PREVENTED == 0;
    if let Tgt::Node(i) = t {
        match &ty[..] {
            "click" => crate::elem::post_click(vm, i, act, ok, ev),
            _ => {}
        }
    }
    ok
}
/// Creates and sends a simple trusted event.
pub fn fire(vm: &mut Vm, t: Tgt, ty: &str, flags: u32) -> bool {
    if let Tgt::Node(i) = t {
        if matches!(pg().d.n(i).data, Data::Free) {
            return true;
        }
    }
    let e = event(vm, "Event", ty, flags | TRUSTED, &[]);
    dispatch(vm, t, e)
}
pub fn fire_with(vm: &mut Vm, t: Tgt, iface: &'static str, ty: &str, flags: u32, f: &[(&str, Value)]) -> bool {
    let e = event(vm, iface, ty, flags | TRUSTED, f);
    dispatch(vm, t, e)
}
fn mods() -> [(&'static str, Value); 4] {
    let m = pg().key_mods;
    [
        ("ctrlKey", Value::bool(m & CTRL != 0)),
        ("shiftKey", Value::bool(m & SHIFT != 0)),
        ("altKey", Value::bool(m & ALT != 0)),
        ("metaKey", Value::bool(m & META != 0)),
    ]
}
pub fn mouse(vm: &mut Vm, t: Id, ty: &str, x: f32, y: f32, button: i32, buttons: i32, detail: i32) -> bool {
    let t = if t == 0 { DOC } else { t };
    let w = Value::obj(vm.global);
    let mut f = vec![
        ("clientX", Value::num(x as f64)),
        ("clientY", Value::num(y as f64)),
        ("screenX", Value::num(x as f64)),
        ("screenY", Value::num(y as f64)),
        ("button", Value::int(button)),
        ("buttons", Value::int(buttons)),
        ("detail", Value::int(detail)),
        ("view", w),
    ];
    f.extend(mods());
    let ptr = ty.starts_with("pointer") || matches!(ty, "click" | "auxclick" | "contextmenu");
    if ptr {
        let s = vm.str("mouse");
        f.extend([
            ("pointerId", Value::int(1)),
            ("pointerType", s),
            ("isPrimary", Value::TRUE),
            ("pressure", Value::num(if buttons != 0 { 0.5 } else { 0.0 })),
        ]);
    }
    fire_with(vm, Tgt::Node(t), if ptr { "PointerEvent" } else { "MouseEvent" }, ty, BUBBLES | CANCEL | COMPOSED, &f)
}
pub fn hover(vm: &mut Vm, t: Id, ty: &str, x: f32, y: f32, rel: Id) {
    for (ptr, ty) in [(true, ty.replace("mouse", "pointer")), (false, ty.to_string())] {
        let r = wrap(vm, rel);
        let w = Value::obj(vm.global);
        let mut f = vec![
            ("clientX", Value::num(x as f64)),
            ("clientY", Value::num(y as f64)),
            ("relatedTarget", r),
            ("view", w),
        ];
        f.extend(mods());
        if ptr {
            let s = vm.str("mouse");
            f.extend([("pointerId", Value::int(1)), ("pointerType", s), ("isPrimary", Value::TRUE)]);
        }
        let fl = if ty.ends_with("enter") || ty.ends_with("leave") { 0 } else { BUBBLES | CANCEL | COMPOSED };
        fire_with(vm, Tgt::Node(t), if ptr { "PointerEvent" } else { "MouseEvent" }, &ty, fl, &f);
    }
}
pub fn wheel(vm: &mut Vm, t: Id, x: f32, y: f32, dx: f32, dy: f32) -> bool {
    let t = if t == 0 { DOC } else { t };
    let mut f = vec![
        ("clientX", Value::num(x as f64)),
        ("clientY", Value::num(y as f64)),
        ("deltaX", Value::num(dx as f64)),
        ("deltaY", Value::num(dy as f64)),
    ];
    f.extend(mods());
    fire_with(vm, Tgt::Node(t), "WheelEvent", "wheel", BUBBLES | CANCEL | COMPOSED, &f)
}
pub fn key(vm: &mut Vm, t: Id, ty: &str, key: &str, code: &str) -> bool {
    let c = key.chars().next().unwrap_or('\0');
    let one = key.chars().count() == 1;
    let kc = match key {
        "Enter" => 13,
        "Tab" => 9,
        "Escape" => 27,
        "Backspace" => 8,
        "Delete" => 46,
        " " => 32,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Shift" => 16,
        "Control" => 17,
        "Alt" => 18,
        "Meta" => 91,
        "Home" => 36,
        "End" => 35,
        "PageUp" => 33,
        "PageDown" => 34,
        _ if one && c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as i32,
        _ if one => match c {
            ';' | ':' => 186,
            '=' | '+' => 187,
            ',' | '<' => 188,
            '-' | '_' => 189,
            '.' | '>' => 190,
            '/' | '?' => 191,
            _ => 0,
        },
        k if k.starts_with('F') => 111 + k[1..].parse::<i32>().unwrap_or(0),
        _ => 0,
    };
    let press = ty == "keypress";
    let cc = if press {
        if key == "Enter" {
            13
        } else {
            c as i32
        }
    } else {
        0
    };
    let (k, cd) = (vm.str(key), vm.str(code));
    let mut f = vec![
        ("key", k),
        ("code", cd),
        ("keyCode", Value::int(if press { cc } else { kc })),
        ("charCode", Value::int(cc)),
    ];
    f.extend(mods());
    fire_with(vm, Tgt::Node(t), "KeyboardEvent", ty, BUBBLES | CANCEL | COMPOSED, &f)
}
pub fn input_event(vm: &mut Vm, t: Id, ty: &str, data: &str, kind: &str) -> bool {
    let d = if kind.starts_with("delete") { Value::NULL } else { vm.str(data) };
    let k = vm.str(kind);
    fire_with(
        vm,
        Tgt::Node(t),
        "InputEvent",
        ty,
        BUBBLES | COMPOSED | if ty == "beforeinput" { CANCEL } else { 0 },
        &[("data", d), ("inputType", k)],
    )
}
pub fn focus_event(vm: &mut Vm, t: Id, ty: &str, rel: Id) {
    let r = wrap(vm, rel);
    fire_with(
        vm,
        Tgt::Node(t),
        "FocusEvent",
        ty,
        COMPOSED | if ty.len() > 5 { BUBBLES } else { 0 },
        &[("relatedTarget", r)],
    );
}
pub fn anim_event(vm: &mut Vm, t: Id, ty: &str, name: &str, el: f64) {
    let n = vm.str(name);
    let tr = ty.starts_with("transition");
    fire_with(
        vm,
        Tgt::Node(t),
        if tr { "TransitionEvent" } else { "AnimationEvent" },
        ty,
        BUBBLES,
        &[(if tr { "propertyName" } else { "animationName" }, n), ("elapsedTime", Value::num(el))],
    );
}
pub fn popstate(vm: &mut Vm, old: &Url) {
    let p = pg();
    let s = state(vm);
    fire_with(vm, Tgt::Win, "PopStateEvent", "popstate", 0, &[("state", s)]);
    if p.url.frag != old.frag {
        let (a, b) = (vm.str(&old.href()), vm.str(&p.url.href()));
        fire_with(vm, Tgt::Win, "HashChangeEvent", "hashchange", 0, &[("oldURL", a), ("newURL", b)]);
    }
}
pub fn state(vm: &mut Vm) -> Value {
    let p = pg();
    match p.hist.get(p.at).and_then(|e| e.state.clone()) {
        Some(s) => {
            let v = vm.str(&s);
            js::builtins::json::parse(vm, v.as_str()).unwrap_or(Value::NULL)
        }
        None => Value::NULL,
    }
}
pub fn click(vm: &mut Vm, i: Id) {
    let r = pg().rect(i);
    mouse(vm, i, "click", r.x + r.w / 2.0, r.y + r.h / 2.0, 0, 0, 0);
}
pub fn select(p: &mut Page, s: Id, o: Id) {
    for k in p.d.options(s) {
        p.d.extra(k).checked = Some(k == o);
    }
    p.d.version += 1;
    p.d.style_version += 1;
}
pub fn implicit_submit(vm: &mut Vm, f: Id) {
    crate::elem::implicit_submit(vm, f)
}
pub fn ordered(_: &mut Vm, i: Id) -> bool {
    pg().d.ex(i).is_some_and(|x| x.flag)
}
pub fn font_event(vm: &mut Vm) {
    let p = pg();
    if p.protos.contains_key("#5") {
        let _ = lib(vm, 5, "fontsChanged", &[]);
    }
}
pub fn adopted(p: &Page) -> Vec<(Id, Rc<Vec<Rule>>)> {
    p.adopted.iter().flat_map(|(h, v)| v.iter().filter_map(|k| p.made.get(k).map(|r| (*h, r.clone())))).collect()
}
pub fn response(vm: &mut Vm, r: &Response) -> Obj {
    let o = vm.new_object();
    let u = vm.str(&r.url);
    put(vm, o, "url", u);
    put(vm, o, "status", Value::int(r.status as i32));
    let t = vm.str(&r.text);
    put(vm, o, "statusText", t);
    put(vm, o, "redirected", Value::bool(r.redirected));
    let mut h = vec![];
    for (k, v) in &r.headers {
        if k == "set-cookie" {
            continue;
        }
        let (a, b) = (vm.str(k), vm.str(v));
        h.push(Value::obj(vm.new_array(vec![a, b])));
    }
    let h = vm.new_array(h);
    put(vm, o, "headers", Value::obj(h));
    o
}
pub fn fetched(vm: &mut Vm, f: Value, r: Result<Response, String>) {
    match r {
        Ok(mut r) => {
            let b = std::mem::take(&mut r.body);
            let o = response(vm, &r);
            let b = js::builtins::typed::new_buffer(vm, b);
            let k = vm.str("done");
            run_cb(vm, f, Value::UNDEF, &[k, Value::obj(o), Value::obj(b)]);
        }
        Err(e) => {
            let (k, m) = (vm.str("error"), vm.str(&e));
            run_cb(vm, f, Value::UNDEF, &[k, m]);
        }
    }
}

// ---------------------------------------------------------------- custom elements
pub fn custom_reaction(vm: &mut Vm, l: &Log, i: Id) {
    let p = pg();
    let Some(n) = custom_name(&p.d, i) else { return };
    if !p.custom.contains_key(&n) {
        return;
    }
    if !p.d.ex(i).is_some_and(|x| x.custom) {
        if matches!(l, Log::In(_)) {
            upgrade(vm, i);
        }
        return;
    }
    let c = &p.custom[&n];
    let me = wrap(vm, i);
    match l {
        Log::In(_) if p.d.connected(i) => {
            let f = c.cbs[0];
            if f.is_obj() {
                run_cb(vm, f, me, &[]);
            }
        }
        Log::Out(_) => {
            let f = c.cbs[1];
            if f.is_obj() {
                run_cb(vm, f, me, &[]);
            }
        }
        Log::Attr(_, a, old) if c.observed.contains(a) => {
            let f = c.cbs[2];
            if f.is_obj() {
                let nv = p.d.attr_n(i, *a).map(String::from);
                let (k, o, v) = (
                    vm.str(a.s()),
                    old.as_ref().map_or(Value::NULL, |s| vm.str(s)),
                    nv.map_or(Value::NULL, |s| vm.str(&s)),
                );
                run_cb(vm, f, me, &[k, o, v, Value::NULL]);
            }
        }
        _ => {}
    }
}
pub fn custom_name(d: &Dom, i: Id) -> Option<Name> {
    let e = d.elem(i)?;
    if e.tag.s().contains('-') {
        return Some(e.tag);
    }
    d.attr(i, "is").map(Name::new)
}
pub fn upgrade(vm: &mut Vm, i: Id) {
    let p = pg();
    let Some(n) = custom_name(&p.d, i) else { return };
    let Some(c) = p.custom.get(&n) else { return };
    if p.d.ex(i).is_some_and(|x| x.custom) {
        return;
    }
    let (ctor, obs, cbs) = (c.ctor, c.observed.clone(), c.cbs);
    p.d.extra(i).custom = true;
    let me = wrap(vm, i);
    p.upgrading.push(i);
    p.depth += 1;
    let r = vm.construct(ctor, &[], None);
    p.depth -= 1;
    p.upgrading.pop();
    if let Err(e) = r {
        report(vm, e);
        return;
    }
    if cbs[2].is_obj() {
        for a in obs {
            if let Some(v) = p.d.attr_n(i, a).map(String::from) {
                let (k, v) = (vm.str(a.s()), vm.str(&v));
                run_cb(vm, cbs[2], me, &[k, Value::NULL, v, Value::NULL]);
            }
        }
    }
    if p.d.connected(i) && cbs[0].is_obj() {
        run_cb(vm, cbs[0], me, &[]);
    }
    checkpoint(vm);
}

// ---------------------------------------------------------------- window
fn timer(vm: &mut Vm, x: &[Value], every: bool) -> Res {
    let p = pg();
    let f = arg(x, 0);
    let f = if f.is_obj() { f } else { Value::str(vm.to_str(f)?) };
    let ms = if x.len() > 1 { vm.to_num(x[1])?.max(0.0).min(2147483647.0) } else { 0.0 };
    let ms = if ms.is_nan() { 0.0 } else { ms.trunc() };
    let d = Duration::from_millis(ms as u64);
    let d2 = if p.level >= 5 { d.max(Duration::from_millis(4)) } else { d };
    let id = p.next;
    p.next += 1;
    p.timers.push(Timer {
        id,
        at: Instant::now() + d2,
        every: if every { Some(d) } else { None },
        f,
        args: x.get(2..).unwrap_or(&[]).to_vec(),
        level: p.level + 1,
    });
    Ok(Value::int(id as i32))
}
fn clear(vm: &mut Vm, _: Value, x: &[Value]) -> Res {
    if arg(x, 0).is_nullish() {
        return Ok(Value::UNDEF);
    }
    let i = vm.to_num(arg(x, 0))? as u32;
    let p = pg();
    p.timers.retain(|t| t.id != i);
    Ok(Value::UNDEF)
}
fn xy(vm: &mut Vm, x: &[Value], cur: (f32, f32)) -> Res<(f32, f32)> {
    if let Some(o) = arg(x, 0).to_obj() {
        let (l, t) = (vm.get_str(o, "left")?, vm.get_str(o, "top")?);
        return Ok((
            if l.is_undef() { cur.0 } else { vm.to_num(l)? as f32 },
            if t.is_undef() { cur.1 } else { vm.to_num(t)? as f32 },
        ));
    }
    if x.len() < 2 {
        return Ok(cur);
    }
    Ok((farg(vm, x, 0)?, farg(vm, x, 1)?))
}
pub fn scroll_args(vm: &mut Vm, x: &[Value], cur: (f32, f32), by: bool) -> Res<(f32, f32)> {
    let (a, b) = xy(vm, x, if by { (0.0, 0.0) } else { cur })?;
    let f = |v: f32| if v.is_finite() { v } else { 0.0 };
    Ok(if by { (cur.0 + f(a), cur.1 + f(b)) } else { (f(a), f(b)) })
}
/// Plain data exposed through a getter/setter pair that scripts may replace.
fn replaceable(vm: &mut Vm, o: Obj, n: &str, f: NativeFn) {
    let k = vm.intern(n);
    let g = vm.native_fn(k, 0, f, vec![]);
    let s = vm.str(n);
    let st = vm.native_fn(
        k,
        1,
        |vm, _, x| {
            let k = vm.key_of_str(vm.callee.as_obj().native().data[0].as_str());
            let g = vm.global;
            vm.define(g, k, arg(x, 0), WEC);
            Ok(Value::UNDEF)
        },
        vec![s],
    );
    let _ = vm.define_own(
        o,
        k,
        Desc { get: Some(Value::obj(g)), set: Some(Value::obj(st)), mask: C | E, bits: C | E, ..Default::default() },
    );
}
fn window(vm: &mut Vm, g: Obj) {
    let gv = Value::obj(g);
    for n in ["window", "self", "frames"] {
        let k = vm.intern(n);
        vm.define(g, k, gv, WEC);
    }
    let d = wrap(vm, DOC);
    let k = vm.intern("document");
    vm.define(g, k, d, E | C);
    replaceable(vm, g, "parent", |vm, _, _| {
        if pg().top {
            Ok(Value::obj(vm.global))
        } else {
            lib(vm, 6, "outer", &[Value::FALSE])
        }
    });
    vm.getter(
        g,
        "top",
        |vm, _, _| if pg().top { Ok(Value::obj(vm.global)) } else { lib(vm, 6, "outer", &[Value::TRUE]) },
    );
    vm.getter(g, "frameElement", |_, _, _| Ok(Value::NULL));
    put(vm, g, "opener", Value::NULL);
    put(vm, g, "closed", Value::FALSE);
    let e = vm.str("");
    put(vm, g, "name", e);
    put(vm, g, "status", e);
    put(vm, g, "isSecureContext", Value::TRUE);
    put(vm, g, "crossOriginIsolated", Value::FALSE);
    replaceable(vm, g, "origin", |vm, _, _| Ok(vm.str(&pg().url.origin())));
    replaceable(vm, g, "length", |_, _, _| Ok(Value::int(pg().frames.len() as i32)));
    replaceable(vm, g, "event", |_, _, _| Ok(if pg().event.is_obj() { pg().event } else { Value::UNDEF }));
    macro_rules! num { ($($n:expr => $f:expr),*) => { $(replaceable(vm, g, $n, |_, _, _| { let p = pg(); let f: fn(&mut Page) -> f32 = $f; Ok(Value::num(f(p) as f64)) });)* } }
    num!("innerWidth" => |p| p.vw, "innerHeight" => |p| p.vh, "outerWidth" => |p| p.vw, "outerHeight" => |p| p.vh, "devicePixelRatio" => |p| p.dpr, "scrollX" => |p| p.layout().scroll.0, "scrollY" => |p| p.layout().scroll.1, "pageXOffset" => |p| p.layout().scroll.0, "pageYOffset" => |p| p.layout().scroll.1, "screenX" => |_| 0.0, "screenY" => |_| 0.0, "screenLeft" => |_| 0.0, "screenTop" => |_| 0.0);
    vm.method(g, "setTimeout", 1, |vm, _, x| timer(vm, x, false));
    vm.method(g, "setInterval", 1, |vm, _, x| timer(vm, x, true));
    vm.method(g, "clearTimeout", 0, clear);
    vm.method(g, "clearInterval", 0, clear);
    vm.method(g, "queueMicrotask", 1, |vm, _, x| {
        let f = arg(x, 0);
        if !vm.is_callable(f) {
            return vm.type_err("parameter 1 is not of type 'Function'.");
        }
        vm.jobs.push_back(js::Job::Native(Box::new({
            let r = RVec::from(vec![f]);
            move |vm| {
                let f = r[0];
                if let Err(e) = vm.call(f, Value::UNDEF, &[]) {
                    report(vm, e);
                }
            }
        })));
        Ok(Value::UNDEF)
    });
    vm.method(g, "requestAnimationFrame", 1, |vm, _, x| {
        let f = arg(x, 0);
        if !vm.is_callable(f) {
            return vm.type_err("The callback provided as parameter 1 is not a function.");
        }
        let p = pg();
        let i = p.next;
        p.next += 1;
        p.raf.push((i, f));
        Ok(Value::int(i as i32))
    });
    vm.method(g, "cancelAnimationFrame", 1, |vm, _, x| {
        let i = vm.to_num(arg(x, 0))? as u32;
        pg().raf.retain(|r| r.0 != i);
        Ok(Value::UNDEF)
    });
    vm.method(g, "requestIdleCallback", 1, |_, _, x| {
        let p = pg();
        let i = p.next;
        p.next += 1;
        p.idle.push((i, arg(x, 0)));
        Ok(Value::int(i as i32))
    });
    vm.method(g, "cancelIdleCallback", 1, |vm, _, x| {
        let i = vm.to_num(arg(x, 0))? as u32;
        pg().idle.retain(|r| r.0 != i);
        Ok(Value::UNDEF)
    });
    vm.method(g, "alert", 0, |vm, _, x| {
        let s = if x.is_empty() { String::new() } else { sarg(vm, x, 0)? };
        if let Some(f) = pg().env.ask.get() {
            f("alert", &s, "");
            return Ok(Value::UNDEF);
        }
        (pg().env.log)("alert", &s);
        Ok(Value::UNDEF)
    });
    vm.method(g, "confirm", 0, |vm, _, x| {
        let s = if x.is_empty() { String::new() } else { sarg(vm, x, 0)? };
        if let Some(f) = pg().env.ask.get() {
            return Ok(Value::bool(f("confirm", &s, "").is_some()));
        }
        (pg().env.log)("confirm", &s);
        Ok(Value::FALSE)
    });
    vm.method(g, "prompt", 0, |vm, _, x| {
        let s = if x.is_empty() { String::new() } else { sarg(vm, x, 0)? };
        if let Some(f) = pg().env.ask.get() {
            let d = if x.len() > 1 { sarg(vm, x, 1)? } else { String::new() };
            return Ok(f("prompt", &s, &d).map_or(Value::NULL, |s| vm.str(&s)));
        }
        (pg().env.log)("prompt", &s);
        Ok(Value::NULL)
    });
    for n in
        ["print", "stop", "focus", "blur", "moveTo", "resizeTo", "moveBy", "resizeBy", "captureEvents", "releaseEvents"]
    {
        vm.method(g, n, 0, |_, _, _| Ok(Value::UNDEF));
    }
    vm.method(g, "close", 0, |_, _, _| {
        pg().closed = true;
        Ok(Value::UNDEF)
    });
    vm.method(g, "open", 0, |vm, _, x| {
        let u = if x.is_empty() { String::new() } else { sarg(vm, x, 0)? };
        let t = if x.len() > 1 { sarg(vm, x, 1)? } else { String::new() };
        if matches!(&t[..], "_self" | "_top" | "_parent") {
            pg().navigate(u, false);
            return Ok(Value::obj(vm.global));
        }
        if let Some(u) = Url::parse(&u, Some(&pg().base)) {
            (pg().env.log)("open", &u.href());
        }
        Ok(Value::NULL)
    });
    for (n, by) in [("scroll", false), ("scrollTo", false), ("scrollBy", true)] {
        let f: NativeFn = if by {
            |vm, _, x| {
                let p = pg();
                let c = p.layout().scroll;
                let (a, b) = scroll_args(vm, x, c, true)?;
                p.scroll_to(a, b);
                Ok(Value::UNDEF)
            }
        } else {
            |vm, _, x| {
                let p = pg();
                let c = p.layout().scroll;
                let (a, b) = scroll_args(vm, x, c, false)?;
                p.scroll_to(a, b);
                Ok(Value::UNDEF)
            }
        };
        vm.method(g, n, 0, f);
    }
    vm.method(g, "getComputedStyle", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let ps = if arg(x, 1).is_nullish() { String::new() } else { sarg(vm, x, 1)? };
        let n = match ps.trim_start_matches(':') {
            "before" => 1,
            "after" => 2,
            "placeholder" => 3,
            "marker" => 4,
            _ => 0,
        };
        Ok(crate::elem::computed(vm, i, n))
    });
    vm.method(g, "atob", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        let c: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        let e = c.iter().rev().take_while(|b| **b == b'=').count();
        let t = &c[..c.len() - e.min(2)];
        if t.len() % 4 == 1 || t.iter().any(|b| matches!(b, b'=' | b'-' | b'_')) || e > 0 && c.len() % 4 != 0 {
            return dom_err(vm, "InvalidCharacterError", "The string to be decoded is not correctly encoded.");
        }
        match crate::net::unbase64(t) {
            Some(b) => Ok(vm.str16(b.iter().map(|b| *b as u16).collect())),
            None => dom_err(vm, "InvalidCharacterError", "The string to be decoded is not correctly encoded."),
        }
    });
    vm.method(g, "btoa", 1, |vm, _, x| {
        let s = vm.to_str(arg(x, 0))?;
        let mut b = vec![];
        for c in s.view().iter() {
            if c > 255 {
                return dom_err(
                    vm,
                    "InvalidCharacterError",
                    "The string to be encoded contains characters outside of the Latin1 range.",
                );
            }
            b.push(c as u8);
        }
        Ok(vm.str(&js::builtins::typed::base64(&b, false, true)))
    });
    vm.method(g, "postMessage", 1, |vm, _, x| {
        let d = lib(vm, 6, "structuredCopy", &[arg(x, 0)])?;
        let r = RVec::from(vec![d]);
        pg().tasks.push_back(Box::new(move |vm| {
            let o = vm.str(&pg().url.origin());
            let w = Value::obj(vm.global);
            fire_with(vm, Tgt::Win, "MessageEvent", "message", 0, &[("data", r[0]), ("origin", o), ("source", w)]);
        }));
        Ok(Value::UNDEF)
    });
    vm.method(g, "reportError", 1, |vm, _, x| {
        report(vm, arg(x, 0));
        Ok(Value::UNDEF)
    });
    let l = location(vm);
    let k = vm.intern("location");
    let get = vm.native_fn(k, 0, |vm, _, _| Ok(vm.callee.as_obj().native().data[0]), vec![Value::obj(l)]);
    let set = vm.func("location", 1, |vm, _, x| {
        let u = sarg(vm, x, 0)?;
        pg().navigate(u, false);
        Ok(Value::UNDEF)
    });
    for o in [g, d.as_obj()] {
        let _ = vm.define_own(
            o,
            k,
            Desc { get: Some(Value::obj(get)), set: Some(Value::obj(set)), mask: C | E, bits: E, ..Default::default() },
        );
    }
    for (n, s) in [("localStorage", 0), ("sessionStorage", 1)] {
        let p = proto(vm, "Storage");
        let o = host(vm, p, T_STORE, s, Some(&STORE), None);
        replaceable(vm, g, n, |vm, _, _| Ok(vm.callee.as_obj().native().data[0]));
        let k = vm.intern(n);
        if let Some(Prop::Acc(f, ..)) = vm.own_raw(g, k) {
            f.as_obj().native().data = vec![Value::obj(o)];
        }
    }
    let c = vm.new_object();
    put(vm, g, "console", Value::obj(c));
    console(vm, c);
    for n in ["menubar", "toolbar", "locationbar", "statusbar", "scrollbars", "personalbar"] {
        let o = vm.new_object();
        put(vm, o, "visible", Value::TRUE);
        put(vm, g, n, Value::obj(o));
    }
    let ch = vm.new_object();
    let rt = vm.new_object();
    put(vm, ch, "runtime", Value::obj(rt));
    let _ = rt;
    handlers(vm, g, GLOBAL_HANDLERS);
    handlers(vm, g, "hashchange popstate beforeunload unload message messageerror pageshow pagehide storage online offline languagechange unhandledrejection rejectionhandled beforeprint afterprint devicemotion deviceorientation");
}
fn location(vm: &mut Vm) -> Obj {
    let o = vm.new_object();
    js::builtins::tag(vm, o, "Location");
    for n in ["href", "protocol", "host", "hostname", "port", "pathname", "search", "hash", "origin"] {
        let k = vm.intern(n);
        let s = vm.str(n);
        let g = vm.native_fn(
            k,
            0,
            |vm, _, _| {
                let n = vm.callee.as_obj().native().data[0].as_str().to_rust();
                Ok(vm.str(&pg().url.part(&n)))
            },
            vec![s],
        );
        let st = if n == "origin" {
            Value::UNDEF
        } else {
            Value::obj(vm.native_fn(
                k,
                1,
                |vm, _, x| {
                    let n = vm.callee.as_obj().native().data[0].as_str().to_rust();
                    let v = sarg(vm, x, 0)?;
                    let p = pg();
                    if n == "href" {
                        p.navigate(v, false);
                    } else {
                        let mut u = p.url.clone();
                        u.set(&n, &v);
                        if n == "hash" && u.frag == p.url.frag {
                            return Ok(Value::UNDEF);
                        }
                        p.navigate(u.href(), false);
                    }
                    Ok(Value::UNDEF)
                },
                vec![s],
            ))
        };
        let _ = vm.define_own(
            o,
            k,
            Desc { get: Some(Value::obj(g)), set: Some(st), mask: C | E, bits: E, ..Default::default() },
        );
    }
    vm.method(o, "assign", 1, |vm, _, x| {
        let u = sarg(vm, x, 0)?;
        pg().navigate(u, false);
        Ok(Value::UNDEF)
    });
    vm.method(o, "replace", 1, |vm, _, x| {
        let u = sarg(vm, x, 0)?;
        pg().navigate(u, true);
        Ok(Value::UNDEF)
    });
    vm.method(o, "reload", 0, |_, _, _| {
        pg().nav = Some(Nav::Reload);
        Ok(Value::UNDEF)
    });
    vm.method(o, "toString", 0, |vm, _, _| Ok(vm.str(&pg().url.href())));
    let a = vm.new_object();
    put(vm, a, "length", Value::int(0));
    put(vm, o, "ancestorOrigins", Value::obj(a));
    o
}
fn console(vm: &mut Vm, c: Obj) {
    fn say(vm: &mut Vm, x: &[Value], l: &str) -> Res {
        let s = js::builtins::console::format_args(vm, x);
        let n = pg().indent as usize;
        (pg().env.log)(
            l,
            &if n > 0 { s.lines().map(|l| "  ".repeat(n) + l).collect::<Vec<_>>().join("\n") } else { s },
        );
        Ok(Value::UNDEF)
    }
    vm.method(c, "log", 0, |vm, _, x| say(vm, x, "log"));
    vm.method(c, "info", 0, |vm, _, x| say(vm, x, "info"));
    vm.method(c, "debug", 0, |vm, _, x| say(vm, x, "debug"));
    vm.method(c, "warn", 0, |vm, _, x| say(vm, x, "warn"));
    vm.method(c, "error", 0, |vm, _, x| say(vm, x, "error"));
    vm.method(c, "dir", 0, |vm, _, x| say(vm, &x[..x.len().min(1)], "log"));
    vm.method(c, "dirxml", 0, |vm, _, x| say(vm, x, "log"));
    vm.method(c, "table", 0, |vm, _, x| say(vm, x, "log"));
    vm.method(c, "trace", 0, |vm, _, x| {
        let s = format!("Trace: {}\n{}", js::builtins::console::format_args(vm, x), vm.stack_trace());
        (pg().env.log)("log", &s);
        Ok(Value::UNDEF)
    });
    vm.method(c, "assert", 0, |vm, _, x| {
        if arg(x, 0).truthy() {
            return Ok(Value::UNDEF);
        }
        let s = format!("Assertion failed: {}", js::builtins::console::format_args(vm, x.get(1..).unwrap_or(&[])));
        (pg().env.log)("error", &s);
        Ok(Value::UNDEF)
    });
    for n in ["group", "groupCollapsed"] {
        vm.method(c, n, 0, |vm, _, x| {
            if !x.is_empty() {
                say(vm, x, "log")?;
            }
            pg().indent += 1;
            Ok(Value::UNDEF)
        });
    }
    vm.method(c, "groupEnd", 0, |_, _, _| {
        let p = pg();
        p.indent = p.indent.saturating_sub(1);
        Ok(Value::UNDEF)
    });
    for n in ["clear", "profile", "profileEnd", "timeStamp"] {
        vm.method(c, n, 0, |_, _, _| Ok(Value::UNDEF));
    }
    fn label(vm: &mut Vm, x: &[Value]) -> Res<String> {
        if arg(x, 0).is_undef() {
            Ok("default".into())
        } else {
            sarg(vm, x, 0)
        }
    }
    vm.method(c, "count", 0, |vm, _, x| {
        let l = label(vm, x)?;
        let n = pg().counts.entry(format!("c{l}")).or_default();
        *n += 1.0;
        let s = format!("{l}: {n}");
        (pg().env.log)("log", &s);
        Ok(Value::UNDEF)
    });
    vm.method(c, "countReset", 0, |vm, _, x| {
        let l = label(vm, x)?;
        pg().counts.remove(&format!("c{l}"));
        Ok(Value::UNDEF)
    });
    vm.method(c, "time", 0, |vm, _, x| {
        let l = label(vm, x)?;
        let t = pg().now();
        pg().counts.insert(format!("t{l}"), t);
        Ok(Value::UNDEF)
    });
    vm.method(c, "timeEnd", 0, |vm, _, x| {
        let l = label(vm, x)?;
        if let Some(t) = pg().counts.remove(&format!("t{l}")) {
            (pg().env.log)("log", &format!("{l}: {:.3} ms", pg().now() - t));
        }
        Ok(Value::UNDEF)
    });
    vm.method(c, "timeLog", 0, |vm, _, x| {
        let l = label(vm, x)?;
        if let Some(t) = pg().counts.get(&format!("t{l}")) {
            (pg().env.log)("log", &format!("{l}: {:.3} ms", pg().now() - t));
        }
        Ok(Value::UNDEF)
    });
}

// ---- web storage
fn store<R>(s: u64, f: impl FnOnce(&mut Store) -> R) -> R {
    let p = pg();
    let c = if s == 0 { &p.env.local } else { &p.env.session };
    let mut m = c.borrow_mut();
    f(m.entry(p.url.origin()).or_default())
}
fn store_set(vm: &mut Vm, s: u64, k: &str, v: &str) -> Res<()> {
    let ok = store(s, |m| {
        if m.iter().map(|x| x.0.len() + x.1.len()).sum::<usize>() + v.len() > 5 << 20 {
            return false;
        }
        match m.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 = v.into(),
            None => m.push((k.into(), v.into())),
        }
        true
    });
    if s == 0 {
        pg().env.dirty.set(true);
    }
    if ok {
        Ok(())
    } else {
        dom_err(vm, "QuotaExceededError", "Setting the value exceeded the quota.")
    }
}
static STORE: Exotic = Exotic {
    get: |vm, o, k| {
        if vm.key_is_sym(k) {
            return Ok(None);
        }
        let n = vm.key_name(k);
        let p = o.shape.proto.unwrap();
        if vm.has(p, k)? {
            return Ok(None);
        }
        Ok(store(o.host().unwrap().id, |m| m.iter().find(|x| x.0 == n).map(|x| x.1.clone())).map(|s| vm.str(&s)))
    },
    set: |vm, o, k, v| {
        if vm.key_is_sym(k) {
            return Ok(false);
        }
        let n = vm.key_name(k);
        let v = vm.to_rust(v)?;
        store_set(vm, o.host().unwrap().id, &n, &v)?;
        Ok(true)
    },
    delete: |vm, o, k| {
        let n = vm.key_name(k);
        store(o.host().unwrap().id, |m| m.retain(|x| x.0 != n));
        pg().env.dirty.set(true);
        Ok(true)
    },
    keys: |vm, o| {
        let v: Vec<String> = store(o.host().unwrap().id, |m| m.iter().map(|x| x.0.clone()).collect());
        v.iter().map(|s| vm.key(s)).collect()
    },
};
/// Setup for the interfaces that belong to this file.
pub fn setup(vm: &mut Vm, name: &str, o: Obj) {
    match name {
        "EventTarget" => event_target(vm, o),
        "Storage" => {
            vm.method(o, "getItem", 1, |vm, t, x| {
                let s = this(vm, t, T_STORE)?.id;
                let k = sarg(vm, x, 0)?;
                Ok(store(s, |m| m.iter().find(|x| x.0 == k).map(|x| x.1.clone())).map_or(Value::NULL, |s| vm.str(&s)))
            });
            vm.method(o, "setItem", 2, |vm, t, x| {
                let s = this(vm, t, T_STORE)?.id;
                need(vm, x, 2)?;
                let (k, v) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?);
                store_set(vm, s, &k, &v)?;
                Ok(Value::UNDEF)
            });
            vm.method(o, "removeItem", 1, |vm, t, x| {
                let s = this(vm, t, T_STORE)?.id;
                let k = sarg(vm, x, 0)?;
                store(s, |m| m.retain(|x| x.0 != k));
                pg().env.dirty.set(true);
                Ok(Value::UNDEF)
            });
            vm.method(o, "clear", 0, |vm, t, _| {
                let s = this(vm, t, T_STORE)?.id;
                store(s, |m| m.clear());
                pg().env.dirty.set(true);
                Ok(Value::UNDEF)
            });
            vm.method(o, "key", 1, |vm, t, x| {
                let s = this(vm, t, T_STORE)?.id;
                let i = vm.to_num(arg(x, 0))? as usize;
                Ok(store(s, |m| m.get(i).map(|x| x.0.clone())).map_or(Value::NULL, |s| vm.str(&s)))
            });
            vm.getter(o, "length", |vm, t, _| {
                let s = this(vm, t, T_STORE)?.id;
                Ok(Value::int(store(s, |m| m.len()) as i32))
            });
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- helpers for the JavaScript parts
fn helpers(vm: &mut Vm) -> Obj {
    let p = pg();
    if let Some(o) = p.protos.get("$") {
        return *o;
    }
    let o = vm.new_object();
    p.protos.insert("$", o);
    vm.method(o, "url", 2, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        let b = if arg(x, 1).is_undef() {
            None
        } else {
            let b = sarg(vm, x, 1)?;
            match Url::parse(&b, None) {
                Some(b) => Some(b),
                None => return Ok(Value::NULL),
            }
        };
        Ok(Url::parse(&s, b.as_ref()).map_or(Value::NULL, |u| vm.str(&u.href())))
    });
    vm.method(o, "urlPart", 2, |vm, _, x| {
        let (s, n) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?);
        Ok(vm.str(&Url::parse(&s, None).map_or(String::new(), |u| u.part(&n))))
    });
    vm.method(o, "urlSet", 3, |vm, _, x| {
        let (s, n, v) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?, sarg(vm, x, 2)?);
        let Some(mut u) = Url::parse(&s, None) else { return Ok(arg(x, 0)) };
        u.set(&n, &v);
        Ok(vm.str(&u.href()))
    });
    vm.method(o, "base", 0, |vm, _, _| Ok(vm.str(&pg().base.href())));
    vm.method(o, "referrer", 0, |vm, _, _| Ok(vm.str(&pg().referrer)));
    vm.method(o, "now", 0, |_, _, _| Ok(Value::num(pg().now())));
    vm.method(o, "epoch", 0, |_, _, _| Ok(Value::num(pg().epoch)));
    vm.method(o, "timings", 0, |vm, _, _| {
        let mut v = vec![];
        for (u, a, b) in std::mem::take(&mut pg().timings) {
            v.push(vm.str(&u));
            v.push(Value::num(a));
            v.push(Value::num(b));
        }
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(o, "marks", 0, |vm, _, _| {
        let r = vm.new_object();
        for (n, t) in pg().marks.clone() {
            put(vm, r, n, Value::num(t));
        }
        Ok(Value::obj(r))
    });
    // send(url, method, [[name, value]…], bytes, {cookies, redirect, stream, cors, sync}, callback)
    vm.method(o, "send", 6, |vm, _, x| {
        let url = sarg(vm, x, 0)?;
        let method = sarg(vm, x, 1)?;
        let mut h = vec![];
        if let Some(a) = arg(x, 2).to_obj() {
            for e in a.elements.clone() {
                let e = e.as_obj();
                let (k, v) = (e.elements[0], e.elements[1]);
                h.push((vm.to_rust(k)?, vm.to_rust(v)?));
            }
        }
        let body = js::builtins::typed::bytes_of(arg(x, 3)).unwrap_or_default();
        let f = arg(x, 4);
        let flag = |vm: &mut Vm, n: &str| -> Res<bool> { Ok(opt(vm, f, n)?.truthy()) };
        let red = opt(vm, f, "redirect")?;
        let p = pg();
        let to = Url::parse(&url, None);
        if p.url.scheme.starts_with("http") {
            h.push(("Referer".into(), referer(&p.url, &to)));
        }
        let r = Request {
            method,
            url,
            headers: h,
            body,
            cookies: flag(vm, "cookies")?,
            redirect: if red.is_int() { red.as_int() as u8 } else { 0 },
            stream: flag(vm, "stream")?,
            origin: p.url.origin(),
            cors: flag(vm, "cors")?,
        };
        let r = if p.url.scheme == "file" && r.url.starts_with("file:") { Request { cors: false, ..r } } else { r };
        if flag(vm, "sync")? {
            let q = p.net.fetch(&r);
            fetched(vm, arg(x, 5), q);
            return Ok(Value::int(0));
        }
        Ok(Value::int(p.send(r, arg(x, 5)) as i32))
    });
    vm.method(o, "cancel", 1, |vm, _, x| {
        let i = vm.to_num(arg(x, 0))? as u32;
        let p = pg();
        if p.reqs.remove(&i).is_some() {
            p.net.cancel(i);
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "socket", 3, |vm, _, x| {
        let (u, pr) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?);
        let Some(u) = Url::parse(&u, None) else { return Ok(Value::int(0)) };
        Ok(Value::int(pg().socket(&u, &pr, arg(x, 2)) as i32))
    });
    vm.method(o, "socketSend", 3, |vm, _, x| {
        let i = vm.to_num(arg(x, 0))? as u32;
        let op = vm.to_num(arg(x, 1))? as u8;
        let b = if arg(x, 2).is_str() {
            sarg(vm, x, 2)?.into_bytes()
        } else {
            js::builtins::typed::bytes_of(arg(x, 2)).unwrap_or_default()
        };
        if let Some(s) = pg().sockets.get(&i) {
            let _ = s.0.send((op, b));
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "decode", 2, |vm, _, x| {
        let b = js::builtins::typed::bytes_of(arg(x, 0)).unwrap_or_default();
        let l = if arg(x, 1).is_undef() { None } else { Some(sarg(vm, x, 1)?) };
        let strict = arg(x, 2).truthy();
        if strict && matches!(l.as_deref(), None | Some("utf-8" | "utf8")) && std::str::from_utf8(&b).is_err() {
            return Ok(Value::NULL);
        }
        let s = if arg(x, 3).truthy() && matches!(l.as_deref(), None | Some("utf-8" | "utf8")) {
            String::from_utf8_lossy(&b).into_owned()
        } else {
            crate::net::to_text(&b, l.as_deref())
        };
        Ok(vm.str(&s))
    });
    vm.method(o, "encode", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        Ok(Value::obj(js::builtins::typed::new_typed(vm, Ty::U8, s.into_bytes())))
    });
    vm.method(o, "base64", 1, |vm, _, x| {
        let b = js::builtins::typed::bytes_of(arg(x, 0)).unwrap_or_default();
        Ok(vm.str(&js::builtins::typed::base64(&b, false, true)))
    });
    vm.method(o, "zip", 3, |vm, _, x| {
        use std::io::{Read, Write};
        let (b, f, un) =
            (js::builtins::typed::bytes_of(arg(x, 0)).unwrap_or_default(), sarg(vm, x, 1)?, arg(x, 2).truthy());
        let mut o = vec![];
        let c = flate2::Compression::default();
        let r = match (&f[..], un) {
            ("gzip", true) => flate2::read::MultiGzDecoder::new(&b[..]).read_to_end(&mut o).map(|_| ()),
            ("deflate", true) => flate2::read::ZlibDecoder::new(&b[..]).read_to_end(&mut o).map(|_| ()),
            (_, true) => flate2::read::DeflateDecoder::new(&b[..]).read_to_end(&mut o).map(|_| ()),
            ("gzip", _) => {
                let mut e = flate2::write::GzEncoder::new(&mut o, c);
                e.write_all(&b).and_then(|_| e.finish().map(|_| ()))
            }
            ("deflate", _) => {
                let mut e = flate2::write::ZlibEncoder::new(&mut o, c);
                e.write_all(&b).and_then(|_| e.finish().map(|_| ()))
            }
            _ => {
                let mut e = flate2::write::DeflateEncoder::new(&mut o, c);
                e.write_all(&b).and_then(|_| e.finish().map(|_| ()))
            }
        };
        if r.is_err() {
            return vm.type_err("The compressed data was not valid");
        }
        Ok(Value::obj(js::builtins::typed::new_typed(vm, Ty::U8, o)))
    });
    vm.method(o, "digest", 2, |vm, _, x| {
        let a = sarg(vm, x, 0)?.to_ascii_uppercase();
        let b = js::builtins::typed::bytes_of(arg(x, 1)).unwrap_or_default();
        let al = match &a[..] {
            "SHA-1" => &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
            "SHA-256" => &ring::digest::SHA256,
            "SHA-384" => &ring::digest::SHA384,
            "SHA-512" => &ring::digest::SHA512,
            _ => return dom_err(vm, "NotSupportedError", "Unrecognized name."),
        };
        Ok(Value::obj(js::builtins::typed::new_buffer(vm, ring::digest::digest(al, &b).as_ref().to_vec())))
    });
    vm.method(o, "hmac", 3, |vm, _, x| {
        let a = sarg(vm, x, 0)?.to_ascii_uppercase();
        let (k, b) = (
            js::builtins::typed::bytes_of(arg(x, 1)).unwrap_or_default(),
            js::builtins::typed::bytes_of(arg(x, 2)).unwrap_or_default(),
        );
        use ring::hmac::*;
        let al = match &a[..] {
            "SHA-1" => HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            "SHA-256" => HMAC_SHA256,
            "SHA-384" => HMAC_SHA384,
            "SHA-512" => HMAC_SHA512,
            _ => return dom_err(vm, "NotSupportedError", "Unrecognized name."),
        };
        Ok(Value::obj(js::builtins::typed::new_buffer(vm, sign(&Key::new(al, &k), &b).as_ref().to_vec())))
    });
    // AES-GCM: aes(seal, key, iv, additional data, bytes)
    vm.method(o, "aes", 5, |vm, _, x| {
        let g = |i: usize| js::builtins::typed::bytes_of(arg(x, i)).unwrap_or_default();
        use ring::aead::*;
        let (k, iv, ad, mut b) = (g(1), g(2), g(3), g(4));
        let al = if k.len() == 16 { &AES_128_GCM } else { &AES_256_GCM };
        let (Ok(k), Ok(n)) = (UnboundKey::new(al, &k), Nonce::try_assume_unique_for_key(&iv)) else {
            return dom_err(vm, "OperationError", "");
        };
        let k = LessSafeKey::new(k);
        let r = if arg(x, 0).truthy() {
            k.seal_in_place_append_tag(n, Aad::from(ad), &mut b).is_ok()
        } else {
            match k.open_in_place(n, Aad::from(ad), &mut b) {
                Ok(p) => {
                    let l = p.len();
                    b.truncate(l);
                    true
                }
                Err(_) => false,
            }
        };
        if !r {
            return dom_err(vm, "OperationError", "");
        }
        Ok(Value::obj(js::builtins::typed::new_buffer(vm, b)))
    });
    vm.method(o, "random", 1, |vm, _, x| {
        let v = arg(x, 0);
        let Some(o) = v.to_obj().filter(|o| o.class == Class::Typed) else {
            return vm.type_err("parameter 1 is not of type 'ArrayBufferView'.");
        };
        let n = o.typed_len().unwrap_or(0) * o.typed().ty.size();
        if n > 65536 {
            return dom_err(vm, "QuotaExceededError", "The requested length exceeds 65536.");
        }
        let t = o.typed();
        let _ =
            ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut t.buf.buf().data[t.off..t.off + n]);
        Ok(v)
    });
    vm.method(o, "handlers", 2, |vm, _, x| {
        let s = sarg(vm, x, 1)?;
        handlers(vm, arg(x, 0).as_obj(), &s);
        Ok(Value::UNDEF)
    });
    vm.method(o, "keep", 1, |_, _, x| {
        let p = pg();
        if !p.keep.contains(&arg(x, 0)) {
            p.keep.push(arg(x, 0));
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "drop", 1, |_, _, x| {
        pg().keep.retain(|k| *k != arg(x, 0));
        Ok(Value::UNDEF)
    });
    vm.method(o, "task", 1, |_, _, x| {
        let r = RVec::from(x.to_vec());
        pg().tasks.push_back(Box::new(move |vm| {
            run_cb(vm, r[0], Value::UNDEF, &r[1..]);
        }));
        Ok(Value::UNDEF)
    });
    vm.method(o, "hook", 2, |_, _, x| {
        let p = pg();
        let f = arg(x, 0);
        p.hooks.retain(|h| *h != f);
        if arg(x, 1).truthy() {
            p.hooks.push(f);
            p.hook_dirty = true;
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "observe", 1, |_, _, x| {
        let p = pg();
        p.observer = arg(x, 0);
        p.d.observed = p.observer.is_obj();
        Ok(Value::UNDEF)
    });
    vm.method(o, "records", 0, |vm, _, _| {
        let v = std::mem::take(&mut pg().d.records);
        let mut o = vec![];
        for r in v {
            let z = vm.new_object();
            let k = vm.str(["childList", "attributes", "characterData"][r.kind as usize]);
            put(vm, z, "type", k);
            let t = wrap(vm, r.target);
            put(vm, z, "target", t);
            for (n, l) in [("addedNodes", &r.added), ("removedNodes", &r.removed)] {
                let l = crate::node::list(vm, l.clone());
                put(vm, z, n, l);
            }
            let (a, b) = (wrap(vm, r.prev), wrap(vm, r.next));
            put(vm, z, "previousSibling", a);
            put(vm, z, "nextSibling", b);
            let a = r.attr.map_or(Value::NULL, |a| vm.str(a.s()));
            put(vm, z, "attributeName", a);
            put(vm, z, "attributeNamespace", Value::NULL);
            let s = r.old.map_or(Value::NULL, |s| vm.str(&s));
            put(vm, z, "oldValue", s);
            o.push(Value::obj(z));
        }
        Ok(Value::obj(vm.new_array(o)))
    });
    vm.method(o, "cookie", 1, |vm, _, x| {
        let p = pg();
        if x.is_empty() {
            return Ok(vm.str(&p.net.cookies(&p.url, true)));
        }
        let s = sarg(vm, x, 0)?;
        p.net.set_cookie(&p.url, &s, true);
        p.env.dirty.set(true);
        Ok(Value::UNDEF)
    });
    vm.method(o, "push", 3, |vm, _, x| {
        let p = pg();
        let s = if arg(x, 0).is_nullish() {
            None
        } else {
            let v = js::builtins::json::stringify(vm, arg(x, 0), Value::UNDEF, Value::UNDEF)?;
            if v.is_str() {
                Some(v.as_str().to_rust())
            } else {
                None
            }
        };
        let u = if arg(x, 1).is_nullish() {
            p.url.clone()
        } else {
            let s = sarg(vm, x, 1)?;
            match Url::parse(&s, Some(&p.base)) {
                Some(u) if u.origin() == p.url.origin() && (u.scheme != "file" || u.path == p.url.path) => u,
                _ => {
                    return dom_err(
                        vm,
                        "SecurityError",
                        "A history state object with that URL cannot be created in this document.",
                    )
                }
            }
        };
        p.push(u.href(), s, arg(x, 2).truthy());
        if p.base == p.url {
            p.base = u.clone();
        }
        p.url = u;
        Ok(Value::UNDEF)
    });
    vm.method(o, "go", 1, |vm, _, x| {
        let n = vm.to_num(arg(x, 0))? as i32;
        pg().nav = Some(if n == 0 { Nav::Reload } else { Nav::Travel(n) });
        Ok(Value::UNDEF)
    });
    vm.method(o, "histLen", 0, |_, _, _| Ok(Value::int(pg().hist.len().max(1) as i32)));
    vm.method(o, "state", 0, |vm, _, _| Ok(state(vm)));
    vm.method(o, "rect", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let p = pg().layout();
        let r = if i == DOC { crate::raster::Rect::new(0.0, 0.0, p.vw, p.vh) } else { p.rect(i) };
        let v = [r.x, r.y, r.w, r.h].map(|v| Value::num(v as f64)).to_vec();
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(o, "box", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let p = pg().layout();
        let v = match p.tree.of.get(&i) {
            Some(b) => {
                let b = &p.tree.b[*b as usize];
                let s = &b.style;
                vec![
                    (b.w - s.border(1) - s.border(3) - b.pad[1] - b.pad[3]).max(0.0),
                    (b.h - s.border(0) - s.border(2) - b.pad[0] - b.pad[2]).max(0.0),
                    b.pad[3],
                    b.pad[0],
                    b.w,
                    b.h,
                ]
            }
            None => vec![0.0; 6],
        };
        let v = v.iter().map(|v| Value::num(*v as f64)).collect();
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(o, "textRects", 3, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let (a, b) = (vm.to_num(arg(x, 1))? as usize, vm.to_num(arg(x, 2))? as usize);
        let v = crate::node::text_rects(pg().layout(), i, a, b);
        let mut o = vec![];
        for r in v {
            let q = [r.x, r.y, r.w, r.h].map(|v| Value::num(v as f64)).to_vec();
            o.push(Value::obj(vm.new_array(q)));
        }
        Ok(Value::obj(vm.new_array(o)))
    });
    vm.method(o, "media", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        Ok(Value::bool(css::media(&css::tokens(&s), &pg().st.media)))
    });
    vm.method(o, "supports", 2, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        if x.len() > 1 {
            let v = sarg(vm, x, 1)?;
            return Ok(Value::bool(css::declare(&s, css::tokens(&v), false, &mut vec![])));
        }
        let t = css::tokens(&s);
        Ok(Value::bool(css::supports(&t) || css::supports(&[css::Tk::Block('(', t.into())])))
    });
    vm.method(o, "selector", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        Ok(Value::bool(css::selectors(&s).is_some()))
    });
    // Sheets are addressed by their owner element, or by number for constructed ones.
    vm.method(o, "sheetNew", 0, |_, _, _| {
        let p = pg();
        let i = p.next;
        p.next += 1;
        p.made.insert(i, Rc::new(vec![]));
        Ok(Value::int(i as i32))
    });
    vm.method(o, "sheetText", 2, |vm, _, x| {
        let s = sarg(vm, x, 1)?;
        let r = Rc::new(css::sheet(&s));
        sheet_store(vm, arg(x, 0), r)?;
        Ok(Value::UNDEF)
    });
    vm.method(o, "sheetRules", 1, |vm, _, x| {
        let r = sheet_rules(vm, arg(x, 0))?;
        let mut v = vec![];
        for q in r.iter() {
            v.push(rule_obj(vm, q));
        }
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(o, "sheetInsert", 3, |vm, _, x| {
        let s = sarg(vm, x, 1)?;
        let i = vm.to_num(arg(x, 2))? as usize;
        let n = css::sheet(&s);
        let mut r = sheet_rules(vm, arg(x, 0))?;
        if n.len() != 1 {
            return dom_err(vm, "SyntaxError", "Failed to parse the rule.");
        }
        if i > r.len() {
            return dom_err(vm, "IndexSizeError", "The index provided is larger than the maximum index.");
        }
        if let Some((p, k)) = sheet_slot(vm, arg(x, 0)) {
            let v = p.rules_mut(k);
            drop(r);
            if let Some(v) = v {
                Rc::make_mut(v).insert(i, n.into_iter().next().unwrap());
            }
            p.order_sheets();
        } else {
            Rc::make_mut(&mut r).insert(i, n.into_iter().next().unwrap());
        }
        Ok(Value::int(i as i32))
    });
    vm.method(o, "sheetDelete", 2, |vm, _, x| {
        let i = vm.to_num(arg(x, 1))? as usize;
        let n = sheet_rules(vm, arg(x, 0))?.len();
        if i >= n {
            return dom_err(vm, "IndexSizeError", "The index provided is larger than the maximum index.");
        }
        if let Some((p, k)) = sheet_slot(vm, arg(x, 0)) {
            if let Some(v) = p.rules_mut(k) {
                Rc::make_mut(v).remove(i);
            }
            p.order_sheets();
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "sheetReplace", 3, |vm, _, x| {
        let i = vm.to_num(arg(x, 1))? as usize;
        let s = sarg(vm, x, 2)?;
        let n = css::sheet(&s);
        if let Some((p, k)) = sheet_slot(vm, arg(x, 0)) {
            if let (Some(v), Some(n)) = (p.rules_mut(k), n.into_iter().next()) {
                let v = Rc::make_mut(v);
                if i < v.len() {
                    v[i] = n;
                }
            }
            p.order_sheets();
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "sheetInfo", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        Ok(match pg().sheets.get(&i) {
            Some(s) => {
                let u = s.url.clone();
                vm.str(&u)
            }
            None => Value::NULL,
        })
    });
    vm.method(o, "ruleObj", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        Ok(match css::sheet(&s).first() {
            Some(r) => rule_obj(vm, r),
            None => Value::NULL,
        })
    });
    vm.method(o, "adopt", 2, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let mut v = vec![];
        if let Some(a) = arg(x, 1).to_obj() {
            for e in a.elements.clone() {
                v.push(vm.to_num(e)? as u32);
            }
        }
        let p = pg();
        let h = p.d.host_of(i);
        p.adopted.retain(|a| a.0 != h);
        if !v.is_empty() {
            p.adopted.push((h, v));
        }
        p.order_sheets();
        Ok(Value::UNDEF)
    });
    vm.method(o, "define", 5, |vm, _, x| {
        let n = sarg(vm, x, 0)?;
        let mut obs = vec![];
        if let Some(a) = arg(x, 2).to_obj() {
            for e in a.elements.clone() {
                obs.push(Name::new(&vm.to_rust(e)?));
            }
        }
        let c = arg(x, 3).as_obj().elements.clone();
        let ext = if arg(x, 4).is_undef() { None } else { Some(Name::new(&sarg(vm, x, 4)?)) };
        let p = pg();
        p.custom.insert(
            Name::new(&n),
            Custom { ctor: arg(x, 1), observed: obs, cbs: [c[0], c[1], c[2], c[3]], extends: ext },
        );
        let nn = Name::new(&n);
        fn find(d: &Dom, r: Id, n: Name, o: &mut Vec<Id>) {
            for k in d.descend(r) {
                if custom_name(d, k) == Some(n) {
                    o.push(k);
                }
                if let Some(x) = d.ex(k) {
                    if x.shadow != 0 {
                        find(d, x.shadow, n, o);
                    }
                }
            }
        }
        let mut v = vec![];
        find(&p.d, DOC, nn, &mut v);
        p.d.style_version += 1;
        for i in v {
            if p.d.elem(i).is_some() {
                upgrade(vm, i);
            }
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "upgrade", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        for k in pg().d.descend(i).chain([i]).collect::<Vec<_>>() {
            upgrade(vm, k);
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "parse", 2, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        let i = crate::node::parse_document(&mut pg().d, s, arg(x, 1).truthy());
        Ok(wrap(vm, i))
    });
    vm.method(o, "faces", 0, |vm, _, _| {
        let v = pg().st.faces.clone();
        let mut o = vec![];
        for f in v {
            let s = f.iter().map(|d| format!("{}:{}", d.name.s(), css::css_text(&d.v))).collect::<Vec<_>>().join(";");
            o.push(vm.str(&s));
        }
        Ok(Value::obj(vm.new_array(o)))
    });
    vm.method(o, "wasm", 0, |vm, _, _| Ok(Value::obj(js::jit::wasm_api::make(vm))));
    vm.method(o, "moduleBytes", 1, |vm, _, x| {
        let b = js::jit::wasm_api::module_bytes(arg(x, 0)).unwrap_or_default();
        Ok(Value::obj(js::builtins::typed::new_buffer(vm, b)))
    });
    vm.method(o, "addFace", 2, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        let b = js::builtins::typed::bytes_of(arg(x, 1)).unwrap_or_default();
        let r = css::sheet(&format!("@font-face{{{s}}}"));
        let p = pg();
        let ok = matches!(r.first(), Some(Rule::FontFace(f)) if add_face(f, b));
        p.relayout = true;
        p.repaint = true;
        Ok(Value::bool(ok))
    });
    vm.method(o, "image", 3, |vm, _, x| crate::canvas::image_op(vm, x));
    vm.method(o, "path", 2, |vm, _, x| crate::canvas::path_op(vm, x));
    vm.method(o, "setAnim", 2, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let s = sarg(vm, x, 1)?;
        let p = pg();
        p.overlay(i, &s);
        Ok(Value::UNDEF)
    });
    vm.method(o, "error", 2, |vm, _, x| {
        let (n, m) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?);
        Ok(dom_exception(vm, &n, &m))
    });
    vm.method(o, "submit", 2, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let s = if arg(x, 1).is_obj() { node_arg(vm, x, 1)? } else { 0 };
        crate::elem::send_form(vm, i, s)?;
        Ok(Value::UNDEF)
    });
    vm.method(o, "result", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        Ok(vm.str(&pg().d.ex(i).map_or(String::new(), |x| x.result.clone())))
    });
    vm.method(o, "frameName", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        Ok(Value::bool(pg().frames.iter().any(|f| f.0 == i)))
    });
    // Messages between a page and its frames travel as JSON text.
    vm.method(o, "framePost", 3, |vm, _, x| {
        let s = sarg(vm, x, 1)?;
        let p = pg();
        let o = p.url.origin();
        if arg(x, 0).is_obj() {
            let i = node_arg(vm, x, 0)?;
            if let Some(f) = p.frames.iter_mut().find(|f| f.0 == i) {
                deliver(&mut f.1.page, 0, s, o);
            }
        } else if let Some(q) = p.parent {
            let mut q = q;
            if arg(x, 0).truthy() {
                while let Some(z) = unsafe { (*q).parent } {
                    q = z;
                }
            }
            deliver(unsafe { &mut *q }, p.frame_id, s, o);
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "layoutText", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let s = crate::node::inner_text(pg().layout(), i);
        Ok(vm.str(&s))
    });
    vm.method(o, "formText", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        Ok(vm.str(&crate::elem::form_text(&s)))
    });
    vm.method(o, "percent", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        Ok(vm.str(&String::from_utf8_lossy(&crate::net::unescape(&s))))
    });
    vm.method(o, "blob", 3, |vm, _, x| {
        let u = sarg(vm, x, 0)?;
        let b = if x.len() > 1 {
            let t = sarg(vm, x, 2)?;
            Some((js::builtins::typed::bytes_of(x[1]).unwrap_or_default(), t))
        } else {
            None
        };
        crate::net::blob(u, b);
        Ok(Value::UNDEF)
    });
    vm.method(o, "log", 2, |vm, _, x| {
        let (k, s) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?);
        (pg().env.log)(&k, &s);
        Ok(Value::UNDEF)
    });
    vm.method(o, "disk", 2, |vm, _, x| {
        let k = sarg(vm, x, 0)?;
        let p = pg();
        let o = p.url.origin() + "#db";
        let mut m = p.env.local.borrow_mut();
        let s = m.entry(o).or_default();
        let i = s.iter().position(|e| e.0 == k);
        if x.len() < 2 {
            return Ok(i.map_or(Value::NULL, |i| vm.str(&s[i].1)));
        }
        p.env.dirty.set(true);
        if x[1].is_null() {
            if let Some(i) = i {
                s.remove(i);
            }
            return Ok(Value::UNDEF);
        }
        let v = x[1].as_str().to_rust();
        match i {
            Some(i) => s[i].1 = v,
            None => s.push((k, v)),
        }
        Ok(Value::UNDEF)
    });
    vm.method(o, "worker", 4, |vm, _, x| {
        let (u, n) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?);
        Ok(Value::int(pg().worker(u, n, arg(x, 2).truthy(), arg(x, 3)) as i32))
    });
    vm.method(o, "pbkdf2", 5, |vm, _, x| {
        let a = sarg(vm, x, 0)?.to_ascii_uppercase();
        let g = |i: usize| js::builtins::typed::bytes_of(arg(x, i)).unwrap_or_default();
        use ring::pbkdf2::*;
        let al = match &a[..] {
            "SHA-1" => PBKDF2_HMAC_SHA1,
            "SHA-384" => PBKDF2_HMAC_SHA384,
            "SHA-512" => PBKDF2_HMAC_SHA512,
            _ => PBKDF2_HMAC_SHA256,
        };
        let Some(n) = std::num::NonZeroU32::new(vm.to_num(arg(x, 3))? as u32) else {
            return dom_err(vm, "OperationError", "PBKDF2 requires at least one iteration.");
        };
        let mut o = vec![0; vm.to_num(arg(x, 4))? as usize];
        derive(al, n, &g(2), &g(1), &mut o);
        Ok(Value::obj(js::builtins::typed::new_buffer(vm, o)))
    });
    crate::elem::helpers(vm, o);
    vm.method(o, "audio", 1, crate::webaudio::call);
    let a = vm.str(crate::net::AGENT);
    put(vm, o, "agent", a);
    let a = vm.str(crate::net::PLATFORM);
    put(vm, o, "platform", a);
    put(vm, o, "cores", Value::int(std::thread::available_parallelism().map_or(1, |n| n.get()) as i32));
    put(vm, o, "headless", Value::bool(p.env.headless));
    let s = vm.new_array(vec![Value::int(p.env.screen.0), Value::int(p.env.screen.1)]);
    put(vm, o, "screen", Value::obj(s));
    let g = vm.global;
    put(vm, o, "global", Value::obj(g));
    o
}
fn deliver(p: &mut Page, from: Id, s: String, origin: String) {
    p.tasks.push_back(Box::new(move |vm| {
        let v = vm.str(&s);
        let o = vm.str(&origin);
        let f = if from != 0 && pg().d.elem(from).is_some() { wrap(vm, from) } else { Value::NULL };
        if let Err(e) = lib(vm, 6, "frameMessage", &[v, o, f]) {
            report(vm, e);
        }
    }));
}
enum Slot {
    Owner(Id),
    Made(u32),
}
fn sheet_slot(vm: &mut Vm, v: Value) -> Option<(&'static mut Page, Slot)> {
    let p = pg();
    if v.is_obj() {
        let i = node(vm, v).ok()?;
        return Some((p, Slot::Owner(i)));
    }
    Some((p, Slot::Made(v.as_num() as u32)))
}
impl Page {
    fn rules_mut(&mut self, s: Slot) -> Option<&mut Rc<Vec<Rule>>> {
        match s {
            Slot::Owner(i) => {
                self.st.sheets.truncate(1);
                self.sheets.get_mut(&i).map(|s| &mut s.rules)
            }
            Slot::Made(i) => {
                self.st.sheets.truncate(1);
                self.made.get_mut(&i)
            }
        }
    }
}
fn sheet_rules(vm: &mut Vm, v: Value) -> Res<Rc<Vec<Rule>>> {
    Ok(match sheet_slot(vm, v) {
        Some((p, Slot::Owner(i))) => p.sheets.get(&i).map(|s| s.rules.clone()),
        Some((p, Slot::Made(i))) => p.made.get(&i).cloned(),
        None => None,
    }
    .unwrap_or_default())
}
fn sheet_store(vm: &mut Vm, v: Value, r: Rc<Vec<Rule>>) -> Res<()> {
    if let Some((p, k)) = sheet_slot(vm, v) {
        if let Some(s) = p.rules_mut(k) {
            *s = r;
        }
        p.order_sheets();
    }
    Ok(())
}
/// {type, text, selector, style, rules, cond} for the CSSOM.
fn rule_obj(vm: &mut Vm, r: &Rule) -> Value {
    let o = vm.new_object();
    let t = vm.str(&css::rule_text(r));
    put(vm, o, "text", t);
    let set = |vm: &mut Vm, ty: &str, f: &[(&str, String)], sub: Option<&Vec<Rule>>| {
        let t = vm.str(ty);
        put(vm, o, "type", t);
        for (k, v) in f {
            let v = vm.str(v);
            put(vm, o, k, v);
        }
        if let Some(s) = sub {
            let mut v = vec![];
            for r in s {
                v.push(rule_obj(vm, r));
            }
            let a = vm.new_array(v);
            put(vm, o, "rules", Value::obj(a));
        }
    };
    match r {
        Rule::Style(_, s, d, n) => {
            set(vm, "style", &[("selector", s.to_string()), ("style", css::decl_text(d))], Some(n))
        }
        Rule::Group(k, c, v) => set(
            vm,
            ["media", "supports", "layer", "container", "group"][*k as usize],
            &[("cond", css::css_text(c))],
            Some(v),
        ),
        Rule::Keyframes(n, f) => {
            set(vm, "keyframes", &[("name", n.s().into())], None);
            let mut v = vec![];
            for (p, d) in f.iter() {
                let q = vm.new_object();
                let (a, b) = (vm.str(&format!("{}%", p * 100.0)), vm.str(&css::decl_text(d)));
                put(vm, q, "key", a);
                put(vm, q, "style", b);
                v.push(Value::obj(q));
            }
            let a = vm.new_array(v);
            put(vm, o, "frames", Value::obj(a));
        }
        Rule::FontFace(d) => set(
            vm,
            "font-face",
            &[(
                "style",
                d.iter().map(|d| format!("{}: {};", d.name.s(), css::css_text(&d.v))).collect::<Vec<_>>().join(" "),
            )],
            None,
        ),
        Rule::Import(u, m) => set(vm, "import", &[("href", u.to_string()), ("cond", css::css_text(m))], None),
        _ => set(vm, "other", &[], None),
    }
    Value::obj(o)
}
