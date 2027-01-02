//! What dragging and routing look up on a board again and again: the items of a net, those of an id or a UUID, and the pads
//! about a place. Each is found once for a revision instead of by going through the whole board for every question. What the
//! text of a track or a via says is kept over an edit for all that the edit did not change.
use super::super::pair_ends::Net;
use super::super::track_drag::NetCopper;
use super::*;
use serde_json::json;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

type Uuid = (u64, u64);
/// A quick hash for UUIDs and for squares of a grid.
#[derive(Default)]
pub(in super::super) struct Plain(u64);
impl std::hash::Hasher for Plain {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.0 = self.0.rotate_left(8) ^ u64::from(*b));
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(32) ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn write_i64(&mut self, v: i64) {
        self.write_u64(v as u64);
    }
}
type Places = HashMap<Uuid, u32, std::hash::BuildHasherDefault<Plain>>;
/// The document, its revision, and the list of items that this is about.
type Key = (u64, u64, usize, usize);
pub(in super::super) type Shapes = (Vec<kicad_scene_Prim>, Vec<kicad_scene_Pt>);
/// The copper of nets, and whether the last layer was read as a whole for it.
type Coppers = HashMap<(String, bool), Arc<NetCopper>>;
/// The pads that are on the last copper layer. None for a board without any.
type Through = Option<HashSet<Uuid>>;
/// Where, how far about that, and on which layers.
type Place = ([i64; 2], i64, Vec<i32>);
/// The side of a square of the grid in nm.
const SQUARE: i64 = 1_000_000;

fn open<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One revision of a board. Items go by their place in the document's list, in the order of that.
pub(in super::super) struct Board {
    key: Key,
    /// All with a net, and the tracks, vias and pads without one.
    nets: HashMap<Box<str>, Vec<u32>>,
    /// Every item by its id, which the parts of a footprint share with it.
    ids: OnceLock<Vec<(u64, u32)>>,
    named: OnceLock<Places>,
    /// The pads by the squares that their boxes are in.
    pads: OnceLock<HashMap<[i64; 2], Vec<u32>>>,
    through: OnceLock<Arc<Through>>,
    shapes: OnceLock<Arc<Shapes>>,
    /// What was last found about places, for more than one question about the same.
    hits: Mutex<VecDeque<(Place, Arc<Vec<u32>>)>>,
    copper: Mutex<Coppers>,
    routed: Mutex<HashMap<String, Arc<Net>>>,
}
impl Board {
    fn new(doc: &Doc, key: Key) -> R<Self> {
        let mut nets: HashMap<&str, Vec<u32>> = HashMap::new();
        for (t, i) in doc.items.iter().zip(0..).filter(|(t, _)| t.net_len > 0 || matches!(t.kind, KB_ITEM_TRACK | KB_ITEM_VIA | KB_ITEM_PAD)) {
            nets.entry(doc.text_at(t.net_off, t.net_len)?).or_default().push(i);
        }
        let nets = nets.into_iter().map(|(name, list)| (name.into(), list)).collect();
        Ok(Self {
            key, nets, ids: OnceLock::new(), named: OnceLock::new(), pads: OnceLock::new(), through: OnceLock::new(), shapes: OnceLock::new(), hits: Mutex::default(), copper: Mutex::default(), routed: Mutex::default(),
        })
    }
    /// The items of a net, or those without one.
    pub(in super::super) fn of_net(&self, net: &str) -> &[u32] {
        self.nets.get(net).map_or(&[], |l| l)
    }
}

/// The settings of a project as they were last read, with the class of each net that was asked about.
struct Project {
    path: PathBuf,
    text: String,
    least_width: i64,
    classes: HashMap<String, Value>,
}

/// What the texts of tracks and vias say, by their UUIDs.
#[derive(Default)]
struct Texts {
    h: u64,
    /// The revision up to which changes were followed.
    rev: u64,
    known: HashMap<Uuid, Arc<sexpr::Sexpr>>,
}

#[derive(Default)]
pub(in super::super) struct Lookup {
    board: Mutex<Option<Arc<Board>>>,
    texts: Mutex<Texts>,
    project: Mutex<Option<Project>>,
}

