//! What differs between Linux, macOS and Windows outside the window.
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// Folders that hold the installed fonts.
pub fn font_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = vec![];
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map_or("C:\\Windows".into(), PathBuf::from);
        v.push(root.join("Fonts"));
        // Fonts installed for one user only.
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            v.push(Path::new(&l).join("Microsoft\\Windows\\Fonts"));
        }
        return v;
    }
    let all: &[&str] = if cfg!(target_os = "macos") {
        &["/System/Library/Fonts", "/Library/Fonts"]
    } else {
        &["/usr/share/fonts", "/usr/local/share/fonts"]
    };
    v.extend(all.iter().map(PathBuf::from));
    if let Some(h) = home() {
        let own: &[&str] =
            if cfg!(target_os = "macos") { &["Library/Fonts"] } else { &[".fonts", ".local/share/fonts"] };
        v.extend(own.iter().map(|d| h.join(d)));
    }
    v
}

pub fn home() -> Option<PathBuf> {
    // Unix-like shells on Windows set HOME to paths that Windows cannot open.
    let k = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(k).filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// Makes a name safe to create: Windows ignores dots and spaces at the end and
/// keeps some names, with any extension, for devices.
pub fn file_name(n: &str) -> String {
    if !cfg!(windows) {
        return n.into();
    }
    let n = n.trim_end_matches(['.', ' ']);
    let stem = n.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let port = |p: &str| {
        stem.strip_prefix(p).is_some_and(|d| {
            let mut c = d.chars();
            matches!(c.next(), Some('0'..='9' | '¹' | '²' | '³')) && c.next().is_none()
        })
    };
    if matches!(&stem[..], "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || port("COM") || port("LPT") {
        return format!("_{n}");
    }
    n.into()
}

/// The path part of a file: address, before escaping, for an absolute path.
pub fn path_to_url(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) {
        windows_to_url(&s)
    } else {
        s.into_owned()
    }
}
/// The file that a file: address with this host and unescaped path names.
pub fn url_to_path(host: &str, path: &str) -> PathBuf {
    if cfg!(windows) {
        url_to_windows(host, path).into()
    } else {
        path.into()
    }
}
fn windows_to_url(s: &str) -> String {
    let s = match s.strip_prefix(r"\\?\UNC\") {
        Some(r) => format!(r"\\{r}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(s).into(),
    }
    .replace('\\', "/");
    match s.strip_prefix("//") {
        Some(r) => r.into(),
        None => format!("/{}", s.trim_start_matches('/')),
    }
}
fn url_to_windows(host: &str, path: &str) -> String {
    let p = path.replace('/', "\\");
    if !host.is_empty() {
        return format!(r"\\{host}{p}");
    }
    let q = p.trim_start_matches('\\');
    let b = q.as_bytes();
    if b.len() < 2 || !b[0].is_ascii_alphabetic() || !matches!(b[1], b':' | b'|') {
        return p;
    }
    // "C:" alone would mean the current folder of that drive.
    let rest = &q[2..];
    format!("{}:{}{rest}", &q[..1], if rest.starts_with('\\') { "" } else { "\\" })
}
/// The key to act on in a text field, and whether it covers a whole word. On
/// macOS, Option moves by words and Command to the ends of the line.
pub fn edit_key<'a>(key: &'a str, ctrl: bool, alt: bool, cmd: bool) -> (&'a str, bool) {
    if cfg!(target_os = "macos") {
        mac_edit_key(key, ctrl, alt, cmd)
    } else {
        (key, ctrl || cmd)
    }
}
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_edit_key(key: &str, ctrl: bool, alt: bool, cmd: bool) -> (&str, bool) {
    match key {
        "ArrowLeft" if cmd => ("Home", false),
        "ArrowRight" if cmd => ("End", false),
        "ArrowLeft" | "ArrowRight" | "Backspace" | "Delete" if alt => (key, true),
        _ => (key, ctrl || cmd),
    }
}
/// Whether the text is a full Windows path, such as C:\a or \\server\a.
pub fn is_windows_path(s: &str) -> bool {
    let b = s.as_bytes();
    s.starts_with(r"\\") || b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

/// Peak and current resident memory in kilobytes.
#[cfg(target_os = "linux")]
pub fn memory() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let g = |k: &str| {
        s.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()).unwrap_or(0)
    };
    (g("VmHWM:"), g("VmRSS:"))
}
#[cfg(target_os = "macos")]
pub fn memory() -> (u64, u64) {
    unsafe {
        let mut r: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut r);
        let mut t: libc::proc_taskinfo = std::mem::zeroed();
        let n = std::mem::size_of_val(&t) as i32;
        libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, std::ptr::addr_of_mut!(t).cast(), n);
        (r.ru_maxrss as u64 / 1024, t.pti_resident_size / 1024)
    }
}
#[cfg(windows)]
pub fn memory() -> (u64, u64) {
    use windows_sys::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};
    unsafe {
        let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let n = std::mem::size_of_val(&m) as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, n);
        (m.PeakWorkingSetSize as u64 / 1024, m.WorkingSetSize as u64 / 1024)
    }
}
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn memory() -> (u64, u64) {
    (0, 0)
}

