//! Runner for the official ECMAScript conformance suite.
//! usage: jsrun --test262 DIR [--jobs N] [--fail FILE] [--list FILE] FILTER...
use js::builtins::atomics::Mem;
use js::object::*;
use js::value::Value;
use js::Vm;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn walk(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_file() {
        if p.extension().is_some_and(|e| e == "js") && !p.to_string_lossy().contains("_FIXTURE") {
            out.push(p.into());
        }
        return;
    }
    let Ok(d) = std::fs::read_dir(p) else { return };
    let mut v: Vec<_> = d.flatten().map(|e| e.path()).collect();
    v.sort();
    for x in v {
        walk(&x, out);
    }
}
#[derive(Default)]
struct Meta {
    flags: Vec<String>,
    includes: Vec<String>,
    neg: Option<(String, String)>,
}
fn meta(s: &str) -> Meta {
    let mut m = Meta::default();
    let s = &s.replace('\r', "\n");
    let Some(a) = s.find("/*---") else { return m };
    let y = &s[a + 5..s.find("---*/").unwrap_or(s.len())];
    let list = |l: &str| {
        l.trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
    };
    let (mut key, mut ty, mut phase) = (String::new(), String::new(), String::new());
    for l in y.lines() {
        let t = l.trim();
        if !l.starts_with(' ') {
            if let Some((k, v)) = l.split_once(':') {
                key = k.trim().into();
                match k.trim() {
                    "flags" => m.flags = list(v),
                    "includes" => m.includes = list(v),
                    _ => {}
                }
            }
            continue;
        }
        match &*key {
            "negative" => {
                if let Some(v) = t.strip_prefix("type:") {
                    ty = v.trim().into();
                }
                if let Some(v) = t.strip_prefix("phase:") {
                    phase = v.trim().into();
                }
            }
            "includes" => {
                if let Some(v) = t.strip_prefix("- ") {
                    m.includes.push(v.trim().into());
                }
            }
            "flags" => {
                if let Some(v) = t.strip_prefix("- ") {
                    m.flags.push(v.trim().into());
                }
            }
            _ => {}
        }
    }
    if !ty.is_empty() {
        m.neg = Some((phase, ty));
    }
    m
}
fn host(vm: &mut Vm) {
    let g = vm.global;
    vm.method(g, "print", 1, |vm, _, x| {
        let s = vm.to_str(x[0])?.to_rust();
        OUT.with(|o| o.borrow_mut().push(s));
        Ok(Value::UNDEF)
    });
    let o = vm.new_object();
    vm.method(o, "gc", 0, |vm, _, _| {
        vm.gc();
        Ok(Value::UNDEF)
    });
    vm.method(o, "evalScript", 1, |vm, _, x| {
        let s = vm.to_str(x[0])?.to_rust();
        vm.eval(&s, "evalScript")
    });
    vm.method(o, "detachArrayBuffer", 1, |_, _, x| {
        js::builtins::typed::detach(x[0].as_obj());
        Ok(Value::NULL)
    });
    vm.method(o, "createRealm", 0, |vm, _, _| {
        let r = vm.create_realm();
        Ok(vm.in_realm(r, |vm| {
            host(vm);
            let k = vm.intern("$262");
            vm.get(vm.global, k).unwrap()
        }))
    });
    let k = vm.intern("AbstractModuleSource");
    let c = vm.module_source_ctor();
    vm.define(o, k, Value::obj(c), WC);
    agent(vm, o);
    let k = vm.intern("global");
    vm.define(o, k, Value::obj(g), WC);
    let k = vm.intern("IsHTMLDDA");
    let mut d = vm.func("IsHTMLDDA", 0, |_, _, _| Ok(Value::NULL));
    d.flags |= F_HTMLDDA;
    vm.define(o, k, Value::obj(d), WC);
    let k = vm.intern("$262");
    vm.define(g, k, Value::obj(o), WC);
}
const LIMIT: Duration = Duration::from_secs(15);
type Shared = (Arc<Mem>, Sender<()>);
/// The agents of a test: threads that share memory with it and send reports.
#[derive(Default)]
struct Agents {
    reports: Mutex<VecDeque<String>>,
    inboxes: Mutex<Vec<Sender<Shared>>>,
}
thread_local! {
    static AGENTS: RefCell<Arc<Agents>> = RefCell::default();
    /// Where an agent receives broadcasts.
    static INBOX: RefCell<Option<Receiver<Shared>>> = const { RefCell::new(None) };
}
fn agents() -> Arc<Agents> {
    AGENTS.with(|a| a.borrow().clone())
}
fn agent(vm: &mut Vm, root: js::value::Obj) {
    let o = vm.new_object();
    let k = vm.intern("agent");
    vm.define(root, k, Value::obj(o), WC);
    vm.method(o, "start", 1, |vm, _, x| {
        let src = vm.to_rust(x[0])?;
        let (hub, (tx, rx)) = (agents(), channel());
        hub.inboxes.lock().unwrap().push(tx);
        let run = move || {
            AGENTS.with(|a| *a.borrow_mut() = hub);
            INBOX.with(|i| *i.borrow_mut() = Some(rx));
            let mut vm = Vm::new();
            host(&mut vm);
            let deadline = Instant::now() + LIMIT;
            vm.deadline = Some(deadline);
            if let Err(e) = vm.eval(&src, "agent") {
                agents().reports.lock().unwrap().push_back(vm.describe_error(e));
            }
            vm.run_jobs();
            while vm.block_on_waits(deadline) {
                vm.run_jobs();
            }
        };
        std::thread::Builder::new().stack_size(16 << 20).spawn(run).unwrap();
        Ok(Value::UNDEF)
    });
    vm.method(o, "broadcast", 1, |_, _, x| {
        let mem = x[0].as_obj().buf().mem.clone().expect("a SharedArrayBuffer");
        let (tx, rx) = channel();
        for a in agents().inboxes.lock().unwrap().iter() {
            let _ = a.send((mem.clone(), tx.clone()));
        }
        drop(tx);
        // Returns once every agent has it; the channel closes then.
        while rx.recv_timeout(LIMIT).is_ok() {}
        Ok(Value::UNDEF)
    });
    vm.method(o, "receiveBroadcast", 1, |vm, _, x| {
        let Some((mem, got)) = INBOX.with(|i| i.borrow().as_ref()?.recv_timeout(LIMIT).ok()) else {
            return vm.type_err("no broadcast arrived");
        };
        let p = vm.protos[js::P::SharedArrayBuffer as usize];
        let b = js::builtins::typed::new_shared(vm, p, mem);
        let _ = got.send(());
        drop(got);
        vm.call(x[0], Value::UNDEF, &[Value::obj(b)])
    });
    vm.method(o, "report", 1, |vm, _, x| {
        let s = vm.to_rust(x[0])?;
        agents().reports.lock().unwrap().push_back(s);
        Ok(Value::UNDEF)
    });
    vm.method(o, "getReport", 0, |vm, _, _| {
        let r = agents().reports.lock().unwrap().pop_front();
        Ok(r.map_or(Value::NULL, |s| vm.str(&s)))
    });
    vm.method(o, "sleep", 1, |vm, _, x| {
        std::thread::sleep(Duration::from_secs_f64(vm.to_num(x[0])?.max(0.0) / 1000.0));
        Ok(Value::UNDEF)
    });
    vm.method(o, "monotonicNow", 0, |_, _, _| {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        Ok(Value::num(START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0))
    });
    vm.method(o, "leaving", 0, |_, _, _| Ok(Value::UNDEF));
}
thread_local! { static OUT: RefCell<Vec<String>> = const { RefCell::new(vec![]) }; }
fn run(root: &Path, file: &Path, src: &str, m: &Meta, strict: bool) -> Result<(), String> {
    let has = |f: &str| m.flags.iter().any(|x| x == f);
    OUT.with(|o| o.borrow_mut().clear());
    let mut vm = Vm::new();
    match std::env::var("JS_JIT").as_deref() {
        Ok("off") => vm.no_jit = true,
        Ok("stress") => vm.hot = 2,
        _ => {}
    }
    AGENTS.with(|a| *a.borrow_mut() = Arc::default());
    host(&mut vm);
    vm.gc_stress = std::env::var_os("JS_GC_STRESS").is_some();
    let deadline = Instant::now() + LIMIT;
    vm.deadline = Some(deadline);
    vm.can_block = !has("CanBlockIsFalse");
    vm.loader = Some(Box::new(|s, r| {
        if s == "<module source>" {
            // The smallest WebAssembly module.
            return Ok((s.into(), b"\0asm\x01\0\0\0".to_vec()));
        }
        let p = Path::new(r).parent().unwrap().join(s);
        let p = std::fs::canonicalize(p).map_err(|e| e.to_string())?;
        std::fs::read(&p).map(|t| (p.to_string_lossy().into_owned(), t)).map_err(|e| e.to_string())
    }));
    if !has("raw") {
        let mut inc = vec!["assert.js".to_string(), "sta.js".into()];
        if has("async") {
            inc.push("doneprintHandle.js".into());
        }
        inc.extend(m.includes.iter().cloned());
        for i in inc {
            let t = std::fs::read_to_string(root.join("harness").join(&i)).map_err(|e| e.to_string())?;
            if let Err(e) = vm.eval(&t, &i) {
                return Err(format!("harness {i}: {}", vm.describe_error(e)));
            }
        }
    }
    let text = if strict { format!("\"use strict\";\n{src}") } else { src.to_string() };
    // Modules import themselves by path.
    let file = if has("module") { std::fs::canonicalize(file).unwrap() } else { file.to_path_buf() };
    let name = file.to_string_lossy();
    let mut r = if has("module") { vm.eval_module(&text, &name).map(Value::obj) } else { vm.eval(&text, &name) };
    vm.run_jobs();
    while vm.block_on_waits(deadline) {
        vm.run_jobs();
    }
    if has("module") {
        if let Ok(p) = r {
            if p.as_obj().promise().state == 2 {
                r = Err(p.as_obj().promise().value);
            }
        }
    }
    match (&m.neg, r) {
        (None, Err(e)) => Err(vm.describe_error(e).lines().take(2).collect::<Vec<_>>().join(" ")),
        (None, Ok(_)) => {
            if has("async") {
                let o = OUT.with(|o| o.borrow().clone());
                if o.iter().any(|l| l == "Test262:AsyncTestComplete") {
                    Ok(())
                } else {
                    Err(o.first().cloned().unwrap_or("async test did not complete".into()))
                }
            } else {
                Ok(())
            }
        }
        (Some((_, t)), Err(e)) => {
            let n = e
                .to_obj()
                .and_then(|o| {
                    let k = vm.intern("constructor");
                    let c = vm.get(o, k).ok()?.to_obj()?;
                    let k = vm.intern("name");
                    let n = vm.get(c, k).ok()?;
                    vm.to_rust(n).ok()
                })
                .unwrap_or_default();
            if n == *t {
                Ok(())
            } else {
                Err(format!("expected {t}, got {n}"))
            }
        }
        (Some((p, t)), Ok(_)) => Err(format!("expected {p} {t}")),
    }
}
/// Worker process: reads paths on stdin, writes one result line each.
fn worker(root: &Path) {
    let root = root.to_path_buf();
    std::panic::set_hook(Box::new(|i| {
        println!("P\t{}", i.to_string().replace('\n', " "));
        let _ = std::io::stdout().flush();
    }));
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            for l in std::io::stdin().lock().lines().map_while(Result::ok) {
                let f = PathBuf::from(&l);
                let src = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).into_owned();
                let m = meta(&src);
                let has = |x: &str| m.flags.iter().any(|f| f == x);
                let mut r = Ok(());
                if !has("onlyStrict") {
                    r = run(&root, &f, &src, &m, false);
                }
                if r.is_ok() && !has("noStrict") && !has("raw") && !has("module") {
                    r = run(&root, &f, &src, &m, true).map_err(|e| format!("[strict] {e}"));
                }
                match r {
                    Ok(()) => println!("K"),
                    Err(e) => println!("F\t{}", e.replace('\n', " ")),
                }
                let _ = std::io::stdout().flush();
            }
        })
        .unwrap()
        .join()
        .ok();
}
pub fn main(args: &[String]) {
    let root = PathBuf::from(&args[0]);
    if args.get(1).is_some_and(|a| a == "--worker") {
        return worker(&root);
    }
    let (mut jobs, mut fail, mut filters, mut i) = (4, None, vec![], 1);
    let mut files = vec![];
    while i < args.len() {
        match args[i].as_str() {
            "--jobs" => {
                jobs = args[i + 1].parse().unwrap();
                i += 1;
            }
            "--fail" => {
                fail = Some(args[i + 1].clone());
                i += 1;
            }
            "--list" => {
                files.extend(
                    std::fs::read_to_string(&args[i + 1])
                        .unwrap()
                        .lines()
                        .map(|l| root.join("test").join(l.split('\t').next().unwrap())),
                );
                i += 1;
            }
            f => filters.push(f.to_string()),
        }
        i += 1;
    }
    if files.is_empty() {
        for f in if filters.is_empty() { vec!["language".into(), "built-ins".into(), "annexB".into()] } else { filters }
        {
            walk(&root.join("test").join(f), &mut files);
        }
    }
    let total = files.len();
    let q = Arc::new(Mutex::new(files.into_iter().rev().collect::<Vec<_>>()));
    let res = Arc::new(Mutex::new(Vec::<(String, char, String)>::new()));
    let exe = std::env::current_exe().unwrap();
    let hs: Vec<_> = (0..jobs)
        .map(|_| {
            let (q, res, root, exe) = (q.clone(), res.clone(), root.clone(), exe.clone());
            std::thread::spawn(move || loop {
                let mut c = std::process::Command::new(&exe)
                    .arg("--test262")
                    .arg(&root)
                    .arg("--worker")
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                let (mut si, mut so) = (c.stdin.take().unwrap(), std::io::BufReader::new(c.stdout.take().unwrap()));
                loop {
                    let Some(f) = q.lock().unwrap().pop() else {
                        drop(si);
                        let _ = c.wait();
                        return;
                    };
                    let _ = writeln!(si, "{}", f.display());
                    let mut l = String::new();
                    let n = so.read_line(&mut l).unwrap_or(0);
                    let name = f.strip_prefix(root.join("test")).unwrap().display().to_string();
                    let dead = n == 0 || l.starts_with('P');
                    let (k, m) = if n == 0 {
                        ('C', "process crashed".into())
                    } else {
                        (l.chars().next().unwrap(), l.get(2..).unwrap_or("").trim_end().to_string())
                    };
                    res.lock().unwrap().push((name, k, m));
                    if dead {
                        let _ = c.kill();
                        let _ = c.wait();
                        break;
                    }
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    let mut r = res.lock().unwrap().clone();
    r.sort();
    let mut dirs: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut out = String::new();
    let (mut ok, mut skip) = (0, 0);
    for (n, k, m) in &r {
        let d = n.split('/').take(2).collect::<Vec<_>>().join("/");
        let e = dirs.entry(d).or_default();
        match k {
            'K' => {
                ok += 1;
                e.0 += 1;
                e.1 += 1;
            }
            'S' => skip += 1,
            _ => {
                e.1 += 1;
                out.push_str(&format!("{n}\t{k}\t{m}\n"));
            }
        }
    }
    for (d, (a, b)) in dirs {
        println!("{:6.2}% {a:6}/{b:<6} {d}", a as f64 * 100.0 / b.max(1) as f64);
    }
    println!("TOTAL {ok}/{} = {:.2}% ({skip} skipped)", total - skip, ok as f64 * 100.0 / (total - skip).max(1) as f64);
    if let Some(f) = fail {
        std::fs::write(f, out).unwrap();
    }
}
