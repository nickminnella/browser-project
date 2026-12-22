//! Runs the browser on local pages and checks what it reports.
use std::process::Command;

fn browser(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_browser")).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim_end().to_string()
}

fn page(html: &str) -> String {
    let hex: String = html.bytes().map(|b| format!("%{b:02X}")).collect();
    format!("data:text/html;charset=utf-8,{hex}")
}

#[test]
fn web_apis() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pages/api.html");
    let out = browser(&["--eval=window.done", file]);
    assert!(out.matches("ok ").count() > 40, "{out}");
    assert!(!out.contains("FAIL") && !out.contains("THROW"), "{out}");
}

#[test]
fn layout() {
    let html = "<!doctype html><style>body{margin:0}.f{display:flex;width:300px;gap:10px}.f>*{flex:1}
        .g{display:grid;grid-template-columns:100px 1fr;width:300px}</style>
        <div class=f><i>a</i><i>b</i></div><div class=g><p>x<p id=q>y</div>";
    let js =
        "--eval=[document.querySelector('.f i+i').getBoundingClientRect().x, q.getBoundingClientRect().width].join()";
    assert_eq!(browser(&[js, &page(html)]), "155,200");
}

#[test]
fn scripts_change_the_page() {
    let html = "<title>t</title><p id=p>old</p><script>setTimeout(() => { p.textContent = 'new'; document.title = 'done' }, 20)</script>";
    assert_eq!(browser(&["--dump-text", &page(html)]), "new");
    assert_eq!(browser(&["--title", &page(html)]), "done");
}

#[test]
fn screenshot() {
    let file = std::env::temp_dir().join(format!("browser-test-{}.png", std::process::id()));
    let html = "<body style='margin:0;background:#0000ff'>";
    browser(&[&format!("--screenshot={}", file.display()), "--window-size=40,30", &page(html)]);
    let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&file).unwrap())).read_info().unwrap();
    let mut px = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut px).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert_eq!((info.width, info.height), (40, 30));
    assert_eq!(&px[..3], &[0, 0, 255]);
}

#[test]
fn text_may_start_with_a_wide_character_after_a_script() {
    let html = "<p><script></script>\u{a0}x<b>y</b></p>";
    assert_eq!(browser(&["--eval=document.querySelector('p').lastChild.textContent", &page(html)]), "y");
}

#[test]
fn delayed_refresh_is_followed() {
    let next = page("<title>next</title>");
    let html = format!("<title>first</title><meta http-equiv=refresh content=\"2;url={next}\">");
    assert_eq!(browser(&["--wait=3000", "--title", &page(&html)]), "next");
}
