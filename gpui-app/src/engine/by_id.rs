//! Where the item with a number is. The numbers that a document gives out follow each other, so a list does for a map,
//! and making it anew after an edit that put items elsewhere takes no hashing.
use crate::id_hash::IdMap;

const NONE: usize = usize::MAX;
/// Numbers up to this are given out one after the other. Others, such as those of items without an id, are rare.
const GIVEN: u64 = 1 << 40;

#[derive(Clone, Debug, Default)]
pub(super) struct ById {
    given: Vec<usize>,
    others: IdMap<u64, usize>,
}
impl ById {
    pub fn clear(&mut self) {
        self.given.clear();
        self.others.clear();
    }
    pub fn insert(&mut self, id: u64, at: usize) {
        if id >= GIVEN {
            self.others.insert(id, at);
            return;
        }
        let id = id as usize;
        if id >= self.given.len() {
            self.given.resize(id + 1, NONE);
        }
        self.given[id] = at;
    }
    pub fn get(&self, id: &u64) -> Option<&usize> {
        if *id >= GIVEN { self.others.get(id) } else { self.given.get(*id as usize).filter(|at| **at != NONE) }
    }
    pub fn contains_key(&self, id: &u64) -> bool {
        self.get(id).is_some()
    }
    /// Every number with its place.
    pub fn iter(&self) -> impl Iterator<Item = (u64, usize)> + '_ {
        let given = self.given.iter().enumerate().filter(|(_, at)| **at != NONE).map(|(id, at)| (id as u64, *at));
        given.chain(self.others.iter().map(|(id, at)| (*id, *at)))
    }
}
#[cfg(test)]
impl PartialEq for ById {
    fn eq(&self, other: &Self) -> bool {
        let all = |of: &Self| of.iter().collect::<std::collections::BTreeMap<_, _>>();
        all(self) == all(other)
    }
}

#[test]
fn a_list_finds_what_a_map_does() {
    let (mut list, mut map) = (ById::default(), std::collections::HashMap::new());
    for (at, id) in [5, 1, 900, 1 << 63, 1 << 63 | 7, 5, GIVEN - 1 - (GIVEN - 1000), 3].into_iter().enumerate() {
        list.insert(id, at);
        map.insert(id, at);
    }
    assert!([0, 1, 2, 3, 5, 899, 900, 999, 5000, 1 << 63, 1 << 63 | 8].iter().all(|id| list.get(id) == map.get(id)));
    assert_eq!(list.iter().count(), map.len());
    list.clear();
    assert!(!list.contains_key(&5) && list == ById::default());
}
