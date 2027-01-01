//! A set that knows when it was last changed, so that who drew or published it can tell at once that it still holds.

use std::{
    collections::{BTreeSet, HashSet},
    iter::FromIterator,
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// A shared collection with a number for its content. Two with the same `rev` hold the same, wherever they are; the
/// reverse does not follow. A copy costs nothing until one of the two is changed.
#[derive(Clone)]
pub struct Tracked<S> {
    held: Arc<S>,
    rev: u64,
}

/// Never given twice in a run of the program. 0 is what is empty from the start.
fn next() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

impl<S> Tracked<S> {
    pub fn new(held: S) -> Self {
        Self { held: Arc::new(held), rev: next() }
    }
    /// Changes whenever the content may have.
    pub fn rev(&self) -> u64 {
        self.rev
    }
}
impl<S: Default> Default for Tracked<S> {
    fn default() -> Self {
        Self { held: Arc::default(), rev: 0 }
    }
}
impl<S> Deref for Tracked<S> {
    type Target = S;
    fn deref(&self) -> &S {
        &self.held
    }
}
/// Whoever asks to change it is taken to have done so.
impl<S: Clone> DerefMut for Tracked<S> {
    fn deref_mut(&mut self) -> &mut S {
        self.rev = next();
        Arc::make_mut(&mut self.held)
    }
}
impl From<BTreeSet<u64>> for Tracked<BTreeSet<u64>> {
    fn from(held: BTreeSet<u64>) -> Self {
        Self::new(held)
    }
}
impl<H> From<HashSet<u64, H>> for Tracked<HashSet<u64, H>> {
    fn from(held: HashSet<u64, H>) -> Self {
        Self::new(held)
    }
}
impl From<Vec<u64>> for Tracked<Vec<u64>> {
    fn from(held: Vec<u64>) -> Self {
        Self::new(held)
    }
}
impl<S: FromIterator<u64>, const N: usize> From<[u64; N]> for Tracked<S> {
    fn from(ids: [u64; N]) -> Self {
        ids.into_iter().collect()
    }
}
impl<S: FromIterator<u64>> FromIterator<u64> for Tracked<S> {
    fn from_iter<I: IntoIterator<Item = u64>>(ids: I) -> Self {
        Self::new(ids.into_iter().collect())
    }
}
impl<'a, S> IntoIterator for &'a Tracked<S>
where
    &'a S: IntoIterator,
{
    type Item = <&'a S as IntoIterator>::Item;
    type IntoIter = <&'a S as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        (&*self.held).into_iter()
    }
}
impl<S: Clone + IntoIterator> IntoIterator for Tracked<S> {
    type Item = S::Item;
    type IntoIter = S::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        Arc::unwrap_or_clone(self.held).into_iter()
    }
}
impl<S: PartialEq> PartialEq for Tracked<S> {
    fn eq(&self, other: &Self) -> bool {
        self.rev == other.rev || Arc::ptr_eq(&self.held, &other.held) || self.held == other.held
    }
}
impl<S: Eq> Eq for Tracked<S> {}
impl<S: std::fmt::Debug> std::fmt::Debug for Tracked<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.held.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, Tracked};
    use core::prelude::v1::test;

    #[test]
    fn every_change_gives_another_number_and_reading_gives_none() {
        let mut a: Tracked<BTreeSet<u64>> = Tracked::default();
        assert_eq!(a.rev(), Tracked::<BTreeSet<u64>>::default().rev());
        let empty = a.rev();
        a.insert(1);
        let one = a.rev();
        assert_ne!(one, empty);
        assert!(a.contains(&1) && a.len() == 1 && (&a).into_iter().eq([&1]));
        assert_eq!(a.rev(), one);
        a = [1, 2].into();
        let two = a.rev();
        assert!(two != one);
        a.clear();
        assert!(a.rev() != two && a.is_empty());
    }
    #[test]
    fn a_copy_shares_until_one_is_changed() {
        let a: Tracked<BTreeSet<u64>> = [1, 2].into();
        let mut b = a.clone();
        assert!(a.rev() == b.rev() && std::ptr::eq(&*a, &*b));
        b.remove(&2);
        assert!(a.rev() != b.rev() && a.len() == 2 && b.len() == 1);
        assert!(a != b);
        b.insert(2);
        // The same again, though that is only seen by looking.
        assert!(a == b && a.rev() != b.rev());
    }
}
