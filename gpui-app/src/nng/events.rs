//! KiCad's events: a second request socket, `<socket>.events`, that answers `NextEvents` when
//! something happened. A poll that waits there never holds up a request on the first one.
use super::*;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, atomic::AtomicU64};
use std::{path::{Path, PathBuf}, time::{Duration, SystemTime}};

pub(super) const NEXT: &str = "kiapi.backplane.embed.NextEvents";
pub(super) const FRAMES: &str = "kiapi.backplane.embed.GetFrames";
const GEOMETRY: &str = "kiapi.backplane.embed.SetHostGeometry";

/// KiCad's `MAX_EVENTS`.
const KEPT: usize = 1024;
const LONGEST: Duration = Duration::from_secs(60);
/// After a poll, for how long a host counts as listening. Longer than the longest wait.
const LISTENING: Duration = Duration::from_secs(90);

const BAD_REQUEST: u8 = 3;
const UNHANDLED: u8 = 5;

/// KiCad's `EventType`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Opened = 1,
    Closed = 2,
    Shown = 3,
    Hidden = 4,
    Title = 5,
    Modified = 6,
    FocusIn = 7,
    FocusOut = 8,
    DialogOpened = 10,
    DialogClosed = 11,
    Document = 13,
    Selection = 14,
    Reloaded = 15,
    Conflict = 16,
    ThemeChanged = 17,
    Comment = 19,
    Edited = 20,
    AgentNotice = 21,
    PlanChanged = 22,
    Progress = 24,
    MarkerClicked = 26,
    ChecksDone = 27,
    /// The first picture of an editor since it was shown.
    Drawn = 28,
    Notice = 29,
    ReservedKey = 30,
    QuitRequested = 31,
}

/// Outcome of a `RunChecks` run, KiCad's `Checks` (`ET_CHECKS_DONE`, field 9).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checks {
    pub kind: u8,
    pub errors: u64,
    pub warnings: u64,
    pub exclusions: u64,
    pub unconnected: u64,
    pub cancelled: bool,
    pub progress_id: u64,
    pub document_modified: bool,
    pub error: String,
}

impl Checks {
    pub(super) fn encode(&self) -> Vec<u8> {
        [
            count(1, self.kind.into()),
            count(2, self.errors),
            count(3, self.warnings),
            count(4, self.exclusions),
            count(5, self.unconnected),
            count(6, self.cancelled.into()),
            count(7, self.progress_id),
            count(8, self.document_modified.into()),
            text(9, &self.error),
        ]
        .concat()
    }
}

/// KiCad's `FK_GERBVIEW`
const GERBVIEW: u8 = 7;

/// An editor, KiCad's `FrameInfo`.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Frame {
    /// KiCad's `FrameKind`
    pub kind: u8,
    pub document: String,
    pub title: String,
    pub modified: bool,
    pub shown: bool,
    #[serde(default)]
    pub files: Vec<String>,
    /// Internal guest entity identity (omitted from wire/JSON) so multiple `GerbView`
    /// entities sharing the same document path stay distinct in `GetFrames` and `NextEvents`.
    #[serde(skip)]
    pub guest_id: u64,
}

/// What is chosen, KiCad's `ItemNames`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Names {
    pub references: Vec<String>,
    pub nets: Vec<String>,
    pub pins: Vec<String>,
}

pub(super) fn count(number: u64, value: u64) -> Vec<u8> {
    let (mut out, mut left) = (vec![(number << 3) as u8], value);
    if value == 0 { return vec![] }
    while left > 127 {
        out.push(left as u8 | 128);
        left >>= 7;
    }
    out.push(left as u8);
    out
}
pub(super) fn text(number: u64, value: &str) -> Vec<u8> {
    if value.is_empty() { vec![] } else { field(number, value.as_bytes()) }
}

impl Frame {
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = [
            count(1, self.kind.into()),
            text(2, &self.document),
            text(3, &self.title),
            count(4, self.modified.into()),
            count(8, self.shown.into()),
        ]
        .concat();
        for f in &self.files {
            out.extend(text(13, f));
        }
        out
    }
}
impl Names {
    fn encode(&self) -> Vec<u8> {
        [(1, &self.references), (2, &self.nets), (3, &self.pins)].into_iter().flat_map(|(n, all)| all.iter().flat_map(move |s| text(n, s))).collect()
    }
}

#[derive(Default)]
struct Activity {
    tool_busy: bool,
    tool_name: String,
}

pub(super) struct State {
    /// Each with its number, the oldest first.
    events: VecDeque<(u64, Vec<u8>)>,
    last: u64,
    frames: Vec<(u64, Frame)>,
    /// Per-(pane, frame kind) last canvas input instant (`FrameInfo.canvas_input_ago_ms`).
    frame_input: std::collections::HashMap<(u64, u8), Instant>,
    /// Per-(pane, frame kind) interactive tool state (`FrameInfo.tool_busy`, `tool_name`).
    tools: std::collections::HashMap<(u64, u8), Activity>,
    /// The editors that have the keyboard, one of a pane at most: pane, kind and guest.
    keyboard: Vec<(u64, u8, u64)>,
    /// Editors that came up and have not been drawn since, by pane, kind and guest.
    undrawn: Vec<(u64, u8, u64, Instant)>,
    /// Dialogs of the editor and of the system that are open, by pane.
    dialogs: Vec<(u64, String)>,
    /// What was told of each open document's agents, by the engine's number.
    notices: Vec<(u64, Vec<Value>)>,
    /// The routing plans that were looked at: the board, the time of the file and the last revision that was told.
    plans: Vec<(PathBuf, Option<SystemTime>, u64)>,
    /// The open documents by the engine's number, and the last revision of each that was looked at.
    seen: Vec<(u64, u64)>,
    polled: Option<Instant>,
    shut: bool,
    /// Where the socket is, "ipc://….events"; empty without one.
    address: String,
    pub(super) jobs: Vec<progress::Running>,
    /// The number of the latest job.
    pub(super) last_job: u64,
    /// Active `ThemeMode` set via `SetTheme` (`GetFramesResponse.theme`, field 8).
    theme_mode: u8,
    /// Host-reserved key chords (`SetReservedKeys`, `GetFramesResponse.reserved_keys` field 6).
    reserved_keys: Vec<keys::Chord>,
    /// True once a host explicitly called `SetReservedKeys`.
    reserved_keys_set: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            events: VecDeque::new(),
            last: 0,
            frames: Vec::new(),
            frame_input: std::collections::HashMap::new(),
            tools: std::collections::HashMap::new(),
            keyboard: Vec::new(),
            undrawn: Vec::new(),
            dialogs: Vec::new(),
            notices: Vec::new(),
            plans: Vec::new(),
            seen: Vec::new(),
            polled: None,
            shut: false,
            address: String::new(),
            jobs: Vec::new(),
            last_job: 0,
            theme_mode: 0,
            reserved_keys: keys::defaults(),
            reserved_keys_set: false,
        }
    }
}

