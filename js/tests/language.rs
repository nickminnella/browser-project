//! Small end-to-end checks of the engine. The full conformance run is
//! `jsrun --test262 PATH`, see the README.
use js::Vm;

/// Runs a script on a thread with room for deep recursion and returns its
/// completion value as text.
fn run(src: &'static str) -> String {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(move || {
            let mut vm = Vm::new();
            let r = vm.eval(src, "test.js").and_then(|v| {
                vm.run_jobs();
                vm.to_str(v)
            });
            match r {
                Ok(s) => s.to_rust(),
                Err(e) => format!("throws {}", vm.describe_error(e)),
            }
        })
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn classes_and_private_fields() {
    let s =
        "class A { #n = 1; static make() { return new A } get n() { return this.#n } inc() { this.#n++; return this } }
             class B extends A { inc() { return super.inc().inc ? this : 0 } } String([new B().inc().n, A.make().n])";
    assert_eq!(run(s), "2,1");
}

#[test]
fn generators_destructuring_and_spread() {
    let s = "function* g() { let x = yield 1; yield* [x, 3] } const i = g(); i.next();
             const { value } = i.next(2), [a, ...rest] = [...i, 4, 5]; String([value, a, rest])";
    assert_eq!(run(s), "2,3,4,5");
}

#[test]
fn closures_capture_each_iteration() {
    assert_eq!(run("const f = []; for (let i = 0; i < 3; i++) f.push(() => i); f.map(g => g()).join()"), "0,1,2");
}

#[test]
fn regular_expressions() {
    let s = r"const m = /(?<y>\d{4})-(?<m>\d\d)(?=T)/.exec('on 2024-05T'); [m.groups.y, m.index, 'aBc'.replace(/(?<=a)b/i, '_')].join()";
    assert_eq!(run(s), "2024,3,a_c");
}

#[test]
fn numbers_and_big_integers() {
    assert_eq!(
        run("[0.1 + 0.2, (2n ** 100n) % 1000007n, (1e21).toString(), (255).toString(16)].join()"),
        "0.30000000000000004,698635,1e+21,ff"
    );
}

#[test]
fn errors_are_reported() {
    assert!(run("null.x").starts_with("throws TypeError"));
    assert!(run("let a; let a").contains("SyntaxError"));
    assert!(run("(function f() { f() })()").starts_with("throws RangeError"));
}

#[test]
fn garbage_is_collected() {
    let s = "let k = []; for (let i = 0; i < 300000; i++) { const o = { i, s: 'v' + i }; if (i % 1000 == 0) k.push(o) } k.reduce((a, o) => a + o.i, 0) + k[7].s";
    assert_eq!(run(s), "44850000v7000");
}
