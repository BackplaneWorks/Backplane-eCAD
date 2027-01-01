//! Backplane (PATCH.md): when the renderers' `KeptVertices` give a page of vertices back, and which one takes new ones.
//!
//! A place in a page is written once, so what an edit replaces leaves a hole there. Counts are of vertices, 16 bytes each.

/// Vertices in a page. A path with more has a page to itself.
pub(crate) const PAGE: u64 = 1 << 20;

/// What of a page is taken: up to `used`, of which `live` are still drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fill {
    pub size: u64,
    pub used: u64,
    pub live: u64,
}

impl Fill {
    /// Nothing in it is drawn any more, or most of a half-full one is not: what still is gets written again elsewhere.
    /// That copies less than the page has had thrown away since it was made, however often it happens.
    pub fn spent(&self) -> bool {
        self.live == 0 || (self.used > PAGE / 2 && self.used > 2 * self.live)
    }
}

/// The page that has room for `count`: the `last` one made, or else the first. Without a look at the others, each path
/// that did not fit the last page began a new one, and the room left in those before was never used.
pub(crate) fn with_room(last: usize, count: u64, pages: impl Iterator<Item = Option<Fill>> + Clone) -> Option<usize> {
    let fits = |page: &Option<Fill>| page.is_some_and(|page| page.size - page.used >= count);
    if pages.clone().nth(last).as_ref().is_some_and(fits) {
        return Some(last);
    }
    pages.enumerate().find(|(_, page)| fits(page)).map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A board of `paths` paths whose vertices are all replaced `edits` times, `at_once` paths at a time, as `KeptVertices` keeps them.
    fn most_held(paths: usize, count: u64, edits: usize, at_once: usize) -> u64 {
        let mut pages: Vec<Option<Fill>> = Vec::new();
        let (mut last, mut most, mut rewritten) = (0, 0, 0);
        let mut at: Vec<Option<usize>> = vec![None; paths];
        for step in 0..edits * paths.div_ceil(at_once) + 1 {
            if step > 0 {
                let from = (step - 1) * at_once % paths;
                for at in &mut at[from..(from + at_once).min(paths)] {
                    pages[at.take().unwrap()].as_mut().unwrap().live -= count;
                }
            }
            for (i, page) in pages.iter_mut().enumerate() {
                if page.is_some_and(|page| page.spent()) {
                    rewritten += page.unwrap().live;
                    *page = None;
                    at.iter_mut().filter(|at| **at == Some(i)).for_each(|at| *at = None);
                }
            }
            for at in at.iter_mut().filter(|at| at.is_none()) {
                let i = with_room(last, count, pages.iter().copied()).unwrap_or_else(|| {
                    let free = pages.iter().position(Option::is_none).unwrap_or(pages.len());
                    if free == pages.len() {
                        pages.push(None);
                    }
                    pages[free] = Some(Fill { size: count.max(PAGE), used: 0, live: 0 });
                    last = free;
                    free
                });
                let page = pages[i].as_mut().unwrap();
                page.used += count;
                page.live += count;
                *at = Some(i);
            }
            most = most.max(pages.iter().flatten().map(|page| page.size).sum());
        }
        assert!(rewritten <= (edits + 1) as u64 * paths as u64 * count, "{rewritten} vertices written again");
        most
    }

    #[test]
    fn edits_do_not_pile_pages_up() {
        for (paths, count) in [(400, 10_000), (40, 100_000), (6, 700_000), (3, 3_000_000)] {
            let board = paths as u64 * count;
            for at_once in [1, paths / 3, paths] {
                let most = most_held(paths, count, 12, at_once);
                assert!(most <= 2 * board + 2 * PAGE, "{most} held for a board of {board}, {at_once} paths an edit");
            }
        }
    }

    #[test]
    fn a_small_path_goes_behind_others_when_the_last_page_is_full() {
        let page = |used| Some(Fill { size: PAGE, used, live: used });
        assert_eq!(with_room(2, 100, [page(10), None, page(PAGE)].into_iter()), Some(0));
        assert_eq!(with_room(2, 100, [page(10), None, page(50)].into_iter()), Some(2));
        assert_eq!(with_room(0, 100, [page(PAGE), None].into_iter()), None);
        assert_eq!(with_room(0, 100, std::iter::empty()), None);
    }
}