impl State {
    /// The tool and the idle time of a pane's editor are those of the document it has now. Of one that it left
    /// for another, as when a job began before that, nothing is known.
    fn encode_frame(&self, pane: Option<u64>, f: &Frame, now: Instant) -> Vec<u8> {
        let has = |open: &Frame| f.document.is_empty() || open.document == f.document;
        let pane = match pane {
            Some(pane) => {
                let mut open = self.frames.iter().filter(|(p, open)| *p == pane && open.kind == f.kind).peekable();
                (open.peek().is_none() || open.any(|(_, open)| has(open))).then_some(pane)
            }
            None => self.frames.iter().find(|(_, open)| open.kind == f.kind && has(open)).map(|(p, _)| *p),
        };
        let mut bytes = f.encode();
        bytes.extend(count(9, pane.is_some_and(|p| self.keyboard.contains(&(p, f.kind, f.guest_id))).into()));
        let ago = pane
            .and_then(|p| self.frame_input.get(&(p, f.kind)))
            .map_or(u64::MAX, |at| now.saturating_duration_since(*at).as_millis() as u64);
        bytes.extend(count(14, ago));
        if let Some(act) = pane.and_then(|p| self.tools.get(&(p, f.kind))) {
            bytes.extend(count(15, u64::from(act.tool_busy)));
            bytes.extend(text(16, &act.tool_name));
        }
        bytes
    }
    /// `more` holds the fields that only this kind of event has.
    pub(super) fn push(&mut self, kind: Kind, frame: Option<&Frame>, detail: &str, more: &[u8]) {
        self.push_for_at(None, kind, frame, detail, more, Instant::now());
    }
    pub(super) fn push_for(&mut self, pane: Option<u64>, kind: Kind, frame: Option<&Frame>, detail: &str, more: &[u8]) {
        self.push_for_at(pane, kind, frame, detail, more, Instant::now());
    }
    fn push_for_at(&mut self, pane: Option<u64>, kind: Kind, frame: Option<&Frame>, detail: &str, more: &[u8], now: Instant) {
        self.last += 1;
        let mut event = [count(1, self.last), count(2, kind as u64)].concat();
        event.extend(frame.map(|f| field(3, &self.encode_frame(pane, f, now))).unwrap_or_default());
        event.extend(text(4, detail));
        event.extend(more);
        self.events.push_back((self.last, event));
        if self.events.len() > KEPT {
            self.events.pop_front();
        }
    }
    /// The body of a `NextEventsResponse`.
    fn after(&self, since: u64, most: usize) -> Vec<u8> {
        let lost = self.events.front().is_some_and(|e| e.0 > since.saturating_add(1));
        // A number from an earlier run is more than any here.
        let mut next = since.min(self.last);
        let mut out = vec![];
        for (seq, event) in self.events.iter().filter(|e| e.0 > since).take(most) {
            out.extend(field(1, event));
            next = *seq;
        }
        out.extend([count(2, next), count(3, lost.into())].concat());
        out
    }
}

/// The events of one socket.
#[derive(Default)]
pub struct Queue {
    state: Mutex<State>,
    rang: Condvar,
}

impl Queue {
    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn ring(&self) {
        self.rang.notify_all();
    }
    pub(crate) fn at(&self, address: String) {
        self.state().address = address;
    }
    /// Lets every poll go.
    pub(crate) fn shut(&self) {
        self.state().shut = true;
        self.rang.notify_all();
    }
    /// Whether a host asked lately. What is slow to find out is only told then.
    fn heard(&self) -> bool {
        self.state().polled.is_some_and(|at| at.elapsed() < LISTENING)
    }
    pub(super) fn next(&self, since: u64, wait: Duration, most: usize) -> Vec<u8> {
        let mut state = self.state();
        state.polled = Some(Instant::now());
        if !wait.is_zero() {
            state = self.rang.wait_timeout_while(state, wait.min(LONGEST), |s| !s.shut && s.last <= since).unwrap_or_else(|e| e.into_inner()).0;
            state.polled = Some(Instant::now());
        }
        state.after(since, most)
    }
    /// Tells of a comment, KiCad's `Comment` with its `ItemNames`, and gives the event's number.
    pub(super) fn comment(&self, pane: Option<u64>, frame: &Frame, note: &str, names: &[u8], comment: &[u8]) -> u64 {
        let mut state = self.state();
        state.push_for(pane, Kind::Comment, Some(frame), note, &[field(5, names), field(6, comment)].concat());
        self.rang.notify_all();
        state.last
    }
    /// Replace the host-reserved key chords atomically, returning normalized strings.
    pub(super) fn set_reserved_keys(&self, chords: &[String]) -> Result<Vec<String>, String> {
        let mut parsed = Vec::with_capacity(chords.len());
        for text in chords {
            let chord = keys::parse_chord(text)
                .ok_or_else(|| format!("cannot parse key chord '{text}'"))?;
            parsed.push(chord);
        }
        let normalized: Vec<String> = parsed.iter().map(|c| c.text.clone()).collect();
        let mut state = self.state();
        state.reserved_keys = parsed;
        state.reserved_keys_set = true;
        Ok(normalized)
    }
    /// The body of a `GetFramesResponse`.
    pub(super) fn frames(&self) -> Vec<u8> {
        self.frames_at(Instant::now())
    }
    fn frames_at(&self, now: Instant) -> Vec<u8> {
        let state = self.state();
        let mut out: Vec<u8> = state
            .frames
            .iter()
            .flat_map(|(pane, f)| field(1, &state.encode_frame(Some(*pane), f, now)))
            .collect();
        for chord in &state.reserved_keys {
            out.extend(field(6, chord.text.as_bytes()));
        }
        out.extend(text(7, &state.address));
        out.extend(count(8, state.theme_mode.into()));
        out.extend(state.progress());
        out
    }
}

/// Cloneable, non-owning handle for forwarding reserved key chords from child/guest views
/// (such as `LibraryEditor` and `GerbView`) without affecting `Teller`'s drop lifecycle.
#[derive(Clone)]
pub struct KeyForwarder {
    queue: Arc<Queue>,
    pane: u64,
}

impl KeyForwarder {
    pub fn forward(
        &self,
        frame: Option<&Frame>,
        key: &str,
        control: bool,
        alt: bool,
        shift: bool,
        platform: bool,
    ) -> bool {
        let Some((modifiers, key_code)) = keys::gpui_key_to_wx(key, control, alt, shift, platform) else {
            return false;
        };
        let mut state = self.queue.state();
        let active = state.reserved_keys_set
            || state.polled.is_some_and(|at| at.elapsed() < LISTENING);
        if !active {
            return false;
        }
        let Some((index, chord)) = state
            .reserved_keys
            .iter()
            .enumerate()
            .find(|(_, c)| c.modifiers == modifiers && c.key_code == key_code)
            .map(|(i, c)| (i, c.clone()))
        else {
            return false;
        };
        let more = field(11, &keys::encode_reserved_key(index, &chord));
        state.push_for(Some(self.pane), Kind::ReservedKey, frame, &chord.text, &more);
        self.queue.rang.notify_all();
        true
    }
}

/// One pane's side of the queue. Its editors are closed when it goes.
pub struct Teller {
    queue: Arc<Queue>,
    pane: u64,
}