impl Doc {
    /// This revision of the board.
    pub(in super::super) fn looked_up(&self) -> R<Arc<Board>> {
        let key = (self.h, self.rev, self.items.as_ptr() as usize, self.items.len());
        let mut board = open(&self.fans.3.board);
        if let Some(known) = board.as_ref().filter(|b| b.key == key) {
            return Ok(known.clone());
        }
        // The old one's memory first.
        *board = None;
        Ok(board.insert(Arc::new(Board::new(self, key)?)).clone())
    }
    /// `expression` for a track or a via, whose text is parsed only once until it changes.
    pub(in super::super) fn parsed_once(&self, t: Raw) -> R<Arc<sexpr::Sexpr>> {
        let id = (t.uuid_hi, t.uuid_lo);
        if id == (0, 0) || !matches!(t.kind, KB_ITEM_TRACK | KB_ITEM_VIA) {
            return self.expression(t).map(Arc::new);
        }
        let mut texts = open(&self.fans.3.texts);
        if (texts.h, texts.rev) != (self.h, self.rev) {
            let changed = if texts.h == self.h && texts.rev < self.rev { self.changed_since(texts.rev) } else { None };
            match changed {
                Some(ids) => ids.iter().for_each(|id| _ = texts.known.remove(id)),
                None => texts.known.clear(),
            }
            (texts.h, texts.rev) = (self.h, self.rev);
        }
        if let Some(known) = texts.known.get(&id) {
            return Ok(known.clone());
        }
        let new = Arc::new(self.expression(t)?);
        texts.known.insert(id, new.clone());
        Ok(new)
    }
    /// What changed after a revision, if the engine can name it all.
    fn changed_since(&self, rev: u64) -> Option<Vec<Uuid>> {
        let list: Value = json_result(|p, n, r| unsafe { api().kb_changes(self.h, rev, 4096, p, n, r) }).ok()?;
        let rows = list["changes"].as_array()?;
        if list["lost"] != false || rows.last()?["revision"] != list["revision"] || list["revision"].as_u64()? < self.rev {
            return None;
        }
        let mut out = vec![];
        for id in rows.iter().flat_map(|c| ["created", "modified", "deleted"].map(|k| &c[k])) {
            for id in id.as_array()? {
                out.push(uuid_words(id.as_str()?)?);
            }
        }
        // A section of the file is version 8 and may be about anything.
        out.iter().all(|id| id.0 >> 12 & 15 != 8 && id.0 != 0).then_some(out)
    }

