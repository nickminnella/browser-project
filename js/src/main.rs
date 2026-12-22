//! `jsrun`: runs scripts, modules, a REPL, or the test262 suite.
use js::builtins::console::{format_args, inspect};
use js::object::*;
use js::value::Value;
use js::{Res, Vm};
use std::path::{Path, PathBuf};
mod test262;

fn resolve(spec: &str, referrer: &str) -> Result<(String, Vec<u8>), String> {
    let base = Path::new(referrer).parent().unwrap_or(Path::new(""));
    let p: PathBuf = if spec.starts_with('/') || Path::new(spec).is_absolute() { spec.into() } else { base.join(spec) };
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    std::fs::read(&out).map(|t| (out.to_string_lossy().into_owned(), t)).map_err(|e| e.to_string())
}
/// Adds `console` and `print`.
fn host(vm: &mut Vm) {
    let c = vm.new_object();
    for n in ["log", "info", "debug"] {
        vm.method(c, n, 0, |vm, _, x| {
            println!("{}", format_args(vm, x));
            Ok(Value::UNDEF)
        });
    }
    for n in ["error", "warn"] {
        vm.method(c, n, 0, |vm, _, x| {
            eprintln!("{}", format_args(vm, x));
            Ok(Value::UNDEF)
        });
    }
    let g = vm.global;
    let k = vm.intern("console");
    vm.define(g, k, Value::obj(c), WC);
    vm.method(g, "print", 1, |vm, _, x| {
        println!("{}", format_args(vm, x));
        Ok(Value::UNDEF)
    });
    vm.method(g, "gc", 0, |vm, _, _| {
        vm.gc();
        Ok(Value::UNDEF)
    });
    let p = vm.new_object();
    vm.method(p, "now", 0, |_, _, _| {
        thread_local!(static T: std::time::Instant = std::time::Instant::now());
        Ok(Value::num(T.with(|t| t.elapsed().as_secs_f64() * 1000.0)))
    });
    let k = vm.intern("performance");
    vm.define(g, k, Value::obj(p), WC);
    vm.loader = Some(Box::new(resolve));
}
fn finish(vm: &mut Vm, r: Res) -> bool {
    let mut ok = true;
    if let Err(e) = r {
        let s = vm.describe_error(e);
        eprintln!("Uncaught {s}");
        ok = false;
    }
    vm.run_jobs();
    for p in std::mem::take(&mut vm.unhandled) {
        let s = vm.describe_error(p.promise().value);
        eprintln!("Uncaught (in promise) {s}");
        ok = false;
    }
    ok
}
fn main() {
    js::alloc::setup();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--test262") {
        return test262::main(&args[1..]);
    }
    let run = move || {
        let mut vm = Vm::new();
        #[cfg(unix)]
        js::jit::wasm_api::init(&mut vm);
        host(&mut vm);
        let (mut module, mut stats, mut ok, mut any) = (false, false, true, false);
        let mut it = args.iter();
        while let Some(x) = it.next() {
            match x.as_str() {
                "--module" | "-m" => module = true,
                "--stats" => stats = true,
                "--gc-stress" => vm.gc_stress = true,
                "--no-jit" => vm.no_jit = true,
                // Compiles almost everything, to find mistakes.
                "--jit-stress" => vm.hot = 2,
                "-e" => {
                    any = true;
                    let s = it.next().cloned().unwrap_or_default();
                    let r = vm.eval(&s, "eval");
                    if let Ok(v) = r {
                        if !v.is_undef() {
                            println!("{}", inspect(&mut vm, v, 3));
                        }
                    }
                    ok &= finish(&mut vm, r);
                }
                f => {
                    any = true;
                    let r = if module || f.ends_with(".mjs") {
                        vm.import_module(
                            &std::fs::canonicalize(f).map_or(f.into(), |p| p.to_string_lossy().into_owned()),
                            "",
                        )
                        .map(Value::obj)
                    } else {
                        match std::fs::read(f) {
                            Ok(t) => vm.eval(&String::from_utf8_lossy(&t), f),
                            Err(e) => {
                                eprintln!("{f}: {e}");
                                std::process::exit(2)
                            }
                        }
                    };
                    ok &= finish(&mut vm, r);
                }
            }
        }
        if !any {
            use std::io::{BufRead, Write};
            loop {
                print!("> ");
                let _ = std::io::stdout().flush();
                let mut l = String::new();
                if std::io::stdin().lock().read_line(&mut l).unwrap_or(0) == 0 {
                    break;
                }
                let r = vm.eval(&l, "repl");
                if let Ok(v) = r {
                    println!("{}", inspect(&mut vm, v, 3));
                }
                finish(&mut vm, r);
            }
        }
        if stats {
            eprintln!("live heap {} KiB, {} collections", vm.heap.live / 1024, vm.heap.collections);
        }
        if ok {
            0
        } else {
            1
        }
    };
    let code = std::thread::Builder::new().stack_size(16 << 20).spawn(run).unwrap().join().unwrap_or(3);
    std::process::exit(code);
}