impl Teller {
    pub fn new(queue: Arc<Queue>) -> Self {
        static PANES: AtomicU64 = AtomicU64::new(0);
        Self { queue, pane: PANES.fetch_add(1, Ordering::Relaxed) }
    }
    /// For another pane that the same socket answers for.
    pub fn beside(&self) -> Self {
        Self::new(self.queue.clone())
    }
    /// The number that its events are told under.
    pub fn pane(&self) -> u64 {
        self.pane
    }
    pub fn heard(&self) -> bool {
        self.queue.heard()
    }
    /// Notify hosts that `SetTheme` applied a theme (`ET_THEME_CHANGED`, `GetFramesResponse.theme`).
    pub fn theme_changed(&self, mode: u8, detail: &str) {
        let mut state = self.queue.state();
        state.theme_mode = mode;
        state.push(Kind::ThemeChanged, None, detail, &[]);
        self.queue.rang.notify_all();
    }
    /// Non-owning handle for child/guest views to forward reserved key chords.
    pub fn key_forwarder(&self) -> KeyForwarder {
        KeyForwarder { queue: self.queue.clone(), pane: self.pane }
    }
    /// If a host is listening (or explicitly configured reserved keys) and this keystroke matches
    /// a reserved chord, emit `ET_RESERVED_KEY` (30) and return `true`.
    pub fn forward_reserved_key(
        &self,
        frame: Option<&Frame>,
        key: &str,
        control: bool,
        alt: bool,
        shift: bool,
        platform: bool,
    ) -> bool {
        self.key_forwarder().forward(frame, key, control, alt, shift, platform)
    }
    /// A long job in the editor of `frame`, which hosts may stop if it is `cancellable`.
    pub fn job(&self, frame: Option<Frame>, title: &str, cancellable: bool) -> progress::Job {
        self.queue.begin(Some(self.pane), frame, title, cancellable)
    }
    /// A `RunChecks` finished, failed, or was cancelled (`ET_CHECKS_DONE`).
    pub fn checks_done(&self, frame: Option<&Frame>, checks: &Checks) {
        self.queue.state().push_for(Some(self.pane), Kind::ChecksDone, frame, "", &field(9, &checks.encode()));
        self.queue.rang.notify_all();
    }
    /// The person clicked a host review marker (field 8 `MarkerRef`) or DRC/ERC marker (field 10 `Marker`)
    /// on the canvas (`ET_MARKER_CLICKED = 26`). Returns the posted event sequence number.
    pub fn marker_clicked(&self, frame: Option<&Frame>, set: &str, id: &str, drc_marker: Option<&[u8]>) -> u64 {
        let more = match drc_marker {
            Some(bytes) => field(10, bytes),
            None => field(8, &[text(1, set), text(2, id)].concat()),
        };
        let mut state = self.queue.state();
        state.push_for(Some(self.pane), Kind::MarkerClicked, frame, "", &more);
        self.queue.rang.notify_all();
        state.last
    }
    /// Record the latest monotonic canvas input timestamp for `(this pane, kind)` (`FrameInfo.canvas_input_ago_ms`).
    pub fn canvas_input(&self, kind: u8, at: Instant) {
        self.queue.state().frame_input.insert((self.pane, kind), at);
    }
    /// Last canvas input timestamps across all currently open frames (for `RunChecks.min_canvas_idle_ms`).
    pub fn active_inputs(&self) -> Vec<Option<Instant>> {
        let state = self.queue.state();
        state
            .frames
            .iter()
            .map(|(pane, f)| state.frame_input.get(&(*pane, f.kind)).copied())
            .collect()
    }
    /// Record interactive tool state for `(this pane, kind)` (`FrameInfo.tool_busy`, `tool_name`).
    pub fn tool_state(&self, kind: u8, busy: bool, name: &str) {
        let mut state = self.queue.state();
        let entry = state.tools.entry((self.pane, kind)).or_default();
        entry.tool_busy = busy;
        if entry.tool_name != name {
            entry.tool_name.clear();
            entry.tool_name.push_str(name);
        }
    }
    pub fn pane_id(&self) -> u64 {
        self.pane
    }
    /// Encode `frame` with this pane's live fields 14–16 (`canvas_input_ago_ms`, `tool_busy`, `tool_name`).
    pub fn encode_frame(&self, frame: &Frame) -> Vec<u8> {
        self.queue.state().encode_frame(Some(self.pane), frame, Instant::now())
    }
    /// First pane ID in `GetFrames` registration order that has an open frame of `kind`.
    pub fn first_pane_for(&self, kind: u8) -> Option<u64> {
        self.queue.state().frames.iter().find(|(_, f)| f.kind == kind).map(|(p, _)| *p)
    }
    /// These editors are open now, one of a kind but for the Gerber views, which are told apart by their file.
    /// Tells what changed.
    pub fn frames(&self, now: Vec<Frame>) {
        let mut state = self.queue.state();
        let first = state.last;
        let had: Vec<Frame> = state.frames.iter().filter(|(pane, _)| *pane == self.pane).map(|(_, f)| f.clone()).collect();
        let same = |a: &Frame, b: &Frame| {
            a.kind == b.kind
                && if a.guest_id != 0 || b.guest_id != 0 {
                    a.guest_id == b.guest_id
                } else {
                    a.kind != GERBVIEW || a.document == b.document
                }
        };
        if had == now {
            return;
        }
        // Update existing frames in place, drop closed ones, and append only newly opened frames
        // so registration order matches KiCad's `backplane_embed.cpp:803`.
        state.frames.retain(|(pane, f)| *pane != self.pane || now.iter().any(|n| same(n, f)));
        for frame in &now {
            if let Some((_, slot)) = state.frames.iter_mut().find(|(pane, f)| *pane == self.pane && same(f, frame)) {
                *slot = frame.clone();
            } else {
                state.frames.push((self.pane, frame.clone()));
            }
        }
        for old in had.iter().filter(|old| !now.iter().any(|f| same(f, old))) {
            state.push_for(Some(self.pane), Kind::Closed, Some(old), "", &[]);
            state.keyboard.retain(|k| *k != (self.pane, old.kind, old.guest_id));
            state.undrawn.retain(|u| (u.0, u.1, u.2) != (self.pane, old.kind, old.guest_id));
            state.frame_input.remove(&(self.pane, old.kind));
            state.tools.remove(&(self.pane, old.kind));
        }
        for frame in &now {
            let new = Frame {
                kind: frame.kind,
                document: frame.document.clone(),
                title: frame.title.clone(),
                modified: frame.modified,
                shown: false,
                files: frame.files.clone(),
                guest_id: frame.guest_id,
            };
            let old = had.iter().find(|f| same(f, frame)).unwrap_or_else(|| {
                state.push_for(Some(self.pane), Kind::Opened, Some(&new), "", &[]);
                &new
            });
            for (changed, kind) in [
                (old.shown != frame.shown, if frame.shown { Kind::Shown } else { Kind::Hidden }),
                (old.title != frame.title, Kind::Title),
                (old.document != frame.document, Kind::Document),
                (old.modified != frame.modified, Kind::Modified),
            ] {
                if changed { state.push_for(Some(self.pane), kind, Some(frame), "", &[]) }
            }
            if old.shown != frame.shown {
                let of = (self.pane, frame.kind, frame.guest_id);
                state.undrawn.retain(|u| (u.0, u.1, u.2) != of);
                if !frame.shown && let Some(i) = state.keyboard.iter().position(|k| *k == of) {
                    state.keyboard.remove(i);
                    state.push_for(Some(self.pane), Kind::FocusOut, Some(frame), "", &[]);
                }
                if frame.shown {
                    state.undrawn.push((of.0, of.1, of.2, Instant::now()));
                }
            }
        }
        if state.last != first { self.queue.rang.notify_all() }
    }
    /// The editor of this pane that has the keyboard, by its kind and guest.
    pub fn keyboard(&self, has: Option<(u8, u64)>) {
        let mut state = self.queue.state();
        let had = state.keyboard.iter().find(|k| k.0 == self.pane).map(|k| (k.1, k.2));
        let frame = |state: &State, of: (u8, u64)| state.frames.iter().find(|(pane, f)| *pane == self.pane && (f.kind, f.guest_id) == of).map(|(_, f)| f.clone());
        let now = has.filter(|of| frame(&state, *of).is_some_and(|f| f.shown));
        if had == now { return }
        state.keyboard.retain(|k| k.0 != self.pane);
        if let Some(f) = had.and_then(|of| frame(&state, of)) {
            state.push_for(Some(self.pane), Kind::FocusOut, Some(&f), "", &[]);
        }
        if let Some((of, f)) = now.and_then(|of| Some((of, frame(&state, of)?))) {
            state.keyboard.push((self.pane, of.0, of.1));
            state.push_for(Some(self.pane), Kind::FocusIn, Some(&f), "", &[]);
        }
        self.queue.rang.notify_all();
    }
    /// The editors of this pane are on the screen now. `canvas` is the size of its drawing.
    pub fn drawn(&self, canvas: [i64; 2]) {
        let mut state = self.queue.state();
        let (now, others): (Vec<_>, Vec<_>) = std::mem::take(&mut state.undrawn).into_iter().partition(|u| u.0 == self.pane);
        state.undrawn = others;
        for (_, kind, guest, since) in &now {
            // The 3D view and the simulator have no canvas of ours, and KiCad does not tell of them either.
            if matches!(kind, 5 | 8) { continue }
            let Some(frame) = state.frames.iter().find(|(pane, f)| *pane == self.pane && f.kind == *kind && f.guest_id == *guest).map(|(_, f)| f.clone()) else { continue };
            let detail = json!({"ms": (since.elapsed().as_secs_f64() * 1e4).round() / 10., "canvas": canvas}).to_string();
            state.push_for(Some(self.pane), Kind::Drawn, Some(&frame), &detail, &[]);
        }
        if !now.is_empty() { self.queue.rang.notify_all() }
    }
    /// The dialog that is open over this pane now, by its title.
    pub fn dialog(&self, title: Option<&str>) {
        let mut state = self.queue.state();
        let at = state.dialogs.iter().position(|d| d.0 == self.pane);
        let old = at.map(|i| state.dialogs[i].1.clone());
        if old.as_deref() == title { return }
        if let (Some(i), Some(old)) = (at, old) {
            state.dialogs.remove(i);
            state.push(Kind::DialogClosed, None, &old, &[]);
        }
        if let Some(title) = title {
            state.dialogs.push((self.pane, title.to_owned()));
            state.push(Kind::DialogOpened, None, title, &[]);
        }
        self.queue.rang.notify_all();
    }
    /// Tells of the file choosers and questions of the system, for as long as the socket is there.
    pub fn system_dialogs(&self) -> impl Fn(&str, bool) + 'static {
        let queue = Arc::downgrade(&self.queue);
        move |title, open| {
            if let Some(queue) = queue.upgrade() {
                queue.state().push(if open { Kind::DialogOpened } else { Kind::DialogClosed }, None, title, &[]);
                queue.rang.notify_all();
            }
        }
    }
    /// What became of agents' edits of a document, all that is known of it now. Several panes may show it.
    /// `kind` is "pcb" or "sch".
    pub fn noticed(&self, document: u64, kind: &str, all: Vec<Value>) {
        let mut state = self.queue.state();
        let had = match state.notices.iter().position(|n| n.0 == document) {
            Some(i) => state.notices.remove(i).1,
            None if all.is_empty() => return,
            None => vec![],
        };
        for n in all.iter().filter(|n| !had.contains(n)) {
            let details = json!({"item": n["item"], "outcome": n["kind"], "seq": n["revision"]});
            let detail = json!({"kind": n["kind"], "actor": n["actor"], "doc": kind, "details": details});
            state.push(Kind::AgentNotice, None, &detail.to_string(), &[]);
            self.queue.rang.notify_all();
        }
        state.notices.push((document, all));
        if state.notices.len() > 256 { state.notices.remove(0); }
    }
    /// Tells what changed in the routing plan of `board` since it was last looked at.
    pub fn plan(&self, board: &Path) {
        let file = board.with_extension("kicad_plan");
        let time = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        let mut state = self.queue.state();
        let at = state.plans.iter().position(|p| p.0 == board);
        if at.is_some_and(|i| state.plans[i].1 == time) { return }
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&file).ok()?).ok();
        let plan = if time.is_some() { read() } else { Some(json!({})) };
        // One that is being written is looked at again.
        let Some(plan) = plan else { return };
        let revision = plan["revision"].as_u64().unwrap_or(0);
        let Some(i) = at else {
            // As it was when the board was opened.
            state.plans.push((board.to_owned(), time, revision));
            if state.plans.len() > 256 { state.plans.remove(0); }
            return;
        };
        let since = std::mem::replace(&mut state.plans[i], (board.to_owned(), time, revision)).2;
        let news = plan["history"].as_array().into_iter().flatten().filter(|h| h["revision"].as_u64().is_some_and(|r| r > since));
        let mut told: Vec<Value> = news.map(|h| json!({"board": board.display().to_string(), "revision": h["revision"], "actor": h["actor"], "op": h["op"], "items": h["items"]})).collect();
        if told.is_empty() && revision != since {
            // Another plan took its place, or it went.
            told.push(json!({"board": board.display().to_string(), "revision": revision, "actor": "", "op": "", "items": []}));
        }
        for detail in &told {
            state.push(Kind::PlanChanged, None, &detail.to_string(), &[]);
            self.queue.rang.notify_all();
        }
    }
    /// The program is ending. `host` when a host asked for it.
    pub fn quits(&self, host: bool) {
        self.queue.state().push(Kind::QuitRequested, None, if host { "host" } else { "" }, &[]);
        self.queue.rang.notify_all();
    }
    pub fn chosen(&self, frame: &Frame, names: &Names) {
        self.chosen_at(frame, names, Instant::now());
    }
    fn chosen_at(&self, frame: &Frame, names: &Names, now: Instant) {
        self.queue.state().push_for_at(Some(self.pane), Kind::Selection, Some(frame), "", &field(5, &names.encode()), now);
        self.queue.rang.notify_all();
    }
    /// The file of `frame`'s document was read again, or is in conflict with what is unsaved here.
    pub fn file(&self, frame: &Frame, conflict: bool, path: &str) {
        let kind = if conflict { Kind::Conflict } else { Kind::Reloaded };
        self.queue.state().push_for(Some(self.pane), kind, Some(frame), path, &[]);
        self.queue.rang.notify_all();
    }
    /// From which revision on the changes of a document are news, now that it is at `revision`. Several
    /// panes may show it, and only the first to ask is told.
    pub fn news(&self, document: u64, revision: u64) -> Option<u64> {
        let heard = self.heard();
        let mut state = self.queue.state();
        let Some((_, seen)) = state.seen.iter_mut().find(|s| s.0 == document) else {
            state.seen.push((document, revision));
            // Of those that were closed since, only the latest are worth a place.
            if state.seen.len() > 256 { state.seen.remove(0); }
            return None;
        };
        let since = std::mem::replace(seen, revision.max(*seen));
        (heard && revision > since).then_some(since)
    }
    /// `changes` are the engine's, `kind` is "pcb" or "sch".
    pub fn edited(&self, kind: &str, changes: &Value) {
        self.edits().edited(kind, changes);
    }
    /// For another thread that looks up what was edited.
    pub fn edits(&self) -> Edits {
        Edits { queue: self.queue.clone() }
    }
    /// `detail` is KiCad's JSON: kind, title, detail and error.
    pub fn notice(&self, detail: &str) {
        self.queue.state().push(Kind::Notice, None, detail, &[]);
        self.queue.rang.notify_all();
    }
}