/// Creates a file that disappears with its last user.
pub fn scratch(p: &Path) -> io::Result<File> {
    let mut o = File::options();
    o.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*};
        o.access_mode(GENERIC_READ | GENERIC_WRITE | DELETE);
        o.custom_flags(FILE_FLAG_DELETE_ON_CLOSE).attributes(FILE_ATTRIBUTE_TEMPORARY);
        o.open(p)
    }
    #[cfg(not(windows))]
    {
        let f = o.open(p)?;
        let _ = std::fs::remove_file(p);
        Ok(f)
    }
}
pub fn read_at(f: &File, b: &mut [u8], at: u64) -> io::Result<usize> {
    #[cfg(windows)]
    return std::os::windows::fs::FileExt::seek_read(f, b, at);
    #[cfg(not(windows))]
    return std::os::unix::fs::FileExt::read_at(f, b, at);
}
/// Writes all of `b`.
pub fn write_at(f: &File, b: &[u8], at: u64) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut n = 0;
        while n < b.len() {
            match std::os::windows::fs::FileExt::seek_write(f, &b[n..], at + n as u64)? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                k => n += k,
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    return std::os::unix::fs::FileExt::write_all_at(f, b, at);
}

/// Closes the console window that Windows opens for a program started from the
/// desktop. A console that a shell shares with the program stays.
pub fn hide_console() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::*;
        let mut p = [0; 2];
        if GetConsoleProcessList(p.as_mut_ptr(), 2) == 1 {
            FreeConsole();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_paths() {
        assert_eq!(windows_to_url(r"\\?\C:\a b\c.html"), "/C:/a b/c.html");
        assert_eq!(windows_to_url(r"\\?\UNC\srv\share\c.html"), "srv/share/c.html");
        assert_eq!(url_to_windows("", "/C:/a b/c.html"), r"C:\a b\c.html");
        assert_eq!(url_to_windows("", "/C:"), r"C:\");
        assert_eq!(url_to_windows("", "/c|/x"), r"c:\x");
        assert_eq!(url_to_windows("srv", "/share/c.html"), r"\\srv\share\c.html");
        assert!(is_windows_path(r"C:\x") && is_windows_path("c:/x") && !is_windows_path("c:x"));
    }
    #[test]
    #[cfg(windows)]
    fn device_names() {
        assert_eq!(file_name("nul.txt"), "_nul.txt");
        assert_eq!(file_name("com1"), "_com1");
        assert_eq!(file_name("common. "), "common");
    }
    #[test]
    fn mac_keys() {
        assert_eq!(mac_edit_key("ArrowLeft", false, false, true), ("Home", false));
        assert_eq!(mac_edit_key("ArrowRight", false, true, false), ("ArrowRight", true));
        assert_eq!(mac_edit_key("Backspace", false, true, false), ("Backspace", true));
        assert_eq!(mac_edit_key("a", false, false, true), ("a", true));
        assert_eq!(mac_edit_key("@", false, true, false), ("@", false));
    }
    #[test]
    fn scratch_files_disappear() {
        let p = std::env::temp_dir().join(format!("browser-scratch-{}", std::process::id()));
        let f = scratch(&p).unwrap();
        write_at(&f, b"hello", 3).unwrap();
        let mut b = [0; 4];
        assert_eq!((read_at(&f, &mut b, 5).unwrap(), &b[..3]), (3, &b"llo"[..]));
        drop(f);
        assert!(!p.exists());
    }
    #[test]
    fn memory_is_reported() {
        let (peak, now) = memory();
        assert!(now > 500 && peak >= now / 2, "{peak} {now}");
    }
}
