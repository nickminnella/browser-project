# Browser Project

A web browser and a JavaScript engine written in Rust. It runs with a window or
headless.

## Build and run

A recent stable Rust toolchain is needed.

```sh
cargo build --release
target/release/browser https://example.org              # opens a window
target/release/browser --dump-text page.html            # headless
target/release/browser --screenshot=out.png --full-page https://example.org
target/release/browser --eval='document.title' https://example.org
target/release/browser --help                           # all options

target/release/jsrun script.js                          # the engine alone
target/release/jsrun                                    # interactive prompt
```

It runs on Linux, Windows 10 or later, and macOS 11 or later.

- **Linux:** the window needs X11 or Wayland and `libxkbcommon` (with
  `libxkbcommon-x11` on X11), which desktop systems normally have.
- **Windows:** build with the Visual Studio build tools (C++ workload), or with
  MinGW-w64. The program is `target\release\browser.exe`. To build it on Linux:
  install `mingw-w64`, run `rustup target add x86_64-pc-windows-gnu`, then
  `cargo build --release --target x86_64-pc-windows-gnu`.
- **macOS:** build with the Xcode command line tools (`xcode-select --install`).
  Shortcuts use Command, and Command with `[` or `]` goes back and forward.

For a machine without a desktop, `cargo build --release --no-default-features`
leaves the window out.

## Layout of the code

| Path | Contents |
| --- | --- |
| `js/src/lexer.rs`, `parser.rs`, `compiler.rs` | Source text to register bytecode |
| `js/src/interp.rs`, `ops.rs` | The interpreter, with inline caches for property access |
| `js/src/gc.rs`, `alloc.rs`, `value.rs`, `object.rs` | Mark-and-sweep collector, memory allocator, 8-byte values, object shapes |
| `js/src/regexp.rs`, `builtins/` | Regular expressions and the standard library |
| `browser/src/html.rs`, `dom.rs` | HTML parser and document tree |
| `browser/src/css.rs`, `props.rs`, `style.rs` | CSS parser, selectors, cascade, animations |
| `browser/src/layout.rs`, `text.rs` | Block, inline, flex, grid, table and float layout, and fonts |
| `browser/src/paint.rs`, `raster.rs`, `svg.rs`, `canvas.rs` | Drawing, on the CPU |
| `browser/src/net.rs` | HTTP, TLS, cookies, cache, CORS, WebSocket |
| `browser/src/bind.rs`, `node.rs`, `elem.rs`, `js/` | Web APIs for scripts |
| `browser/src/page.rs`, `window.rs`, `cli.rs` | Page loading, the window, the command line |
| `browser/src/sys.rs`, `zone.rs` | What differs between systems, time zones |

Other machine's crates do the text shaping and font parsing, image and compression
codecs, TLS, big-number and Unicode tables, and the operating system's window and
clipboard. The rest is in this repository.

## Tests

```sh
cargo test --release
git clone --depth 1 https://github.com/WebAssembly/testsuite
WASM_SPEC=$PWD/testsuite cargo test --release -p js --test wasm_spec -- --nocapture
git clone --depth 1 https://github.com/tc39/test262
target/release/jsrun --test262 test262 --jobs 4 --fail failures.txt annexB built-ins harness language
```