/// Tells of edits without being a pane.
pub struct Edits {
    queue: Arc<Queue>,
}
impl Edits {
    /// `Teller::edited`. The state is not held while an edit of a whole board is written out.
    pub fn edited(&self, kind: &str, changes: &Value) {
        let all: Vec<String> = changes.as_array().into_iter().flatten().map(|c| json!({
            "seq": c["revision"], "doc": kind, "actor": c["actor"], "description": c["label"],
            "created": c["created"], "modified": c["modified"], "deleted": c["deleted"],
            "rebased": c["rebased"], "undo": c["undo"],
        }).to_string()).collect();
        let mut state = self.queue.state();
        all.iter().for_each(|detail| state.push(Kind::Edited, None, detail, &[]));
        drop(state);
        self.queue.rang.notify_all();
    }
    /// Does this on one thread for all, so that edits are told of in their order.
    pub fn later(self, tell: impl FnOnce(&Self) + Send + 'static) {
        type Job = Box<dyn FnOnce() + Send>;
        static JOBS: std::sync::LazyLock<Option<std::sync::mpsc::Sender<Job>>> = std::sync::LazyLock::new(|| {
            let (send, jobs) = std::sync::mpsc::channel::<Job>();
            std::thread::Builder::new().name("edits".into()).spawn(move || jobs.into_iter().for_each(|job| job())).ok().map(|_| send)
        });
        let job: Job = Box::new(move || tell(&self));
        match &*JOBS {
            Some(jobs) => _ = jobs.send(job),
            None => job(),
        }
    }
}

impl Drop for Teller {
    fn drop(&mut self) {
        self.dialog(None);
        self.frames(vec![]);
        let mut state = self.queue.state();
        state.undrawn.retain(|u| u.0 != self.pane);
        state.frame_input.retain(|(pane, _), _| *pane != self.pane);
        state.tools.retain(|(pane, _), _| *pane != self.pane);
    }
}

/// `since`, `wait_ms` and `max` of a `NextEvents`.
fn parse(request: &[u8]) -> Option<(u64, Duration, usize)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let (mut since, mut wait, mut most) = (0, 0, 0);
    plan::fields(raw, |key, value, _| match key {
        8 => since = value,
        16 => wait = value,
        24 => most = value,
        _ => {}
    })?;
    // Both are int32; one below zero is a very large number here.
    let positive = |n: u64| if n > i32::MAX as u64 { 0 } else { n };
    let most = match positive(most) { 0 => 256, n => n as usize };
    Some((since, Duration::from_millis(positive(wait)), most))
}

