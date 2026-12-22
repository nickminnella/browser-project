//! Sound output: mixes everything that plays and hands it to the sound server
//! of the desktop, or to WASAPI on Windows and CoreAudio on macOS. Without one, sound is thrown away at the speed it would play,
//! so that clocks keep running.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Everything is mixed with this many frames of two samples per second.
pub const RATE: u32 = 48_000;

/// Something that makes sound.
pub trait Sound: Send + Sync {
    /// Adds the next samples, left and right in turn. False if it is silent.
    fn mix(&self, out: &mut [f32]) -> bool;
}
/// The sound of one tab.
#[derive(Default)]
pub struct Room {
    pub muted: AtomicBool,
    /// Milliseconds since the start of the program when it was last heard.
    heard: AtomicU64,
}
impl Room {
    /// Whether the tab made sound a moment ago.
    pub fn audible(&self) -> bool {
        let t = self.heard.load(Relaxed);
        t != 0 && now() < t + 600
    }
}
fn now() -> u64 {
    static T: OnceLock<Instant> = OnceLock::new();
    T.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}
type Entry = (Arc<Room>, Arc<dyn Sound>);
#[derive(Default)]
struct Mixer {
    all: Vec<Entry>,
    running: bool,
}
static MIX: Mutex<Mixer> = Mutex::new(Mixer { all: Vec::new(), running: false });
/// Set once a sound server has answered.
static REAL: AtomicBool = AtomicBool::new(false);

