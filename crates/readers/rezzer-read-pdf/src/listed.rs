// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the elements of the tag tree list as their content, looked up by number, page and
//! content stream. The parent tree says which element a number of a page or form has; this is
//! the other direction, and tells whether the two agree.

use std::collections::{HashMap, HashSet};

use pdfparts::{McidPlace, StructElem, StructTree};

/// The content lists of the elements asked for, each read once for the file.
#[derive(Default)]
pub(crate) struct Listed {
    elems: HashMap<usize, OfElem>,
    /// The element of the content that references put into a form, by form, number and page;
    /// `None` when two elements name the same.
    in_streams: Option<HashMap<InStream, Option<usize>>>,
}

/// An element with at most this many numbers is read where it is asked for: a paragraph has a
/// few, and a kept list for each paragraph of a file would take more than reading them again
/// (at most this many steps for an element on a page).
const SHORT: usize = 32;

type InStream = ((u32, u16), u32, u32);

struct OfElem {
    /// Each number with each of its pages, sorted.
    numbers: Vec<Entry>,
    /// All pages of the element, sorted.
    pages: Vec<u32>,
}

struct Entry {
    number: u32,
    page: Option<u32>,
    /// The place in the element's list, and the first one of the number on any page.
    place: u32,
    first: u32,
}

impl OfElem {
    fn of(e: &StructElem) -> OfElem {
        crate::work::add(e.mcids.len() as u64);
        // The tree has a bound on its entries far under `u32::MAX`.
        let entry = |(k, (number, at)): (usize, (u32, McidPlace))| {
            let place = u32::try_from(k).unwrap_or(u32::MAX);
            Entry {
                number,
                page: at.page,
                place,
                first: place,
            }
        };
        let mut numbers: Vec<Entry> = e.content().enumerate().map(entry).collect();
        numbers.sort_unstable_by_key(|n| (n.number, n.page, n.place));
        numbers.dedup_by_key(|n| (n.number, n.page));
        for same in numbers.chunk_by_mut(|a, b| a.number == b.number) {
            let first = same.iter().map(|n| n.place).min().unwrap_or(0);
            same.iter_mut().for_each(|n| n.first = first);
        }
        let of_content = numbers.iter().filter_map(|n| n.page);
        let mut pages: Vec<u32> = of_content.chain(e.page).collect();
        pages.sort_unstable();
        pages.dedup();
        OfElem { numbers, pages }
    }

    /// The entry of `number` on `page`.
    fn entry(&self, number: u32, page: u32) -> Option<&Entry> {
        let key = (number, Some(page));
        let at = self
            .numbers
            .binary_search_by_key(&key, |n| (n.number, n.page));
        self.numbers.get(at.ok()?)
    }

    /// An entry of `number`, whatever its page.
    fn any(&self, number: u32) -> Option<&Entry> {
        let at = self.numbers.partition_point(|n| n.number < number);
        self.numbers.get(at).filter(|n| n.number == number)
    }
}

impl Listed {
    fn of(&mut self, tree: &StructTree, elem: usize) -> Option<&OfElem> {
        let e = tree.elems.get(elem)?;
        Some(self.elems.entry(elem).or_insert_with(|| OfElem::of(e)))
    }

    /// Whether element `elem` lists `number` as its own content, on any page.
    pub(crate) fn lists(&mut self, tree: &StructTree, elem: usize, number: u32) -> bool {
        self.of(tree, elem)
            .is_some_and(|of| of.any(number).is_some())
    }

    /// Whether element `elem` has its content `number` on page `page`: by the places it lists
    /// for the number. One that does not list the number (the parent tree names an element
    /// around the content) is asked for any content there.
    pub(crate) fn on_page(
        &mut self,
        tree: &StructTree,
        elem: usize,
        number: u32,
        page: u32,
    ) -> bool {
        self.of(tree, elem).is_some_and(|of| {
            if of.any(number).is_some() {
                of.entry(number, page).is_some()
            } else {
                of.pages.binary_search(&page).is_ok()
            }
        })
    }

    /// Where element `elem` lists each of the `numbers` of page `page`: whether the entry is one
    /// of another page (it counts only when this page has none), and its place in the list. A
    /// list of at most [`SHORT`] numbers is read in place.
    pub(crate) fn places(
        &mut self,
        tree: &StructTree,
        elem: usize,
        numbers: &HashSet<u32>,
        page: u32,
    ) -> HashMap<u32, (bool, usize)> {
        let mut places = HashMap::new();
        let Some(e) = tree.elems.get(elem) else {
            return places;
        };
        if e.mcids.len() <= SHORT {
            crate::work::add(e.mcids.len() as u64);
            for (k, (number, at)) in e.content().enumerate() {
                if numbers.contains(&number) {
                    let entry = (at.page != Some(page), k);
                    let first = places.entry(number).or_insert(entry);
                    *first = entry.min(*first);
                }
            }
            return places;
        }
        crate::work::add(numbers.len() as u64);
        let Some(of) = self.of(tree, elem) else {
            return places;
        };
        for &number in numbers {
            let here = of.entry(number, page).map(|n| (false, n.place));
            let other = || of.any(number).map(|n| (true, n.first));
            if let Some((other, place)) = here.or_else(other) {
                places.insert(number, (other, place as usize));
            }
        }
        places
    }

    /// The one element with a reference to content `number` of form `stream` on page `page`.
    pub(crate) fn in_stream(
        &mut self,
        tree: &StructTree,
        stream: (u32, u16),
        number: u32,
        page: u32,
    ) -> Option<usize> {
        let all = self.in_streams.get_or_insert_with(|| {
            let mut all = HashMap::new();
            for (k, e) in tree.elems.iter().enumerate() {
                crate::work::add(e.mcids.len() as u64 + 1);
                for (m, at) in e.content() {
                    if let (Some(stream), Some(page)) = (at.stream, at.page) {
                        let one = all.entry((stream, m, page)).or_insert(Some(k));
                        *one = one.filter(|e| *e == k);
                    }
                }
            }
            all
        });
        all.get(&(stream, number, page)).copied().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list of [`SHORT`] numbers is read in place, one of more is kept; both give the same
    /// places. The entry of the page asked for counts, else the first one.
    #[test]
    fn a_short_list_is_read_in_place() {
        for (len, kept) in [(SHORT, 0), (SHORT + 1, 1)] {
            let on = |page| McidPlace {
                page: Some(page),
                stream: None,
            };
            let mut e = StructElem {
                page: Some(1),
                ..StructElem::default()
            };
            // Number 5 on pages 3, 2 and 3 again, 9 on page 2 only, then others.
            e.mcids = vec![5, 5, 5, 9];
            e.places = vec![(0, on(3)), (1, on(2)), (2, on(3)), (3, on(2))];
            e.mcids.extend((4..len).map(|k| 100 + k as u32));
            let tree = StructTree {
                elems: vec![e],
                roots: vec![0],
            };
            let mut listed = Listed::default();
            let numbers = HashSet::from([5, 9, 7]);
            let mut at = |page| {
                let places = listed.places(&tree, 0, &numbers, page);
                [5, 9, 7].map(|n| places.get(&n).copied())
            };
            assert_eq!(at(3), [Some((false, 0)), Some((true, 3)), None]);
            assert_eq!(at(2), [Some((false, 1)), Some((false, 3)), None]);
            assert_eq!(at(1), [Some((true, 0)), Some((true, 3)), None]);
            assert_eq!(listed.elems.len(), kept, "{len}");
        }
    }
}