/// `NextEvents` on `queue`. `base` holds the header and the status of a good answer. On the first
/// socket it never waits.
pub(super) fn next(request: &[u8], base: &[u8], queue: &Queue, may_wait: bool) -> Vec<u8> {
    match parse(request) {
        Some((since, wait, most)) => {
            let wait = if may_wait { wait } else { Duration::ZERO };
            plan::response(base, "kiapi.backplane.embed.NextEventsResponse", &queue.next(since, wait, most))
        }
        None => action::refusal(base, BAD_REQUEST, "request could not be parsed"),
    }
}

fn answer(request: &[u8], queue: &Queue) -> Vec<u8> {
    let base = field(2, &[8, 1]);
    match kind(request) {
        None => action::refusal(&base, BAD_REQUEST, "request could not be parsed"),
        Some(NEXT) => next(request, &base, queue, true),
        Some(progress::CANCEL) => progress::cancel(request, &base, queue),
        // Only a KiCad with windows of its own has to be told where the host is.
        Some(GEOMETRY) => plan::response(&base, "kiapi.backplane.embed.SetHostGeometryResponse", &[]),
        Some(_) => action::refusal(&base, UNHANDLED, "this socket serves only kiapi.backplane.embed.NextEvents, CancelProgress and SetHostGeometry"),
    }
}

