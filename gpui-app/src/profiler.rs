//! A profiler that is started and stopped while the editor runs (a host's hotkey), for finding what makes one gesture slow.
//!
//! Stopped, every hook is one relaxed load of `ACTIVE`: no clock is read, nothing is allocated and no lock is taken.
//! Running, spans, counters and frames go into bounded rings, where the newest push out the oldest.
//! `stop` hands them over as a `CaptureReport`, which writes itself as Markdown and as a Chrome trace (Perfetto, `chrome://tracing`).
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    fmt::Write,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);

/// Most spans and counters kept (about 25 MB).
pub const MAX_EVENTS: usize = 200_000;
/// Most frames kept: 4 minutes at 120 Hz.
const MAX_FRAMES: usize = 30_000;
/// Work that begins within this long of the last work or picture goes on from it. After a longer pause the window was idle,
/// and the wait is not charged to the next frame.
const JOIN_NS: u64 = 20_000_000;
const MAX_ARGS: usize = 3;

type Arg = (&'static str, f64);

/// Whether a capture is running.
#[inline(always)]
pub fn active() -> bool {
    ACTIVE.load(Relaxed)
}

fn capture() -> MutexGuard<'static, Option<Capture>> {
    CAPTURE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A small number for this thread, from 1.
fn thread_number() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    thread_local! { static MINE: Cell<u32> = const { Cell::new(0) }; }
    MINE.with(|m| {
        if m.get() == 0 {
            m.set(NEXT.fetch_add(1, Relaxed));
        }
        m.get()
    })
}

/// Begin a capture. The calling thread is taken to be the one that draws. False when one is running.
pub fn start() -> bool {
    let mut slot = capture();
    if slot.is_some() {
        return false;
    }
    *slot = Some(Capture::new(Instant::now(), thread_number()));
    ACTIVE.store(true, Relaxed);
    true
}

/// End the capture and hand over what it holds. None when there was none.
pub fn stop() -> Option<CaptureReport> {
    let mut slot = capture();
    ACTIVE.store(false, Relaxed);
    let c = slot.take()?;
    let end = c.at(Instant::now());
    Some(c.finish(end))
}

/// How long the capture has been running.
pub fn elapsed() -> Option<Duration> {
    if !active() {
        return None;
    }
    capture().as_ref().map(|c| c.base.elapsed())
}

/// Time a region: from here until the guard is dropped.
#[inline(always)]
#[must_use = "the span ends when the guard is dropped"]
pub fn scope(cat: &'static str, name: &'static str) -> ScopeGuard {
    ScopeGuard(if active() { Some(OpenSpan::new(cat, name)) } else { None })
}

/// A region that is being timed. Empty when no capture ran at its start.
pub struct ScopeGuard(Option<OpenSpan>);

struct OpenSpan {
    cat: &'static str,
    name: &'static str,
    start: Instant,
    args: [Arg; MAX_ARGS],
}

impl OpenSpan {
    #[cold]
    fn new(cat: &'static str, name: &'static str) -> Self {
        Self { cat, name, start: Instant::now(), args: [("", 0.); MAX_ARGS] }
    }
}

impl ScopeGuard {
    /// Attach a number (`verts`, `items`...). Past the third they are left out.
    #[inline]
    pub fn arg(&mut self, key: &'static str, value: usize) {
        if let Some(open) = &mut self.0
            && let Some(free) = open.args.iter_mut().find(|a| a.0.is_empty())
        {
            *free = (key, value as f64);
        }
    }
}

impl Drop for ScopeGuard {
    #[inline]
    fn drop(&mut self) {
        if let Some(open) = self.0.take() {
            record(open.cat, open.name, open.start, Instant::now(), open.args);
        }
    }
}

/// A region whose ends the caller has measured.
#[inline]
pub fn span(cat: &'static str, name: &'static str, start: Instant, end: Instant) {
    if active() {
        record(cat, name, start, end, [("", 0.); MAX_ARGS]);
    }
}

fn record(cat: &'static str, name: &'static str, start: Instant, end: Instant, args: [Arg; MAX_ARGS]) {
    let tid = thread_number();
    if let Some(c) = capture().as_mut() {
        // One begun before this capture belongs to none.
        let Some(from) = start.checked_duration_since(c.base) else { return };
        let from = from.as_nanos() as u64;
        c.name_thread(tid);
        c.push(Event { ts: from, dur: c.at(end).saturating_sub(from), tid, cat, name, args, counter: false });
    }
}