    /// The items that have one of these ids, footprints with their parts. In order.
    pub(in super::super) fn of_ids<'a>(&self, ids: impl IntoIterator<Item = &'a u64>) -> R<Vec<u32>> {
        let board = self.looked_up()?;
        let all = board.ids.get_or_init(|| {
            let mut all: Vec<(u64, u32)> = self.ids.iter().zip(0..).map(|(id, i)| (*id, i)).collect();
            all.sort_unstable();
            all
        });
        let mut out = vec![];
        for id in ids {
            let from = all.partition_point(|n| n.0 < *id);
            out.extend(all[from..].iter().take_while(|n| n.0 == *id).map(|n| n.1));
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }
    /// Where the item with this UUID is.
    pub(in super::super) fn place_of(&self, id: Uuid) -> R<Option<u32>> {
        let all = || self.items.iter().zip(0..).map(|(t, i)| ((t.uuid_hi, t.uuid_lo), i)).filter(|(id, _)| *id != (0, 0)).collect();
        Ok(self.looked_up()?.named.get_or_init(all).get(&id).copied())
    }
    /// The pads whose boxes come within `reach` of a place, both in nm, and some about them. In order.
    pub(in super::super) fn pads_about(&self, at: [i64; 2], reach: i64) -> R<Vec<u32>> {
        let board = self.looked_up()?;
        let grid = board.pads.get_or_init(|| {
            let mut grid: HashMap<[i64; 2], Vec<u32>> = HashMap::new();
            for (t, i) in self.items.iter().zip(0..).filter(|t| t.0.kind == KB_ITEM_PAD) {
                for x in t.x0.div_euclid(SQUARE)..=t.x1.div_euclid(SQUARE) {
                    for y in t.y0.div_euclid(SQUARE)..=t.y1.div_euclid(SQUARE) {
                        grid.entry([x, y]).or_default().push(i);
                    }
                }
            }
            grid
        });
        let [x, y] = at.map(|v| (v - reach).div_euclid(SQUARE)..=(v + reach).div_euclid(SQUARE));
        let mut out: Vec<u32> = x.flat_map(|x| y.clone().map(move |y| [x, y])).filter_map(|s| grid.get(&s)).flatten().copied().collect();
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }
    /// What `kb_hit_test` finds within `reach` of a place on these layers, all in nm.
    pub(in super::super) fn hits_at(&self, at: [i64; 2], reach: i64, layers: &[i32]) -> R<Arc<Vec<u32>>> {
        let board = self.looked_up()?;
        let mut kept = open(&board.hits);
        if let Some(known) = kept.iter().find(|k| k.0.0 == at && k.0.1 == reach && k.0.2 == layers) {
            return Ok(known.1.clone());
        }
        let found = read(64, |p, n, want| unsafe { api().kb_hit_test(self.h, at[0], at[1], reach, layers.as_ptr(), layers.len(), p, n, want) })?;
        let found = Arc::new(found);
        if kept.len() > 31 {
            kept.pop_front();
        }
        kept.push_back(((at, reach, layers.to_vec()), found.clone()));
        Ok(found)
    }
    /// The pads on the last copper layer by `make`, which is asked once.
    pub(in super::super) fn through(&self, make: impl FnOnce() -> R<Through>) -> R<Arc<Through>> {
        let board = self.looked_up()?;
        if let Some(known) = board.through.get() {
            return Ok(known.clone());
        }
        let new = Arc::new(make()?);
        Ok(board.through.get_or_init(|| new).clone())
    }
    /// What the scene draws.
    pub(in super::super) fn shapes(&self) -> R<Arc<Shapes>> {
        let board = self.looked_up()?;
        if let Some(known) = board.shapes.get() {
            return Ok(known.clone());
        }
        // With too little room the engine is asked twice.
        let count = self.items.iter().map(|t| u64::from(t.first_prim) + u64::from(t.prim_count)).max().unwrap_or(0);
        let prims = read(count.max(1 << 16), |p, n, want| unsafe { api().kb_scene_prims(self.h, p, n, want) })?;
        let count = prims.iter().filter(|p| matches!(p.kind, KB_PRIM_POLYGON | KB_PRIM_POLYLINE)).map(|p| u64::from(p.first) + u64::from(p.count)).max().unwrap_or(0);
        let points = read(count.max(1 << 16), |p, n, want| unsafe { api().kb_scene_points(self.h, p, n, want) })?;
        Ok(board.shapes.get_or_init(|| Arc::new((prims, points))).clone())
    }
    /// The copper of a net, with the last layer read as a whole or not, made once.
    pub(in super::super) fn kept_copper(&self, net: &str, whole: bool, make: impl FnOnce() -> R<NetCopper>) -> R<Arc<NetCopper>> {
        let board = self.looked_up()?;
        let key = (net.to_owned(), whole);
        if let Some(known) = open(&board.copper).get(&key) {
            return Ok(known.clone());
        }
        let new = Arc::new(make()?);
        open(&board.copper).insert(key, new.clone());
        Ok(new)
    }
    /// A net as the router has it, made once.
    pub(in super::super) fn kept_net(&self, net: &str, make: impl FnOnce() -> R<Net>) -> R<Arc<Net>> {
        let board = self.looked_up()?;
        if let Some(known) = open(&board.routed).get(net) {
            return Ok(known.clone());
        }
        let new = Arc::new(make()?);
        open(&board.routed).insert(net.to_owned(), new.clone());
        Ok(new)
    }

    /// The least width of a track and the class of a net, by the project file at `path`, which says `text`.
    pub(in super::super) fn class_of(&self, path: PathBuf, text: &str, net: &str) -> R<(i64, Value)> {
        let mut kept = open(&self.fans.3.project);
        let known = match kept.take() {
            Some(p) if p.path == path && p.text == text => p,
            _ => {
                let set: Value = serde_json::from_str(text).unwrap_or_default();
                let least = set.pointer("/board/design_settings/rules/min_track_width").and_then(Value::as_f64).and_then(|w| units(w).ok());
                Project { path, text: text.to_owned(), least_width: least.unwrap_or(0), classes: HashMap::new() }
            }
        };
        let known = kept.insert(known);
        if let Some(class) = known.classes.get(net) {
            return Ok((known.least_width, class.clone()));
        }
        let class = dispatch("pcb.query_netclass", &json!({ "project": known.path, "net": net }))?;
        known.classes.insert(net.to_owned(), class.clone());
        Ok((known.least_width, class))
    }
}

#[cfg(test)]
#[path = "board_index_tests.rs"]
mod tests;