/// Serve one client of the events socket until it hangs up or `stop` is set.
pub fn listen(mut from: impl Read, mut to: impl Write, stop: &AtomicBool, queue: &Queue) -> io::Result<()> {
    greet(&mut from, &mut to)?;
    let going = || !stop.load(Ordering::Relaxed);
    while let Some((id, request)) = receive(&mut from, going)? {
        let reply = answer(&request, queue);
        if !going() {
            break;
        }
        send(&mut to, id, &reply)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: u8, title: &str, shown: bool) -> Frame {
        Frame { kind, document: format!("/p/{title}"), title: title.into(), modified: false, shown, files: vec![], guest_id: 0 }
    }
    fn ask(name: &str, data: &[u8]) -> Vec<u8> {
        field(2, &[field(1, name.as_bytes()), field(2, data)].concat())
    }
    /// (number, type, title of the frame) of each event, `next` and `lost`.
    fn read(body: &[u8]) -> (Vec<(u64, u64, String)>, u64, bool) {
        let (mut events, mut next, mut lost) = (vec![], 0, false);
        plan::fields(body, |key, value, data| match key {
            10 => {
                let (mut seq, mut kind) = (0, 0);
                plan::fields(data, |key, value, _| match key { 8 => seq = value, 16 => kind = value, _ => {} }).unwrap();
                let title = part(data, 3).and_then(|f| part(f, 3)).unwrap_or_default();
                events.push((seq, kind, String::from_utf8(title.to_vec()).unwrap()));
            }
            16 => next = value,
            24 => lost = value != 0,
            _ => {}
        }).unwrap();
        (events, next, lost)
    }

    #[test]
    fn only_what_changed_is_told() {
        let queue = Arc::new(Queue::default());
        let one = Teller::new(queue.clone());
        let two = one.beside();
        one.frames(vec![frame(1, "a", true)]);
        one.frames(vec![frame(1, "a", true)]);
        two.frames(vec![frame(2, "s", true)]);
        one.frames(vec![frame(1, "b", false)]);
        drop(two);
        let (events, next, lost) = read(&queue.next(0, Duration::ZERO, 256));
        let told: Vec<_> = events.iter().map(|e| (e.1, e.2.as_str())).collect();
        assert_eq!(told, [(1, "a"), (3, "a"), (1, "s"), (3, "s"), (4, "b"), (5, "b"), (13, "b"), (2, "s")]);
        assert_eq!((events[0].0, next, lost), (1, 8, false));
        assert_eq!(read(&queue.next(6, Duration::ZERO, 1)), (vec![(7, 13, "b".into())], 7, false));
        // From an earlier run.
        assert_eq!(read(&queue.next(900, Duration::ZERO, 9)), (vec![], 8, false));
        queue.at("ipc:///s.events".into());
        assert_eq!(part(&queue.frames(), 7), Some(&b"ipc:///s.events"[..]));
        assert_eq!(part(part(&queue.frames(), 1).unwrap(), 3), Some(&b"b"[..]));
    }

    #[test]
    fn the_keyboard_the_first_picture_dialogs_and_the_end_are_told() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        let told = |since: u64| -> Vec<(u64, String)> { read(&queue.next(since, Duration::ZERO, 256)).0.into_iter().map(|e| (e.1, e.2)).collect() };
        let is = |all: &[(u64, &str)]| all.iter().map(|(n, s)| (*n, s.to_string())).collect::<Vec<_>>();
        pane.frames(vec![frame(1, "a", true), frame(2, "s", false)]);
        let mut at = queue.state().last;
        pane.keyboard(Some((1, 0)));
        pane.keyboard(Some((1, 0)));
        // What is told of an editor again leaves the keyboard with it.
        pane.frames(vec![frame(1, "a", true), frame(2, "s", false)]);
        assert_eq!(told(at), is(&[(7, "a")]));
        let mut focused = vec![];
        plan::fields(&queue.frames(), |key, _, f| if key == 10 { plan::fields(f, |key, value, _| if key == 9 << 3 { focused.push(value) }).unwrap() }).unwrap();
        assert_eq!(focused, [1], "the board's, and no other");

        // One picture for each time it comes up.
        let canvas = [800, 600];
        pane.drawn(canvas);
        pane.drawn(canvas);
        assert_eq!(told(at), is(&[(7, "a"), (28, "a")]));
        let body = queue.next(at + 1, Duration::ZERO, 9);
        let said: Value = serde_json::from_slice(part(part(&body, 1).unwrap(), 4).unwrap()).unwrap();
        assert_eq!(said["canvas"], json!([800, 600]));
        assert!(said["ms"].is_number());

        // An editor that is hidden has no keyboard, and the one that lost it goes first.
        at = queue.state().last;
        pane.frames(vec![frame(1, "a", false), frame(2, "s", true)]);
        pane.keyboard(Some((2, 0)));
        assert_eq!(told(at), is(&[(4, "a"), (8, "a"), (3, "s"), (7, "s")]));
        at = queue.state().last;
        pane.keyboard(None);
        assert_eq!(told(at), is(&[(8, "s")]));

        // These are of no editor, so their words are looked at.
        let told = |since: u64| {
            let (body, mut out) = (queue.next(since, Duration::ZERO, 256), vec![]);
            plan::fields(&body, |key, _, e| if key == 10 {
                let mut kind = 0;
                plan::fields(e, |key, value, _| if key == 16 { kind = value }).unwrap();
                out.push((kind, String::from_utf8(part(e, 4).unwrap_or_default().to_vec()).unwrap()));
            }).unwrap();
            out
        };
        at = queue.state().last;
        for title in [Some("Board Setup"), Some("Board Setup"), Some("Export"), None, None] { pane.dialog(title) }
        let of_system = pane.system_dialogs();
        of_system("Open", true);
        of_system("Open", false);
        pane.quits(true);
        assert_eq!(told(at), is(&[(10, "Board Setup"), (11, "Board Setup"), (10, "Export"), (11, "Export"), (10, "Open"), (11, "Open"), (31, "host")]));
        // A pane that goes takes its dialog with it.
        pane.dialog(Some("Print"));
        at = queue.state().last;
        drop(pane);
        assert_eq!(told(at)[0], (11, "Print".into()));
        drop(queue);
        of_system("Open", true);
    }

    #[test]
    fn agents_hear_of_their_edits_and_the_plan_once() {
        let queue = Arc::new(Queue::default());
        let one = Teller::new(queue.clone());
        let two = one.beside();
        let told = |since: u64| -> Vec<(u64, Value)> {
            let (body, mut out) = (queue.next(since, Duration::ZERO, 256), vec![]);
            plan::fields(&body, |key, _, e| if key == 10 {
                let mut kind = 0;
                plan::fields(e, |key, value, _| if key == 16 { kind = value }).unwrap();
                out.push((kind, serde_json::from_slice(part(e, 4).unwrap()).unwrap()));
            }).unwrap();
            out
        };
        let notice = |item: &str| json!({"actor": "agent:a", "kind": "deferred", "item": item, "revision": 4});
        one.noticed(7, "pcb", vec![]);
        one.noticed(7, "pcb", vec![notice("u")]);
        two.noticed(7, "pcb", vec![notice("u")]);
        two.noticed(7, "pcb", vec![notice("u"), notice("v")]);
        let is = |item: &str| (21, json!({"kind": "deferred", "actor": "agent:a", "doc": "pcb", "details": {"item": item, "outcome": "deferred", "seq": 4}}));
        assert_eq!(told(0), [is("u"), is("v")]);

        let tmp = tempfile::tempdir().unwrap();
        let board = tmp.path().join("b.kicad_pcb");
        let at = queue.state().last;
        let mut time = SystemTime::now();
        let mut write = |text: &str| {
            let file = board.with_extension("kicad_plan");
            std::fs::write(&file, text).unwrap();
            time += Duration::from_secs(2);
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        };
        let entry = |n: u64| json!({"revision": n, "actor": "agent:p", "op": "add", "items": ["c1"], "at": "now"});
        one.plan(&board);
        write(&json!({"revision": 2, "history": [entry(1), entry(2)]}).to_string());
        one.plan(&board);
        two.plan(&board);
        let of = |n: u64| (22, json!({"board": board.display().to_string(), "revision": n, "actor": "agent:p", "op": "add", "items": ["c1"]}));
        assert_eq!(told(at), [of(1), of(2)]);
        // Half written, then whole.
        write("{");
        one.plan(&board);
        write(&json!({"revision": 3, "history": [entry(2), entry(3)]}).to_string());
        one.plan(&board);
        assert_eq!(told(at + 2), [of(3)]);
        std::fs::remove_file(board.with_extension("kicad_plan")).unwrap();
        one.plan(&board);
        assert_eq!((told(at + 3).len(), &told(at + 3)[0].1["revision"]), (1, &json!(0)));
    }

    #[test]
    fn an_edit_is_told_once_though_two_panes_show_it() {
        let queue = Arc::new(Queue::default());
        let one = Teller::new(queue.clone());
        let two = one.beside();
        assert_eq!((one.news(7, 3), two.news(7, 3)), (None, None));
        // Nobody listens yet.
        assert_eq!(one.news(7, 4), None);
        queue.next(0, Duration::ZERO, 1);
        assert_eq!((one.news(7, 6), two.news(7, 6), two.news(7, 5)), (Some(4), None, None));
        assert_eq!(two.news(7, 7), Some(6));
        one.edited("pcb", &json!([{ "revision": 5, "actor": "", "label": "Rotate", "created": [], "modified": ["u"], "deleted": [], "rebased": false, "undo": true, "nets": ["GND"] }]));
        let body = queue.next(0, Duration::ZERO, 9);
        assert_eq!(read(&body).0, [(1, 20, String::new())]);
        let told: Value = serde_json::from_slice(part(part(&body, 1).unwrap(), 4).unwrap()).unwrap();
        assert_eq!(told, json!({ "seq": 5, "doc": "pcb", "actor": "", "description": "Rotate", "created": [], "modified": ["u"], "deleted": [], "rebased": false, "undo": true }));
        // Those of large boards are looked up on another thread, and told of in the order they were made in.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        one.edits().later(move |e| { wait.recv().unwrap(); e.edited("pcb", &json!([{ "revision": 6 }, { "revision": 7 }])) });
        two.edits().later(|e| e.edited("pcb", &json!([{ "revision": 8 }])));
        assert!(read(&queue.next(1, Duration::ZERO, 9)).0.is_empty(), "nobody waited for the first");
        go.send(()).unwrap();
        let mut seen = vec![];
        while seen.len() < 3 {
            let body = queue.next(1 + seen.len() as u64, Duration::from_secs(5), 1);
            assert!(!read(&body).0.is_empty(), "{seen:?}");
            let told: Value = serde_json::from_slice(part(part(&body, 1).unwrap(), 4).unwrap()).unwrap();
            seen.push(told["seq"].as_u64().unwrap());
        }
        assert_eq!(seen, [6, 7, 8]);
    }

    #[test]
    fn old_events_are_dropped_and_said_to_be() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        (0..KEPT + 5).for_each(|_| pane.notice("{}"));
        let (events, next, lost) = read(&queue.next(0, Duration::ZERO, 2));
        assert_eq!((events[0].0, events[0].1, next, lost), (6, 29, 7, true));
        assert!(!read(&queue.next(5, Duration::ZERO, 2)).2);
    }

    #[test]
    fn a_poll_waits_for_the_next_event_or_the_end() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        assert!(!pane.heard());
        let poll = |since: u8| {
            let queue = queue.clone();
            std::thread::spawn(move || answer(&ask(NEXT, &[8, since, 16, 0xa0, 0x9c, 1]), &queue))
        };
        let waiting = poll(0);
        while !pane.heard() { std::thread::sleep(Duration::from_millis(1)) }
        pane.chosen(&frame(1, "a", true), &Names { references: vec!["U3".into()], nets: vec![], pins: vec!["U3.4".into()] });
        let reply = waiting.join().unwrap();
        let body = part(part(&reply, 3).unwrap(), 2).unwrap();
        assert_eq!(read(body).0, [(1, 14, "a".into())]);
        let chosen = part(part(body, 1).unwrap(), 5).unwrap();
        assert_eq!((part(chosen, 1), part(chosen, 3)), (Some(&b"U3"[..]), Some(&b"U3.4"[..])));
        let waiting = poll(1);
        queue.shut();
        assert_eq!(read(part(part(&waiting.join().unwrap(), 3).unwrap(), 2).unwrap()), (vec![], 1, false));
    }

    #[test]
    fn the_events_socket_serves_little_else() {
        let queue = Queue::default();
        let status = |request: &[u8]| part(&answer(request, &queue), 2).unwrap()[1];
        assert_eq!(status(&ask(GEOMETRY, &[])), 1);
        assert_eq!(status(&ask(progress::CANCEL, &[])), 3);
        assert_eq!(status(&ask(FRAMES, &[])), 5);
        assert_eq!(status(b"\x07"), 3);
        assert_eq!(status(&ask(NEXT, &[8])), 3);
    }

    #[test]
    fn checks_done_follows_progress_and_encodes_all_fields() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        let pcb = frame(1, "board", true);
        let job = pane.job(Some(pcb.clone()), "Running DRC", true);
        let id = job.id();
        assert_eq!(id, 1);
        assert!(queue.cancel(id));
        assert!(!job.keep());
        drop(job);
        pane.checks_done(
            Some(&pcb),
            &Checks {
                kind: 1,
                errors: 2,
                warnings: 3,
                exclusions: 1,
                unconnected: 4,
                cancelled: true,
                progress_id: id,
                document_modified: true,
                error: "stopped".into(),
            },
        );
        let body = queue.next(0, Duration::ZERO, 16);
        let (events, next, lost) = read(&body);
        assert_eq!((next, lost), (3, false));
        let kinds: Vec<u64> = events.iter().map(|e| e.1).collect();
        assert_eq!(kinds, [24, 24, 27]);
        let mut last_ev = Vec::new();
        plan::fields(&body, |key, _, data| if key == 10 { last_ev = data.to_vec() }).unwrap();
        let checks = part(&last_ev, 9).unwrap();
        assert_eq!(crate::engine::agents::number(checks, 1), 1);
        assert_eq!(crate::engine::agents::number(checks, 2), 2);
        assert_eq!(crate::engine::agents::number(checks, 3), 3);
        assert_eq!(crate::engine::agents::number(checks, 4), 1);
        assert_eq!(crate::engine::agents::number(checks, 5), 4);
        assert_eq!(crate::engine::agents::number(checks, 6), 1);
        assert_eq!(crate::engine::agents::number(checks, 7), id);
        assert_eq!(crate::engine::agents::number(checks, 8), 1);
        assert_eq!(part(checks, 9).unwrap(), b"stopped");
    }

    #[test]
    fn get_frames_reports_canvas_idle_aging_and_tool_state() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        pane.frames(vec![frame(1, "board", true), frame(2, "sheet", false)]);

        let frames_of = |body: &[u8]| -> Vec<Vec<u8>> {
            let mut out = vec![];
            plan::fields(body, |key, _, data| if key == 10 { out.push(data.to_vec()) }).unwrap();
            out
        };

        // Fresh frames before any canvas input both report u64::MAX and tool_busy = false.
        let t0 = Instant::now();
        let fresh = frames_of(&queue.frames_at(t0));
        assert_eq!(fresh.len(), 2);
        assert_eq!(crate::engine::agents::number(&fresh[0], 14), u64::MAX);
        assert_eq!(crate::engine::agents::number(&fresh[1], 14), u64::MAX);
        assert_eq!(crate::engine::agents::number(&fresh[0], 15), 0);
        assert_eq!(part(&fresh[0], 16), None);

        // Click only PCB + active tool: PCB ages monotonically across polls while untouched schematic stays u64::MAX.
        pane.canvas_input(1, t0);
        pane.tool_state(1, true, "Route");
        let poll1 = frames_of(&queue.frames_at(t0 + Duration::from_millis(120)));
        let poll2 = frames_of(&queue.frames_at(t0 + Duration::from_millis(650)));
        assert_eq!(crate::engine::agents::number(&poll1[0], 14), 120);
        assert_eq!(crate::engine::agents::number(&poll2[0], 14), 650);
        assert_eq!(crate::engine::agents::number(&poll1[1], 14), u64::MAX);
        assert_eq!(crate::engine::agents::number(&poll2[1], 14), u64::MAX);
        assert_eq!(crate::engine::agents::number(&poll1[0], 15), 1);
        assert_eq!(part(&poll1[0], 16).unwrap(), b"Route");

        // NextEvents captures the frame's age and tool state at emission time (even if read later).
        let before_sel = read(&queue.next(0, Duration::ZERO, 64)).1;
        pane.chosen_at(&frame(1, "board", true), &Names { references: vec!["R1".into()], ..Default::default() }, t0 + Duration::from_millis(120));
        let sel_body = queue.next(before_sel, Duration::ZERO, 16);
        let sel_ev = part(&sel_body, 1).unwrap();
        let sel_frame = part(sel_ev, 3).unwrap();
        assert_eq!(crate::engine::agents::number(sel_frame, 14), 120);
        assert_eq!(crate::engine::agents::number(sel_frame, 15), 1);
        assert_eq!(part(sel_frame, 16).unwrap(), b"Route");

        // Closing and reopening the PCB frame resets its input age to u64::MAX, clears tool state,
        // and drops its timestamp from active_inputs() so untouched frames can run checks immediately.
        pane.frames(vec![frame(2, "sheet", true)]);
        assert_eq!(pane.active_inputs(), vec![None]);
        pane.frames(vec![frame(1, "board", true), frame(2, "sheet", false)]);
        let reopened = frames_of(&queue.frames_at(t0 + Duration::from_millis(900)));
        assert_eq!(crate::engine::agents::number(&reopened[0], 14), u64::MAX);
        assert_eq!(crate::engine::agents::number(&reopened[0], 15), 0);
        assert_eq!(part(&reopened[0], 16), None);
    }

    #[test]
    fn split_pane_progress_reports_originating_pane_idle_age() {
        let queue = Arc::new(Queue::default());
        let a = Teller::new(queue.clone());
        let b = a.beside();
        let pcb = frame(1, "board", true);
        a.frames(vec![pcb.clone()]);
        b.frames(vec![pcb.clone()]);

        // Leave pane A untouched (u64::MAX), click only pane B, then start a job in pane B.
        b.canvas_input(1, Instant::now());
        b.tool_state(1, true, "Route");
        let before = read(&queue.next(0, Duration::ZERO, 64)).1;
        let job = b.job(Some(pcb), "Export PDF", true);
        drop(job);

        let body = queue.next(before, Duration::ZERO, 16);
        let mut events = vec![];
        plan::fields(&body, |key, _, data| if key == 10 { events.push(data.to_vec()) }).unwrap();
        assert_eq!(events.len(), 2);
        for ev in &events {
            let ev_frame = part(ev, 3).unwrap();
            let ago = crate::engine::agents::number(ev_frame, 14);
            assert!(ago < 5_000, "expected B's recent click age, got {ago} (A's u64::MAX)");
            assert_eq!(crate::engine::agents::number(ev_frame, 15), 1);
            assert_eq!(part(ev_frame, 16).unwrap(), b"Route");
        }
    }

    /// The idle time, whether a tool is busy, and its name, of each event after `since`.
    fn activity(queue: &Queue, since: u64) -> Vec<(u64, u64, String)> {
        let mut out = vec![];
        plan::fields(&queue.next(since, Duration::ZERO, 64), |key, _, data| if key == 10 {
            let f = part(data, 3).unwrap();
            let number = |n| crate::engine::agents::number(f, n);
            out.push((number(14), number(15), String::from_utf8(part(f, 16).unwrap_or_default().to_vec()).unwrap()));
        }).unwrap();
        out
    }

    #[test]
    fn a_document_that_was_left_has_no_tool_or_idle_time() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        pane.frames(vec![frame(2, "a", true)]);
        pane.canvas_input(2, Instant::now());
        let job = pane.job(Some(frame(2, "a", true)), "ERC", true);
        pane.tool_state(2, true, "Wire");
        let since = queue.state().last;
        pane.frames(vec![frame(2, "b", true)]);
        // The editor is the same one, now with another title and document.
        let told = activity(&queue, since);
        assert!(told.len() == 2 && told.iter().all(|t| t.0 < 5_000 && t.1 == 1 && t.2 == "Wire"), "{told:?}");
        let since = queue.state().last;
        drop(job);
        assert_eq!(activity(&queue, since), [(u64::MAX, 0, String::new())]);
        // Back at it, what is known counts again.
        pane.frames(vec![frame(2, "a", true)]);
        let since = queue.state().last;
        drop(pane.job(Some(frame(2, "a", true)), "ERC", true));
        assert!(activity(&queue, since).iter().all(|t| t.1 == 1));
    }

    #[test]
    fn a_comment_is_about_the_pane_it_was_made_in() {
        let queue = Arc::new(Queue::default());
        let (a, b) = (Teller::new(queue.clone()), Teller::new(queue.clone()));
        for pane in [&a, &b] { pane.frames(vec![frame(1, "board", true)]) }
        b.canvas_input(1, Instant::now());
        b.tool_state(1, true, "Route");
        let since = queue.state().last;
        for pane in [&a, &b] { queue.comment(Some(pane.pane()), &frame(1, "board", true), "", &[], &[]); }
        let told = activity(&queue, since);
        assert_eq!(told[0], (u64::MAX, 0, String::new()));
        assert!(told[1].0 < 5_000 && told[1].1 == 1 && told[1].2 == "Route");
    }

    #[test]
    fn two_gerber_views_are_told_apart() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        pane.frames(vec![frame(7, "top", true)]);
        pane.frames(vec![frame(7, "top", true), frame(7, "bottom", true)]);
        pane.frames(vec![frame(7, "bottom", true)]);
        let told: Vec<_> = read(&queue.next(0, Duration::ZERO, 64)).0.into_iter().map(|e| (e.1, e.2)).collect();
        assert_eq!(told, [(1, "top"), (3, "top"), (1, "bottom"), (3, "bottom"), (2, "top")].map(|(kind, title)| (kind, title.to_owned())));
    }

    #[test]
    fn theme_changed_updates_get_frames_and_emits_event_each_time() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        assert_eq!(crate::engine::agents::number(&queue.frames(), 8), 0);

        pane.theme_changed(2, "dark");
        pane.theme_changed(2, "dark");
        assert_eq!(crate::engine::agents::number(&queue.frames(), 8), 2);
        let body = queue.next(0, Duration::ZERO, 16);
        let (events, next, _) = read(&body);
        assert_eq!(events, [(1, 17, String::new()), (2, 17, String::new())]);
        let mut details = Vec::new();
        plan::fields(&body, |k, _, data| if k == 10 {
            details.push(String::from_utf8_lossy(part(data, 4).unwrap_or_default()).into_owned());
        });
        assert_eq!(details, ["dark", "dark"]);

        pane.theme_changed(0, "kicad");
        assert_eq!(crate::engine::agents::number(&queue.frames(), 8), 0);
        let body = queue.next(next, Duration::ZERO, 16);
        let (events, _, _) = read(&body);
        assert_eq!(events, [(3, 17, String::new())]);
        assert_eq!(part(part(&body, 1).unwrap(), 4), Some(&b"kicad"[..]));
    }

    #[test]
    fn reserved_key_forwards_only_when_host_listens_or_configured() {
        let queue = Arc::new(Queue::default());
        let pane = Teller::new(queue.clone());
        let pcb = frame(1, "board", true);
        pane.frames(vec![pcb.clone()]);
        let (ctrl, plat) = (cfg!(not(target_os = "macos")), cfg!(target_os = "macos"));
        // Standalone (no poll, no SetReservedKeys): Ctrl+K / Cmd+K is not intercepted.
        assert!(!pane.forward_reserved_key(Some(&pcb), "k", ctrl, false, false, plat));
        // Once a host polls NextEvents, default Ctrl+K (index 0) is intercepted and emitted as ET_RESERVED_KEY (30).
        let before = read(&queue.next(0, Duration::ZERO, 64)).1;
        assert!(pane.forward_reserved_key(Some(&pcb), "k", ctrl, false, false, plat));
        let body = queue.next(before, Duration::ZERO, 16);
        let ev = part(&body, 1).unwrap();
        assert_eq!(crate::engine::agents::number(ev, 2), 30);
        let rk = part(ev, 11).unwrap();
        assert_eq!(crate::engine::agents::number(rk, 1), 0);
        assert_eq!(crate::engine::agents::number(rk, 2), u64::from(b'K'));
        assert_eq!(crate::engine::agents::number(rk, 3), u64::from(keys::MOD_CONTROL));
        assert_eq!(part(rk, 5).unwrap(), b"Ctrl+K");
        // Physical Control matches RawCtrl+K on every platform (aliased to Ctrl+K outside macOS).
        queue.set_reserved_keys(&["RawCtrl+K".into()]).unwrap();
        assert!(pane.forward_reserved_key(Some(&pcb), "k", true, false, false, false));
    }

    #[test]
    fn frame_registration_order_survives_visibility_updates() {
        let queue = Arc::new(Queue::default());
        let pane_a = Teller::new(queue.clone());
        let pane_b = Teller::new(queue.clone());
        // Register A's SCH, then B's PCB, then add A's PCB: B's PCB stays ahead of A's PCB.
        pane_a.frames(vec![frame(2, "sch_a", true)]);
        pane_b.frames(vec![frame(1, "board_b", true)]);
        pane_a.frames(vec![frame(1, "board_a", true), frame(2, "sch_a", true)]);
        assert_eq!(pane_a.first_pane_for(1), Some(pane_b.pane_id()));

        let titles = || {
            let mut out = Vec::new();
            plan::fields(&queue.frames(), |key, _, data| {
                if key == 10 {
                    out.push(String::from_utf8_lossy(part(data, 3).unwrap_or_default()).into_owned());
                }
            })
            .unwrap();
            out
        };
        assert_eq!(titles(), ["sch_a", "board_b", "board_a"]);

        // Hiding B updates B's frame in place without moving A ahead of B.
        pane_b.frames(vec![frame(1, "board_b", false)]);
        assert_eq!(titles(), ["sch_a", "board_b", "board_a"]);
        assert_eq!(pane_a.first_pane_for(1), Some(pane_b.pane_id()));
    }

    #[test]
    fn gerbview_entities_sharing_same_document_stay_distinct_in_frames_and_events() {
        let queue = Arc::new(Queue::default());
        let main = Teller::new(queue.clone());
        let g = |id: u64, doc: &str, title: &str, shown: bool, files: &[&str]| Frame {
            kind: GERBVIEW,
            document: doc.into(),
            title: title.into(),
            modified: false,
            shown,
            files: files.iter().map(|s| (*s).into()).collect(),
            guest_id: id,
        };
        let b_plain = g(202, "/p/b.gbr", "b.gbr", true, &["/p/b.gbr"]);
        // Initial: parked A (101) and shown B (202).
        main.frames(vec![
            g(101, "/p/a.gbr", "a.gbr", false, &["/p/a.gbr"]),
            b_plain.clone(),
        ]);
        let after_open = read(&queue.next(0, Duration::ZERO, 64)).1;

        // OpenGerbers([b.gbr, drill.drl], show=false) replaces parked A's path with b.gbr:
        // both entries survive in GetFrames with distinct files.
        let b_with_drill_hidden = g(101, "/p/b.gbr", "b.gbr", false, &["/p/b.gbr", "/p/drill.drl"]);
        main.frames(vec![b_with_drill_hidden.clone(), b_plain.clone()]);
        let mut frame_files: Vec<Vec<String>> = Vec::new();
        plan::fields(&queue.frames(), |key, _, data| {
            if key == 10 {
                let mut files = Vec::new();
                let _ = plan::fields(data, |k, _, d| if k == (13 << 3) | 2 {
                    files.push(String::from_utf8_lossy(d).into_owned());
                });
                frame_files.push(files);
            }
        }).unwrap();
        assert_eq!(frame_files, vec![vec!["/p/b.gbr", "/p/drill.drl"], vec!["/p/b.gbr"]]);
        let after_replace = read(&queue.next(after_open, Duration::ZERO, 64)).1;

        // Showing the hidden B+drill entity emits exactly one Shown event (not two).
        let b_with_drill_shown = g(101, "/p/b.gbr", "b.gbr", true, &["/p/b.gbr", "/p/drill.drl"]);
        main.frames(vec![b_with_drill_shown, b_plain.clone()]);
        let (evs, after_show, _) = read(&queue.next(after_replace, Duration::ZERO, 64));
        assert_eq!(evs.iter().filter(|e| e.1 == Kind::Shown as u64).count(), 1);

        // Closing the first entity while the second remains emits exactly one Closed event.
        main.frames(vec![b_plain]);
        let (evs, _, _) = read(&queue.next(after_show, Duration::ZERO, 64));
        assert_eq!(evs.iter().filter(|e| e.1 == Kind::Closed as u64).count(), 1);
    }

    #[test]
    fn marker_clicked_encodes_host_ref_and_drc_marker_events() {
        let queue = Arc::new(Queue::default());
        let teller = Teller::new(queue.clone());
        let pcb = Frame {
            kind: 1,
            document: "/p/board.kicad_pcb".into(),
            title: "board — PCB Editor".into(),
            modified: false,
            shown: true,
            files: vec![],
            guest_id: 0,
        };
        let seq1 = teller.marker_clicked(Some(&pcb), "review", "f-9", None);
        let drc_bytes = checks::encode_marker(&json!({
            "type": "clearance",
            "severity": "error",
            "message": "Clearance",
            "x_nm": 1000,
            "y_nm": 2000,
        }));
        let seq2 = teller.marker_clicked(Some(&pcb), "", "", Some(&drc_bytes));
        assert!(seq2 > seq1);

        let body = queue.next(0, Duration::ZERO, 16);
        let mut raw_events = vec![];
        plan::fields(&body, |k, _, d| if k == 10 { raw_events.push(d.to_vec()) }).unwrap();
        assert_eq!(raw_events.len(), 2);

        assert_eq!(crate::engine::agents::number(&raw_events[0], 2), Kind::MarkerClicked as u64);
        let href = part(&raw_events[0], 8).unwrap();
        assert_eq!(part(href, 1).unwrap(), b"review");
        assert_eq!(part(href, 2).unwrap(), b"f-9");
        assert!(part(&raw_events[0], 10).is_none());

        assert_eq!(crate::engine::agents::number(&raw_events[1], 2), Kind::MarkerClicked as u64);
        assert!(part(&raw_events[1], 8).is_none());
        let dm = part(&raw_events[1], 10).unwrap();
        assert_eq!(part(dm, 1).unwrap(), b"clearance");
        assert_eq!(part(dm, 2).unwrap(), b"error");
    }
}