/// A value at this moment, such as memory in use.
#[inline]
pub fn counter(cat: &'static str, name: &'static str, value: f64) {
    if active() {
        let tid = thread_number();
        if let Some(c) = capture().as_mut() {
            let ts = c.at(Instant::now());
            c.push(Event { ts, dur: 0, tid, cat, name, args: [("value", value), ("", 0.), ("", 0.)], counter: true });
        }
    }
}

/// A host begins to draw the window that the canvas is in. Its `end_frame` then ends the frame, with the canvas in it.
#[inline]
pub fn begin_frame() {
    if active()
        && let Some(c) = capture().as_mut()
    {
        c.open = Some(c.at(Instant::now()));
        c.canvas = None;
    }
}

/// The host's picture was presented. `tick`: it may have been drawn only to show that a capture runs. When nothing else
/// led up to it, such a frame is left out of the statistics.
#[inline]
pub fn end_frame(tick: bool) {
    if active()
        && let Some(c) = capture().as_mut()
    {
        let now = c.at(Instant::now());
        if let Some(from) = c.open.take() {
            let canvas = c.canvas.take();
            c.frame(from, now, canvas, 0, tick);
        }
    }
}

/// What a canvas drew in the picture that was just presented. Without a host's `begin_frame` it is a frame by itself.
/// `dt_us`: the time of that frame, or 0 to take it from what was recorded.
#[inline]
pub fn record_frame_stats(draws: u64, verts: u64, items: u64, selected: u64, dt_us: u64, paint_us: u64, present_us: u64) {
    if active()
        && let Some(c) = capture().as_mut()
    {
        let canvas = Canvas { draws, verts, items, selected, paint_us, present_us };
        if c.open.is_some() {
            c.canvas = Some(canvas);
        } else {
            let now = c.at(Instant::now());
            c.frame(now.saturating_sub((paint_us + present_us) * 1000), now, Some(canvas), dt_us * 1000, false);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Event {
    ts: u64,
    dur: u64,
    tid: u32,
    cat: &'static str,
    name: &'static str,
    args: [Arg; MAX_ARGS],
    counter: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Canvas {
    draws: u64,
    verts: u64,
    items: u64,
    selected: u64,
    paint_us: u64,
    present_us: u64,
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    end: u64,
    dt: u64,
    canvas: Option<Canvas>,
    idle: bool,
}

/// What is being recorded. Times are nanoseconds from `base`.
struct Capture {
    base: Instant,
    main: u32,
    threads: HashMap<u32, String>,
    events: VecDeque<Event>,
    dropped: u64,
    frames: VecDeque<Frame>,
    /// When the picture on show was presented.
    shown: Option<u64>,
    /// The drawing thread's work without a pause in it, up to now.
    burst: Option<(u64, u64)>,
    open: Option<u64>,
    canvas: Option<Canvas>,
}

impl Capture {
    fn new(base: Instant, main: u32) -> Self {
        Self {
            base,
            main,
            threads: HashMap::from([(main, "main".to_owned())]),
            // All at once: growing it later would be a stall of its own.
            events: VecDeque::with_capacity(MAX_EVENTS),
            dropped: 0,
            frames: VecDeque::new(),
            shown: None,
            burst: None,
            open: None,
            canvas: None,
        }
    }
    fn at(&self, t: Instant) -> u64 {
        t.saturating_duration_since(self.base).as_nanos() as u64
    }
    fn name_thread(&mut self, tid: u32) {
        self.threads
            .entry(tid)
            .or_insert_with(|| std::thread::current().name().map_or_else(|| format!("thread {tid}"), str::to_owned));
    }
    fn push(&mut self, e: Event) {
        if self.events.len() >= MAX_EVENTS {
            self.events.pop_front();
            self.dropped += 1;
        }
        if e.tid == self.main && !e.counter {
            self.worked(e.ts, e.ts + e.dur);
        }
        self.events.push_back(e);
    }
    fn worked(&mut self, from: u64, to: u64) {
        self.burst = Some(match self.burst {
            Some((a, b)) if from <= b + JOIN_NS && to + JOIN_NS >= a => (a.min(from), b.max(to)),
            _ => (from, to),
        });
    }
    /// A picture drawn in `from..end`. It took from the last one to this, or from when the work for it began after a pause.
    fn frame(&mut self, from: u64, end: u64, canvas: Option<Canvas>, dt: u64, tick: bool) {
        self.worked(from, end);
        let began = self.burst.map_or(from, |b| b.0);
        let dt = if dt > 0 { dt } else { end - began.max(self.shown.unwrap_or(0)).min(end) };
        if self.frames.len() >= MAX_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(Frame { end, dt, canvas, idle: tick && began >= from });
        self.shown = Some(end);
        self.burst = Some((end, end));
    }
    fn finish(self, end: u64) -> CaptureReport {
        CaptureReport {
            duration: end,
            main: self.main,
            threads: self.threads,
            events: self.events.into(),
            dropped: self.dropped,
            frames: self.frames.into(),
        }
    }
}

/// A finished capture.
pub struct CaptureReport {
    duration: u64,
    main: u32,
    threads: HashMap<u32, String>,
    events: Vec<Event>,
    dropped: u64,
    frames: Vec<Frame>,
}

/// Values in milliseconds. Percentiles are nearest-rank: each is a value that happened.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Times {
    pub n: usize,
    pub sum: f64,
    pub avg: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

impl Times {
    fn of(mut v: Vec<f64>) -> Self {
        let n = v.len();
        if n == 0 {
            return Self::default();
        }
        v.sort_by(f64::total_cmp);
        let rank = |q: f64| v[((q * n as f64).ceil() as usize).clamp(1, n) - 1];
        let sum: f64 = v.iter().sum();
        Self { n, sum, avg: sum / n as f64, p50: rank(0.5), p95: rank(0.95), p99: rank(0.99), max: v[n - 1] }
    }
}

/// All the spans of one name.
#[derive(Clone, Debug)]
pub struct Hotspot {
    pub cat: &'static str,
    pub name: &'static str,
    /// Time in it and in what it called, in ms. One inside another of the same name is not counted twice.
    pub total: f64,
    /// Time in it and in no span inside it.
    pub own: f64,
    pub each: Times,
}

/// The stack sample taken beside a capture, as the Markdown tells of it.
pub enum StackSample {
    /// None on this system, or it did not start.
    None,
    /// Still being written to the file of this name.
    Pending(String),
    /// The file, and its heaviest leaf functions with their sample counts (`heaviest_leaves`).
    Ready(String, Vec<(String, u64)>),
}

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}
fn whole(v: f64) -> String {
    let digits = format!("{v:.0}");
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl CaptureReport {
    /// For each span, its own time and whether it is inside another of the same name.
    fn nesting(&self) -> Vec<(u64, bool)> {
        let mut order: Vec<usize> = (0..self.events.len()).filter(|&i| !self.events[i].counter).collect();
        order.sort_by_key(|&i| {
            let e = &self.events[i];
            // Of two with the same ends the one recorded last is the outer one.
            (e.tid, e.ts, std::cmp::Reverse(e.dur), std::cmp::Reverse(i))
        });
        let mut out: Vec<(u64, bool)> = self.events.iter().map(|e| (e.dur, false)).collect();
        let mut open: Vec<usize> = Vec::new();
        for i in order {
            let e = &self.events[i];
            while open.last().is_some_and(|&p| {
                let p = &self.events[p];
                p.tid != e.tid || p.ts + p.dur < e.ts + e.dur || p.ts + p.dur <= e.ts
            }) {
                open.pop();
            }
            if let Some(&p) = open.last() {
                out[p].0 = out[p].0.saturating_sub(e.dur);
            }
            out[i].1 = open.iter().any(|&p| (self.events[p].cat, self.events[p].name) == (e.cat, e.name));
            open.push(i);
        }
        out
    }

    /// Where the time went, the longest total first.
    pub fn hotspots(&self) -> Vec<Hotspot> {
        let mut by: HashMap<(&str, &str), (Hotspot, Vec<f64>)> = HashMap::new();
        for (e, (own, inner)) in self.events.iter().zip(self.nesting()).filter(|(e, _)| !e.counter) {
            let (spot, each) = by
                .entry((e.cat, e.name))
                .or_insert_with(|| (Hotspot { cat: e.cat, name: e.name, total: 0., own: 0., each: Times::default() }, vec![]));
            spot.own += ms(own);
            if !inner {
                spot.total += ms(e.dur);
            }
            each.push(ms(e.dur));
        }
        let mut all: Vec<Hotspot> = by.into_values().map(|(spot, each)| Hotspot { each: Times::of(each), ..spot }).collect();
        all.sort_by(|a, b| b.total.total_cmp(&a.total).then(a.name.cmp(b.name)));
        all
    }

    /// Frame times in ms, without the frames that only drew the recording mark.
    pub fn frame_times(&self) -> Times {
        Times::of(self.busy_frames().map(|f| ms(f.dt)).collect())
    }
    fn busy_frames(&self) -> impl Iterator<Item = &Frame> {
        self.frames.iter().filter(|f| !f.idle)
    }
    pub fn duration(&self) -> Duration {
        Duration::from_nanos(self.duration)
    }

    /// The longest spans of the drawing thread during a frame: name and ms within it.
    fn during(&self, f: &Frame, nesting: &[(u64, bool)], most: usize) -> Vec<(&'static str, f64)> {
        let (from, to) = (f.end.saturating_sub(f.dt), f.end);
        let mut by: HashMap<&'static str, u64> = HashMap::new();
        for (e, (_, inner)) in self.events.iter().zip(nesting) {
            if e.counter || *inner || e.tid != self.main || e.ts >= to || e.ts + e.dur <= from {
                continue;
            }
            *by.entry(e.name).or_default() += (e.ts + e.dur).min(to) - e.ts.max(from);
        }
        let mut all: Vec<_> = by.into_iter().map(|(name, ns)| (name, ms(ns))).collect();
        all.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        all.truncate(most);
        all
    }

    /// The report to read. `trace`: the name of the Chrome trace beside it.
    pub fn markdown(&self, title: &str, trace: &str, sample: &StackSample) -> String {
        let mut o = String::new();
        let secs = self.duration as f64 / 1e9;
        let times = self.frame_times();
        let canvas: Vec<Canvas> = self.busy_frames().filter_map(|f| f.canvas).collect();
        let avg_max = |of: fn(&Canvas) -> u64| {
            let n = canvas.len().max(1) as f64;
            let max = canvas.iter().map(of).max().unwrap_or(0);
            format!("{} avg, {} max", whole(canvas.iter().map(|c| of(c) as f64).sum::<f64>() / n), whole(max as f64))
        };
        let late = |limit: f64| self.busy_frames().filter(|f| ms(f.dt) > limit).count();
        let ticks = self.frames.len() - times.n;
        let _ = writeln!(o, "# Profile {title}\n");
        let _ = writeln!(o, "- Capture: {secs:.2} s, {} frames{}", times.n, if ticks > 0 { format!(" (and {ticks} that only drew the recording mark)") } else { String::new() });
        let _ = writeln!(o, "- Frame time (ms): {:.2} avg, {:.2} p50, {:.2} p95, {:.2} p99, {:.2} max", times.avg, times.p50, times.p95, times.p99, times.max);
        let _ = writeln!(o, "- Stalls: {} over 16.7 ms, {} over 33.3 ms", late(16.7), late(33.3));
        let _ = writeln!(o, "- Canvas draws: {}", avg_max(|c| c.draws));
        let _ = writeln!(o, "- Canvas vertices: {}", avg_max(|c| c.verts));
        let _ = writeln!(o, "- Canvas items: {}, selected: {}", avg_max(|c| c.items), avg_max(|c| c.selected));
        let rss: Vec<f64> = self.events.iter().filter(|e| e.counter && e.name == "rss_mb").map(|e| e.args[0].1).collect();
        if let (Some(first), Some(last)) = (rss.first(), rss.last()) {
            let peak = rss.iter().copied().fold(0., f64::max);
            let _ = writeln!(o, "- Memory (RSS): {first:.0} MB to {last:.0} MB ({:+.1} MB), {peak:.0} MB at most", last - first);
        }
        if self.dropped > 0 {
            let _ = writeln!(o, "- **{} of the oldest events are missing**: only the last {} are kept", whole(self.dropped as f64), whole(MAX_EVENTS as f64));
        }
        let _ = writeln!(o, "- Trace: `{trace}` (open in Perfetto or `chrome://tracing`)");
        match sample {
            StackSample::None => {}
            StackSample::Pending(file) => {
                let _ = writeln!(o, "- Native stacks: `{file}` (still being written)");
            }
            StackSample::Ready(file, _) => {
                let _ = writeln!(o, "- Native stacks: `{file}`");
            }
        }
        let _ = writeln!(o, "\nA frame's time counts from the picture before it, or after a pause from the start of the work that led to it. Work in code without a span is not seen here.");

        let spots = self.hotspots();
        let _ = writeln!(o, "\n## Hotspots\n\nTotal includes the spans inside; own does not. Worker threads run side by side, so a share can pass 100%.\n");
        let _ = writeln!(o, "| Span | Category | Calls | Total ms | % of capture | Own ms | Avg ms | p95 ms | Max ms |\n|---|---|--:|--:|--:|--:|--:|--:|--:|");
        for s in &spots {
            let share = s.total / ms(self.duration).max(1e-6) * 100.;
            let _ = writeln!(o, "| {} | {} | {} | {:.2} | {share:.1} | {:.2} | {:.3} | {:.3} | {:.3} |", s.name, s.cat, s.each.n, s.total, s.own, s.each.avg, s.each.p95, s.each.max);
        }

        let _ = writeln!(o, "\n## Worst frames\n\n| At s | Frame ms | Draws | Vertices | Longest spans (ms) |\n|--:|--:|--:|--:|---|");
        let nesting = self.nesting();
        let mut worst: Vec<&Frame> = self.busy_frames().collect();
        worst.sort_by_key(|f| std::cmp::Reverse(f.dt));
        for f in worst.into_iter().take(15) {
            let spans: Vec<String> = self.during(f, &nesting, 6).into_iter().map(|(name, v)| format!("{name} {v:.1}")).collect();
            let (draws, verts) = f.canvas.map_or(("-".into(), "-".into()), |c| (whole(c.draws as f64), whole(c.verts as f64)));
            let _ = writeln!(o, "| {:.3} | {:.2} | {draws} | {verts} | {} |", f.end as f64 / 1e9, ms(f.dt), spans.join(", "));
        }

        let _ = writeln!(o, "\n## Input and edits\n\nTime in the handler, on the drawing thread.\n\n| Span | Count | p95 ms | Max ms |\n|---|--:|--:|--:|");
        const EDITS: [&str; 7] = ["doc_apply", "doc_commit", "commit", "sync", "sync_camera", "publish", "sheet_refresh"];
        for s in spots.iter().filter(|s| s.cat == "input" || EDITS.contains(&s.name)) {
            let _ = writeln!(o, "| {} | {} | {:.3} | {:.3} |", s.name, s.each.n, s.each.p95, s.each.max);
        }

        if let StackSample::Ready(file, top) = sample {
            let _ = writeln!(o, "\n## Heaviest native functions\n\nSamples with the function at the top of a stack, over all threads, without threads that wait.\n");
            if top.is_empty() {
                let _ = writeln!(o, "None could be read from `{file}`.");
            } else {
                let _ = writeln!(o, "| Samples | Function |\n|--:|---|");
                for (name, n) in top {
                    let _ = writeln!(o, "| {n} | `{}` |", name.replace('|', "\\|").replace('`', "'"));
                }
            }
        }
        o
    }

    /// The Chrome Trace Event Format: times in microseconds.
    pub fn chrome_trace(&self) -> String {
        let pid = std::process::id();
        let us = |ns: u64| ns as f64 / 1e3;
        let quoted = |s: &str| serde_json::Value::from(s).to_string();
        let number = |v: f64| if v.is_finite() { v } else { 0. };
        let mut o = String::with_capacity(160 * (self.events.len() + self.frames.len()) + 1024);
        o.push_str("{\"displayTimeUnit\":\"ms\",\"traceEvents\":[\n");
        let _ = write!(o, "{{\"ph\":\"M\",\"name\":\"thread_name\",\"pid\":{pid},\"tid\":0,\"args\":{{\"name\":\"frames\"}}}}");
        let mut threads: Vec<_> = self.threads.iter().collect();
        threads.sort();
        for (tid, name) in threads {
            let _ = write!(o, ",\n{{\"ph\":\"M\",\"name\":\"thread_name\",\"pid\":{pid},\"tid\":{tid},\"args\":{{\"name\":{}}}}}", quoted(name));
        }
        for e in &self.events {
            let _ = write!(o, ",\n{{\"ph\":\"{}\",\"ts\":{:.3}", if e.counter { "C" } else { "X" }, us(e.ts));
            if !e.counter {
                let _ = write!(o, ",\"dur\":{:.3}", us(e.dur));
            }
            let _ = write!(o, ",\"pid\":{pid},\"tid\":{},\"cat\":{},\"name\":{},\"args\":{{", e.tid, quoted(e.cat), quoted(e.name));
            for (i, (key, v)) in e.args.iter().filter(|a| !a.0.is_empty()).enumerate() {
                let _ = write!(o, "{}{}:{}", if i > 0 { "," } else { "" }, quoted(key), number(*v));
            }
            o.push_str("}}");
        }
        for f in &self.frames {
            let c = f.canvas.unwrap_or_default();
            let _ = write!(
                o,
                ",\n{{\"ph\":\"X\",\"ts\":{:.3},\"dur\":{:.3},\"pid\":{pid},\"tid\":0,\"cat\":\"frame\",\"name\":\"{}\",\"args\":{{\"frame_dt_ms\":{:.3},\"draws\":{},\"verts\":{},\"items\":{},\"selected\":{},\"paint_us\":{},\"present_us\":{}}}}}",
                us(f.end.saturating_sub(f.dt)), us(f.dt), if f.idle { "recording mark" } else { "frame" }, ms(f.dt), c.draws, c.verts, c.items, c.selected, c.paint_us, c.present_us,
            );
        }
        o.push_str("\n]}\n");
        o
    }
}

/// The functions most often at the top of a stack in what macOS's `sample` wrote. The calls in which a thread only waits are left out.
pub fn heaviest_leaves(sample: &str, most: usize) -> Vec<(String, u64)> {
    const WAITS: [&str; 14] = [
        "mach_msg", "__psynch_cvwait", "__psynch_mutexwait", "__workq_kernreturn", "__semwait_signal", "semaphore_wait", "semaphore_timedwait",
        "__ulock_wait", "__select", "kevent", "poll", "__recvfrom", "__accept", "__sigwait",
    ];
    let mut all: Vec<(String, u64)> = sample
        .lines()
        .skip_while(|l| !l.starts_with("Sort by top of stack"))
        .skip(1)
        .skip_while(|l| l.trim().is_empty())
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let (name, n) = l.trim().rsplit_once(char::is_whitespace)?;
            Some((name.split_whitespace().collect::<Vec<_>>().join(" "), n.parse().ok()?))
        })
        .filter(|(name, _)| !WAITS.iter().any(|w| name.starts_with(w)))
        .collect();
    all.sort_by_key(|x| std::cmp::Reverse(x.1));
    all.truncate(most);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    /// A capture with the drawing thread as number 1.
    fn made() -> Capture {
        Capture::new(Instant::now(), 1)
    }
    fn put(c: &mut Capture, tid: u32, cat: &'static str, name: &'static str, from: u64, to: u64) {
        c.push(Event { ts: from * MS, dur: (to - from) * MS, tid, cat, name, args: [("", 0.); MAX_ARGS], counter: false });
    }
    fn drew(draws: u64, verts: u64) -> Option<Canvas> {
        Some(Canvas { draws, verts, items: 9, selected: 2, paint_us: 1, present_us: 1 })
    }

    /// All that touches the one global capture, in one test: others that draw may run beside it and record into it.
    #[test]
    fn nothing_is_kept_until_it_starts_and_after_it_stops() {
        assert!(!active() && elapsed().is_none());
        let mut early = scope("test", "before the start");
        early.arg("items", 1);
        assert!(early.0.is_none(), "an idle guard holds nothing");
        record_frame_stats(1, 1, 1, 1, 1, 1, 1);
        counter("test", "early", 1.);
        assert!(capture().is_none() && stop().is_none());

        assert!(start() && !start(), "one at a time");
        drop(early);
        {
            let mut a = scope("test", "outer span");
            a.arg("items", 7);
            let _b = scope("test", "inner span");
        }
        std::thread::spawn(|| drop(scope("test", "other thread"))).join().unwrap();
        counter("mem", "rss_mb", 100.);
        begin_frame();
        record_frame_stats(3, 4, 5, 6, 0, 10, 20);
        end_frame(false);
        let after = scope("test", "past the end");
        let done = stop().unwrap();
        assert!(!active() && stop().is_none());
        drop(after);
        assert!(capture().is_none(), "a guard that outlives the capture starts none");

        let names: Vec<_> = done.events.iter().filter(|e| matches!(e.cat, "test" | "mem")).map(|e| e.name).collect();
        assert_eq!(names, ["inner span", "outer span", "other thread", "rss_mb"]);
        let outer = done.events.iter().find(|e| e.name == "outer span").unwrap();
        let other = done.events.iter().find(|e| e.name == "other thread").unwrap();
        assert_eq!(outer.args[0], ("items", 7.));
        assert_ne!(outer.tid, other.tid);
        assert!(done.frames.iter().any(|f| f.canvas.is_some_and(|c| (c.draws, c.verts, c.items, c.selected) == (3, 4, 5, 6))));
    }

    #[test]
    fn spans_add_up_with_and_without_what_is_inside() {
        let mut c = made();
        for i in 0..100 {
            put(&mut c, 1, "paint", "labels", i * 10, i * 10 + if i == 99 { 9 } else { 1 });
        }
        put(&mut c, 1, "edit", "sync", 1010, 1020);
        put(&mut c, 1, "edit", "sync", 1005, 1025);
        put(&mut c, 1, "input", "mouse_move", 1000, 1030);
        put(&mut c, 2, "paint", "mesh_chunk", 0, 50);
        let all = c.finish(2000 * MS).hotspots();
        let of = |name: &str| all.iter().find(|s| s.name == name).unwrap().clone();
        let labels = of("labels");
        assert_eq!((labels.each.n, labels.total, labels.each.avg, labels.each.p50, labels.each.p95, labels.each.max), (100, 108., 1.08, 1., 1., 9.));
        assert_eq!((of("mouse_move").total, of("mouse_move").own), (30., 10.));
        assert_eq!((of("sync").total, of("sync").own, of("sync").each.n), (20., 20., 2), "one in another is counted once");
        assert_eq!(all.iter().map(|s| s.name).collect::<Vec<_>>(), ["labels", "mesh_chunk", "mouse_move", "sync"]);
        assert_eq!(Times::of(vec![]), Times::default());
    }

    #[test]
    fn a_frame_is_charged_for_its_work_but_not_for_a_pause() {
        let mut c = made();
        let dt = |c: &Capture| c.frames.back().unwrap().dt / MS;
        c.frame(100 * MS, 104 * MS, None, 0, false);
        assert_eq!(dt(&c), 4, "the first");
        c.frame(109 * MS, 112 * MS, None, 0, false);
        assert_eq!(dt(&c), 8, "one after the other: from picture to picture");
        put(&mut c, 1, "input", "mouse_up", 500, 700);
        c.frame(702 * MS, 710 * MS, None, 0, false);
        assert_eq!(dt(&c), 210, "a slow handler after a pause");
        c.frame(960 * MS, 963 * MS, None, 0, true);
        assert!(c.frames.back().unwrap().idle && dt(&c) == 3, "drawn for the recording mark alone");
        put(&mut c, 1, "input", "mouse_move", 970, 975);
        c.frame(976 * MS, 980 * MS, None, 0, true);
        assert!(!c.frames.back().unwrap().idle, "the mark was due, but there was work as well");
        put(&mut c, 1, "input", "mouse_move", 1100, 1101);
        put(&mut c, 2, "paint", "mesh_chunk", 1100, 1400);
        c.frame(1390 * MS, 1400 * MS, None, 0, false);
        assert_eq!(dt(&c), 10, "neither an old event that changed nothing nor a worker's time");
        assert_eq!(c.finish(1500 * MS).frame_times().n, 5);
    }

    #[test]
    fn the_report_names_the_worst_frames_and_what_ran_in_them() {
        let mut c = made();
        for i in 0..20 {
            put(&mut c, 1, "paint", "mesh_paint", i * 8 + 1, i * 8 + 2);
            c.frame((i * 8) * MS, (i * 8 + 8) * MS, drew(10, 1000), 0, false);
        }
        put(&mut c, 1, "edit", "drag_along", 165, 360);
        put(&mut c, 1, "input", "mouse_move", 162, 365);
        put(&mut c, 2, "paint", "worker only", 165, 400);
        c.frame(366 * MS, 370 * MS, drew(1234, 5_600_000), 0, false);
        for v in [400., 512.5] {
            c.push(Event { ts: 0, dur: 0, tid: 1, cat: "mem", name: "rss_mb", args: [("value", v), ("", 0.), ("", 0.)], counter: true });
        }
        let done = c.finish(400 * MS);
        let text = done.markdown("20270101-120000", "profile.json", &StackSample::Ready("profile.sample.txt".into(), vec![("tessellate  (in app)".into(), 42)]));
        let has = |s: &str| assert!(text.contains(s), "{s:?} is not in\n{text}");
        has("- Capture: 0.40 s, 21 frames\n");
        has("8.00 p50, 8.00 p95, 210.00 p99, 210.00 max");
        has("- Stalls: 1 over 16.7 ms, 1 over 33.3 ms");
        has("1,234 max");
        has("400 MB to 512 MB (+112.5 MB)");
        has("| mouse_move | input | 1 | 203.00 | 50.7 | 8.00 |");
        has("| 0.370 | 210.00 | 1,234 | 5,600,000 | mouse_move 203.0, drag_along 195.0 |");
        has("| mouse_move | 1 | 203.000 | 203.000 |");
        has("| 42 | `tessellate  (in app)` |");
        has("`profile.json`");
        has("`profile.sample.txt`");
        let worst = text.split("## Worst frames").nth(1).unwrap().split("## ").next().unwrap();
        assert_eq!(worst.lines().filter(|l| l.starts_with("| ") && !l.contains("At s")).count(), 15);
        assert!(made().finish(0).markdown("empty", "x.json", &StackSample::None).contains("0 frames"), "nothing recorded is no error");
    }

    #[test]
    fn the_trace_is_valid_chrome_json() {
        let mut c = made();
        put(&mut c, 1, "paint", "a \"quoted\" name", 1, 3);
        c.events[0].args = [("verts", 12.), ("bad", f64::NAN), ("", 0.)];
        c.push(Event { ts: 5 * MS, dur: 0, tid: 1, cat: "mem", name: "rss_mb", args: [("value", 1.5), ("", 0.), ("", 0.)], counter: true });
        c.frame(MS, 9 * MS, drew(3, 4), 0, false);
        let json: serde_json::Value = serde_json::from_str(&c.finish(10 * MS).chrome_trace()).unwrap();
        let events = json["traceEvents"].as_array().unwrap();
        let of = |ph: &str, cat: &str| events.iter().find(|e| e["ph"] == ph && e["cat"] == cat).unwrap();
        let span = of("X", "paint");
        assert_eq!((span["ts"].as_f64(), span["dur"].as_f64(), span["tid"].as_u64()), (Some(1000.), Some(2000.), Some(1)));
        assert_eq!((&span["name"], span["args"]["verts"].as_f64(), span["args"]["bad"].as_f64()), (&"a \"quoted\" name".into(), Some(12.), Some(0.)));
        assert_eq!(span["pid"], std::process::id());
        assert_eq!(of("C", "mem")["args"]["value"], 1.5);
        assert_eq!((&of("X", "frame")["args"]["draws"], of("X", "frame")["tid"].as_u64()), (&3.into(), Some(0)));
        assert!(events.iter().any(|e| e["ph"] == "M" && e["args"]["name"] == "main"));
    }

    #[test]
    fn the_oldest_make_room_and_the_report_says_so() {
        let mut c = made();
        for i in 0..MAX_EVENTS as u64 + 5 {
            put(&mut c, 1, "paint", if i < 5 { "old" } else { "new" }, i, i);
        }
        assert_eq!((c.events.len(), c.dropped), (MAX_EVENTS, 5));
        let done = c.finish(MS);
        assert!(done.events.iter().all(|e| e.name == "new"));
        assert!(done.markdown("x", "x.json", &StackSample::None).contains("**5 of the oldest events are missing**"));
    }

    #[test]
    fn leaves_are_read_from_a_sample_without_the_waits() {
        let text = "Analysis of sampling app (pid 1) every 1 millisecond\nCall graph:\n    10 Thread_1\n\nTotal number in stack (recursive counted multiple, when >=5):\n        5       start  (in dyld) + 1\n\nSort by top of stack, same collapsed (when >= 5):\n        __psynch_cvwait  (in libsystem_kernel.dylib)        9000\n        mach_msg2_trap  (in libsystem_kernel.dylib)        800\n        small  (in app)        6\n        a::b<c, d>::tessellate  (in app)        310\n\nBinary Images:\n  0x1 - 0x2 app 77\n";
        assert_eq!(heaviest_leaves(text, 20), [("a::b<c, d>::tessellate (in app)".to_owned(), 310), ("small (in app)".to_owned(), 6)]);
        assert_eq!(heaviest_leaves(text, 1).len(), 1);
        assert!(heaviest_leaves("cut short", 20).is_empty());
    }
}
