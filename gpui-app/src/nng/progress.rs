//! Long jobs as the hosts see them: KiCad's `Progress` events, and `CancelProgress`, which stops a
//! job from either socket while the editor is busy with it.
use super::events::{Frame, Kind, Queue, State, count, text};
use super::*;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

pub(super) const CANCEL: &str = "kiapi.backplane.embed.CancelProgress";
/// No news of a job this young: a short one is only told of when it starts and ends.
const QUIET: Duration = Duration::from_millis(150);
const EVERY: Duration = Duration::from_millis(100);

/// Set when a job is to end. Its worker looks at it between steps.
#[derive(Clone, Default)]
pub struct Stop(Arc<AtomicBool>);
impl Stop {
    pub fn asked(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    /// What a stopped worker answers.
    pub fn check(&self) -> Result<(), String> {
        if self.asked() { Err(STOPPED.into()) } else { Ok(()) }
    }
    pub(crate) fn ask(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
pub const STOPPED: &str = "Cancelled";

/// `cmd` run to its end like `Command::output`, or ended with "Cancelled" once `stop` is asked.
pub fn output(cmd: &mut Command, stop: &Stop) -> Result<Output, String> {
    stop.check()?;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    // Both are read at once, as a full pipe would hold the program up.
    fn drain(from: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut all = vec![];
            if let Some(mut from) = from { let _ = from.read_to_end(&mut all); }
            all
        })
    }
    let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let mut wait = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? { break status }
        if stop.asked() {
            let _ = child.kill();
            let _ = child.wait();
            // A program it started may still hold the pipes, so nobody waits for the readers.
            return Err(STOPPED.into());
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_millis(20));
    };
    let all = |t: std::thread::JoinHandle<Vec<u8>>| t.join().unwrap_or_default();
    Ok(Output { status, stdout: all(out), stderr: all(err) })
}

/// A running job as the queue keeps it.
pub(super) struct Running {
    id: u64,
    /// The pane it began in, so split panes on the same file report the right frame idle/tool state.
    pane: Option<u64>,
    /// The editor it began in, whatever that shows later.
    frame: Option<Frame>,
    title: String,
    detail: String,
    /// 0 to 1, or -1 when nobody knows.
    fraction: f64,
    cancellable: bool,
    /// Its result is in use: too late to stop it.
    kept: bool,
    stop: Stop,
    began: Instant,
    told: Instant,
}
impl Running {
    fn encode(&self, done: bool, cancelled: bool) -> Vec<u8> {
        let mut out = [count(1, self.id), text(2, &self.title), text(3, &self.detail)].concat();
        if self.fraction != 0. {
            out.push(4 << 3 | 1);
            out.extend(self.fraction.to_le_bytes());
        }
        out.extend([count(5, done.into()), count(6, (self.cancellable && (done || !self.kept)).into()), count(7, cancelled.into())].concat());
        out
    }
}
impl State {
    fn tell(&mut self, job: &Running, done: bool, cancelled: bool) {
        self.push_for(job.pane, Kind::Progress, job.frame.as_ref(), &job.title, &field(7, &job.encode(done, cancelled)));
    }
    /// `progress` of a `GetFramesResponse`.
    pub(super) fn progress(&self) -> Vec<u8> {
        self.jobs.iter().flat_map(|j| field(9, &j.encode(false, false))).collect()
    }
}

/// A job from its start until this goes.
pub struct Job {
    queue: Arc<Queue>,
    id: u64,
    stop: Stop,
}
impl Job {
    pub fn id(&self) -> u64 {
        self.id
    }
    /// `fraction` is 0 to 1, or -1. An empty detail keeps the last one.
    pub fn update(&self, fraction: f64, detail: &str) {
        let mut state = self.queue.state();
        let Some(at) = state.jobs.iter().position(|j| j.id == self.id) else { return };
        let mut job = state.jobs.remove(at);
        job.fraction = if fraction < 0. { -1. } else { fraction.min(1.) };
        if !detail.is_empty() { job.detail = detail.into() }
        let news = job.began.elapsed() >= QUIET && job.told.elapsed() >= EVERY;
        if news {
            job.told = Instant::now();
            state.tell(&job, false, false);
        }
        state.jobs.insert(at, job);
        drop(state);
        if news { self.queue.ring() }
    }
    pub fn stop(&self) -> Stop {
        self.stop.clone()
    }
    /// Its result is about to be used. False when someone asked it to stop; after a true, nobody can.
    pub fn keep(&self) -> bool {
        let mut state = self.queue.state();
        if self.stop.asked() { return false }
        if let Some(job) = state.jobs.iter_mut().find(|j| j.id == self.id) { job.kept = true }
        true
    }
    /// Whether its result is in use already.
    pub fn kept(&self) -> bool {
        self.queue.state().jobs.iter().any(|j| j.id == self.id && j.kept)
    }
    /// The result was of no use, and the work begins again.
    pub fn again(&self) {
        if let Some(job) = self.queue.state().jobs.iter_mut().find(|j| j.id == self.id) { job.kept = false }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        let mut state = self.queue.state();
        let Some(at) = state.jobs.iter().position(|j| j.id == self.id) else { return };
        let mut job = state.jobs.remove(at);
        let cancelled = job.stop.asked();
        if job.fraction >= 0. && !cancelled { job.fraction = 1. }
        state.tell(&job, true, cancelled);
        drop(state);
        self.queue.ring();
    }
}