/// How long samples take from the mixer to the speaker, in seconds.
pub fn delay() -> f64 {
    if REAL.load(Relaxed) {
        0.045
    } else {
        0.0
    }
}
pub fn add(room: &Arc<Room>, s: Arc<dyn Sound>) {
    let mut m = MIX.lock().unwrap();
    m.all.retain(|x| !std::ptr::addr_eq(Arc::as_ptr(&x.1), Arc::as_ptr(&s)));
    m.all.push((room.clone(), s));
    if !m.running {
        m.running = true;
        let r = std::thread::Builder::new().name("sound".into()).stack_size(256 << 10).spawn(run);
        m.running = r.is_ok();
    }
}
pub fn remove(s: &Arc<dyn Sound>) {
    let gone: Vec<Entry> = {
        let mut m = MIX.lock().unwrap();
        let (a, b) =
            std::mem::take(&mut m.all).into_iter().partition(|x| std::ptr::addr_eq(Arc::as_ptr(&x.1), Arc::as_ptr(s)));
        m.all = b;
        a
    };
    drop(gone);
}
/// Fills `out` and tells whether anybody is still there.
fn mix(out: &mut [f32], one: &mut Vec<f32>) -> bool {
    out.fill(0.0);
    let l: Vec<Entry> = MIX.lock().unwrap().all.clone();
    for (room, s) in &l {
        one.clear();
        one.resize(out.len(), 0.0);
        if s.mix(one) {
            if one.iter().any(|v| v.abs() > 1e-4) {
                room.heard.store(now(), Relaxed);
            }
            if !room.muted.load(Relaxed) {
                out.iter_mut().zip(one.iter()).for_each(|(a, b)| *a += b);
            }
        }
    }
    out.iter_mut().for_each(|v| *v = v.clamp(-1.0, 1.0));
    !l.is_empty()
}
fn run() {
    loop {
        if output().is_none() {
            REAL.store(false, Relaxed);
            // No server, or it went away.
            silent();
        }
        let mut m = MIX.lock().unwrap();
        if m.all.is_empty() {
            m.running = false;
            return;
        }
    }
}
/// How long the output stays open without anything to play.
const REST: Duration = Duration::from_millis(1500);
fn silent() {
    let (mut b, mut one) = (vec![0.0; 960], vec![]);
    let (t0, mut done) = (Instant::now(), 0u64);
    let mut last = Instant::now();
    while last.elapsed() < REST {
        // Look for a server again from time to time.
        if t0.elapsed() > Duration::from_secs(10) {
            return;
        }
        let want = (t0.elapsed().as_secs_f64() * RATE as f64) as u64 + 480;
        while done < want {
            if mix(&mut b, &mut one) {
                last = Instant::now();
            }
            done += 480;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn output() -> Option<()> {
    None
}
/// Plays through the default device, at the rate that it runs at.
#[cfg(any(target_os = "macos", windows))]
fn output() -> Option<()> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let dev = cpal::default_host().default_output_device()?;
    let conf = dev.default_output_config().ok()?;
    if conf.sample_format() != cpal::SampleFormat::F32 {
        return None;
    }
    let conf = conf.config();
    let chans = conf.channels as usize;
    let mut fit = Resampler::to(RATE as f64, conf.sample_rate as f64);
    let (mut b, mut one, mut out, mut at) = (vec![0.0; 960], vec![], vec![], 0);
    // When something was there to play, and whether the device is gone.
    let (last, bad) = (Arc::new(AtomicU64::new(now())), Arc::new(AtomicBool::new(false)));
    let (last2, bad2) = (last.clone(), bad.clone());
    let fill = move |o: &mut [f32], _: &_| {
        for f in o.chunks_mut(chans) {
            while at + 2 > out.len() {
                out.clear();
                at = 0;
                if mix(&mut b, &mut one) {
                    last2.store(now(), Relaxed);
                }
                fit.run(b.chunks_exact(2).map(|s| [s[0], s[1]]), &mut out);
            }
            let (l, r) = (out[at], out[at + 1]);
            at += 2;
            f.fill(0.0);
            if let [a, b, ..] = f {
                (*a, *b) = (l, r);
            } else {
                f[0] = (l + r) / 2.0;
            }
        }
    };
    let lost = move |e: cpal::Error| {
        // After these the stream goes on; everything else needs a new start.
        use cpal::ErrorKind::*;
        if !matches!(e.kind(), Xrun | DeviceChanged | RealtimeDenied) {
            bad2.store(true, Relaxed)
        }
    };
    let s = dev.build_output_stream(conf, fill, lost, Some(Duration::from_secs(4))).ok()?;
    s.play().ok()?;
    REAL.store(true, Relaxed);
    while !bad.load(Relaxed) {
        if now() > last.load(Relaxed) + REST.as_millis() as u64 {
            return Some(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}
/// Plays through PulseAudio or PipeWire, which speaks the same language.
#[cfg(target_os = "linux")]
fn output() -> Option<()> {
    use pulseaudio::protocol as p;
    use std::os::unix::net::UnixStream;
    let sock = UnixStream::connect(pulseaudio::socket_path_from_env()?).ok()?;
    sock.set_read_timeout(Some(Duration::from_secs(4))).ok()?;
    let mut sock = std::io::BufReader::new(sock);
    let cookie = pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    let auth = p::AuthParams { version: p::MAX_VERSION, supports_shm: false, supports_memfd: false, cookie };
    p::write_command_message(sock.get_mut(), 0, &p::Command::Auth(auth), p::MAX_VERSION).ok()?;
    let (_, r) = p::read_reply_message::<p::AuthReply>(&mut sock, p::MAX_VERSION).ok()?;
    let v = r.version.min(p::MAX_VERSION);
    let mut props = p::Props::new();
    props.set(p::Prop::ApplicationName, c"Browser".to_owned());
    p::write_command_message(sock.get_mut(), 1, &p::Command::SetClientName(props), v).ok()?;
    p::read_reply_message::<p::SetClientNameReply>(&mut sock, v).ok()?;
    let bytes = |ms: u32| RATE / 1000 * ms * 8;
    let params = p::PlaybackStreamParams {
        sample_spec: p::SampleSpec { format: p::SampleFormat::Float32Le, channels: 2, sample_rate: RATE },
        channel_map: p::ChannelMap::stereo(),
        cvolume: Some(p::ChannelVolume::norm(2)),
        sink_name: Some(p::DEFAULT_SINK.to_owned()),
        buffer_attr: p::stream::BufferAttr { target_length: bytes(60), ..Default::default() },
        flags: p::stream::StreamFlags { adjust_latency: true, ..Default::default() },
        ..Default::default()
    };
    p::write_command_message(sock.get_mut(), 2, &p::Command::CreatePlaybackStream(params), v).ok()?;
    let (_, info) = p::read_reply_message::<p::CreatePlaybackStreamReply>(&mut sock, v).ok()?;
    REAL.store(true, Relaxed);
    let (mut b, mut one, mut raw) = (vec![], vec![], vec![]);
    let mut last = Instant::now();
    let mut feed = |sock: &mut UnixStream, n: usize| -> Option<bool> {
        b.resize(n / 8 * 2, 0.0f32);
        let any = mix(&mut b, &mut one);
        raw.clear();
        raw.extend(b.iter().flat_map(|v| v.to_le_bytes()));
        p::write_memblock(sock, info.channel, &raw, 0).ok()?;
        Some(any)
    };
    feed(sock.get_mut(), info.requested_bytes as usize)?;
    while last.elapsed() < REST {
        if let (_, p::Command::Request(r)) = p::read_command_message(&mut sock, v).ok()? {
            if r.channel == info.channel && feed(sock.get_mut(), r.length as usize)? {
                last = Instant::now();
            }
        }
    }
    Some(())
}

/// A queue of samples from a decoder, already at the rate of the mixer.
pub struct Voice {
    q: Mutex<VecDeque<f32>>,
    pub on: AtomicBool,
    /// Web Audio takes the sound instead of the mixer.
    pub taken: AtomicBool,
    /// Frames that were taken out of the queue.
    played: AtomicU64,
    volume: AtomicU32,
}
impl Voice {
    pub fn new() -> Arc<Voice> {
        Arc::new(Voice {
            q: Mutex::default(),
            on: AtomicBool::new(false),
            taken: AtomicBool::new(false),
            played: AtomicU64::new(0),
            volume: AtomicU32::new(1f32.to_bits()),
        })
    }
    pub fn push(&self, s: &[f32]) {
        self.q.lock().unwrap().extend(s);
    }
    pub fn clear(&self) {
        *self.q.lock().unwrap() = VecDeque::new();
    }
    /// Seconds of sound that wait to be played.
    pub fn ahead(&self) -> f64 {
        self.q.lock().unwrap().len() as f64 / 2.0 / RATE as f64
    }
    /// Seconds of sound that were played since the start.
    pub fn played(&self) -> f64 {
        self.played.load(Relaxed) as f64 / RATE as f64
    }
    pub fn set_volume(&self, v: f32) {
        self.volume.store(v.to_bits(), Relaxed);
    }
}
/// A voice as the mixer sees it.
pub struct Direct(pub Arc<Voice>);
impl Sound for Direct {
    fn mix(&self, out: &mut [f32]) -> bool {
        !self.0.taken.load(Relaxed) && self.0.mix(out)
    }
}
impl Sound for Voice {
    fn mix(&self, out: &mut [f32]) -> bool {
        if !self.on.load(Relaxed) {
            return false;
        }
        let v = f32::from_bits(self.volume.load(Relaxed));
        let mut q = self.q.lock().unwrap();
        let n = q.len().min(out.len());
        for (o, s) in out.iter_mut().zip(q.drain(..n)) {
            *o = s * v;
        }
        self.played.fetch_add(n as u64 / 2, Relaxed);
        true
    }
}

/// Changes the number of samples per second with a windowed sinc filter.
pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    at: f64,
    /// Last samples of both channels.
    hist: Vec<[f32; 2]>,
    table: Arc<[[f32; TAPS]]>,
}
const TAPS: usize = 16;
const PHASES: usize = 256;
impl Resampler {
    pub fn new(from: f64) -> Resampler {
        Self::to(from, RATE as f64)
    }
    pub fn to(from: f64, to: f64) -> Resampler {
        let step = from / to;
        // Frequencies that the output cannot hold are removed.
        let cut = (1.0 / step).min(1.0) * 0.97;
        let table = (0..=PHASES)
            .map(|p| {
                let f = p as f64 / PHASES as f64;
                let mut t = [0f32; TAPS];
                for (i, v) in t.iter_mut().enumerate() {
                    let x = i as f64 - (TAPS / 2 - 1) as f64 - f;
                    let s = if x.abs() < 1e-9 {
                        cut
                    } else {
                        (std::f64::consts::PI * x * cut).sin() / (std::f64::consts::PI * x)
                    };
                    let w = (std::f64::consts::PI * x / TAPS as f64).cos();
                    *v = (s * w * w) as f32;
                }
                let sum: f32 = t.iter().sum();
                t.map(|v| v / sum)
            })
            .collect();
        Resampler { step, at: 0.0, hist: vec![[0.0; 2]; TAPS / 2 - 1], table }
    }
    /// Converts frames and appends them to `out`.
    pub fn run(&mut self, input: impl Iterator<Item = [f32; 2]>, out: &mut Vec<f32>) {
        if self.step == 1.0 {
            out.extend(input.flatten());
            return;
        }
        self.hist.extend(input);
        loop {
            let i = self.at as usize;
            if i + TAPS > self.hist.len() {
                self.hist.drain(..i.min(self.hist.len()));
                self.at -= i as f64;
                return;
            }
            let t = &self.table[((self.at - i as f64) * PHASES as f64).round() as usize];
            let mut s = [0f32; 2];
            for (h, t) in self.hist[i..i + TAPS].iter().zip(t) {
                s[0] += h[0] * t;
                s[1] += h[1] * t;
            }
            out.extend(s);
            self.at += self.step;
        }
    }
}
