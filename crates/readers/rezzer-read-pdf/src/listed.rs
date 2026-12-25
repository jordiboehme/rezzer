// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the elements of the tag tree list as their content, looked up by number, page and
//! content stream. The parent tree says which element a number of a page or form has; this is
//! the other direction, and tells whether the two agree.

use std::collections::HashMap;

use pdfparts::StructTree;

/// The content lists of the elements asked for, each read once for the file.
#[derive(Default)]
pub(crate) struct Listed {
    elems: HashMap<usize, OfElem>,
    /// The element of the content that references put into a form, by form, number and page;
    /// `None` when two elements name the same.
    in_streams: Option<HashMap<InStream, Option<usize>>>,
}

type InStream = ((u32, u16), u32, u32);

struct OfElem {
    /// Each number with each of its pages, sorted.
    numbers: Vec<(u32, Option<u32>)>,
    /// All pages of the element, sorted.
    pages: Vec<u32>,
}

impl Listed {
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
        let Some(e) = tree.elems.get(elem) else {
            return false;
        };
        let of = self.elems.entry(elem).or_insert_with(|| {
            crate::work::add(e.mcids.len() as u64);
            let mut numbers: Vec<_> = e.content().map(|(m, at)| (m, at.page)).collect();
            numbers.sort_unstable();
            numbers.dedup();
            let of_content = numbers.iter().filter_map(|n| n.1);
            let mut pages: Vec<u32> = of_content.chain(e.page).collect();
            pages.sort_unstable();
            pages.dedup();
            OfElem { numbers, pages }
        });
        let at = of.numbers.partition_point(|n| n.0 < number);
        if of.numbers.get(at).is_some_and(|n| n.0 == number) {
            of.numbers.binary_search(&(number, Some(page))).is_ok()
        } else {
            of.pages.binary_search(&page).is_ok()
        }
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