impl Queue {
    /// `frame` is the editor it runs in.
    pub(super) fn begin(self: &Arc<Self>, pane: Option<u64>, frame: Option<Frame>, title: &str, cancellable: bool) -> Job {
        let (now, stop) = (Instant::now(), Stop::default());
        let mut state = self.state();
        state.last_job += 1;
        let id = state.last_job;
        let job = Running { id, pane, frame, title: title.into(), detail: String::new(), fraction: -1., cancellable, kept: false, stop: stop.clone(), began: now, told: now };
        state.tell(&job, false, false);
        state.jobs.push(job);
        drop(state);
        self.ring();
        Job { queue: self.clone(), id, stop }
    }
    /// Whether that job runs and can be stopped. Then it will be.
    pub(crate) fn cancel(&self, id: u64) -> bool {
        let state = self.state();
        let job = state.jobs.iter().find(|j| j.id == id && j.cancellable && !j.kept);
        job.inspect(|j| j.stop.ask()).is_some()
    }
}

/// `CancelProgress`. `base` holds the header and the status of a good answer.
pub(super) fn cancel(request: &[u8], base: &[u8], queue: &Queue) -> Vec<u8> {
    let raw = part(request, 2).and_then(|any| part(any, 2)).unwrap_or_default();
    let mut id = 0;
    let read = plan::fields(raw, |key, value, _| if key == 8 { id = value });
    if read.is_some() && queue.cancel(id) {
        plan::response(base, "kiapi.backplane.embed.CancelProgressResponse", &[8, 1])
    } else {
        action::refusal(base, 3, "no running cancellable job with that id")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (id, title, detail, fraction, done, cancellable, cancelled)
    type Told = (u64, String, String, f64, bool, bool, bool);
    fn read(job: &[u8]) -> Told {
        let word = |n| String::from_utf8(part(job, n).unwrap_or_default().to_vec()).unwrap();
        let n = |n| crate::engine::agents::number(job, n);
        // The number is the only field of eight bytes.
        let at = job.windows(9).position(|w| w[0] == 33 && [-1., 0.25, 1.].contains(&f64::from_le_bytes(w[1..].try_into().unwrap())));
        let fraction = at.map_or(0., |i| f64::from_le_bytes(job[i + 1..i + 9].try_into().unwrap()));
        (n(1), word(2), word(3), fraction, n(5) != 0, n(6) != 0, n(7) != 0)
    }
    fn told(queue: &Queue, since: u64) -> Vec<Told> {
        let mut out = vec![];
        plan::fields(&queue.next(since, Duration::ZERO, 99), |key, _, data| if key == 10 { out.push(read(part(data, 7).unwrap())) }).unwrap();
        out
    }
    fn ask(id: u8) -> Vec<u8> {
        field(2, &[field(1, CANCEL.as_bytes()), field(2, &[8, id])].concat())
    }

    #[test]
    fn a_job_is_told_from_start_to_end_and_stops_once() {
        let queue = Arc::new(Queue::default());
        let frame = Frame { kind: 2, document: "/p/a.kicad_sch".into(), ..Default::default() };
        let ok = field(2, &[8, 1]);
        let answer = |id| part(&cancel(&ask(id), &ok, &queue), 2).unwrap()[1];
        let job = queue.begin(None, Some(frame), "Running ERC", true);
        // Too young for more than its start.
        job.update(0.25, "Pins");
        assert_eq!(told(&queue, 0), [(1, "Running ERC".into(), String::new(), -1., false, true, false)]);
        assert_eq!(read(part(&queue.frames(), 9).unwrap()), (1, "Running ERC".into(), "Pins".into(), 0.25, false, true, false));
        assert_eq!((answer(2), job.stop().asked()), (3, false));
        assert_eq!((answer(1), job.stop().asked(), job.keep()), (1, true, false));
        drop(job);
        assert_eq!(told(&queue, 1), [(1, "Running ERC".into(), "Pins".into(), 0.25, true, true, true)]);
        assert_eq!((answer(1), part(&queue.frames(), 9)), (3, None));

        // One whose result is in use can't be stopped any more, and is not said to have been.
        let job = queue.begin(None, None, "Fill All Zones", true);
        job.update(0.25, "");
        assert!(job.keep());
        assert_eq!((answer(2), read(part(&queue.frames(), 9).unwrap()).5), (3, false));
        job.again();
        assert!(read(part(&queue.frames(), 9).unwrap()).5 && job.keep());
        drop(job);
        assert_eq!(told(&queue, 3), [(2, "Fill All Zones".into(), String::new(), 1., true, true, false)]);
        let fixed = queue.begin(None, None, "Print", false);
        assert_eq!((answer(3), fixed.stop().asked()), (3, false));
    }

    #[test]
    #[cfg(unix)]
    fn a_program_ends_when_it_is_told_to() {
        let sh = |script: &str| { let mut c = Command::new("sh"); c.args(["-c", script]); c };
        let done = output(&mut sh("head -c 300000 /dev/zero; echo no >&2; exit 3"), &Stop::default()).unwrap();
        assert_eq!((done.stdout.len(), &done.stderr[..], done.status.code()), (300_000, &b"no\n"[..], Some(3)));
        let stop = Stop::default();
        let (theirs, began) = (stop.clone(), Instant::now());
        let job = std::thread::spawn(move || output(&mut sh("sleep 30"), &theirs));
        std::thread::sleep(Duration::from_millis(60));
        stop.ask();
        assert_eq!(job.join().unwrap().unwrap_err(), STOPPED);
        assert!(began.elapsed() < Duration::from_secs(10));
        assert_eq!(output(&mut sh("exit 0"), &stop).unwrap_err(), STOPPED);
    }
}
