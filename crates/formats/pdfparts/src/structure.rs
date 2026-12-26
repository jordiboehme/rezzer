// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The structure tree (tags): roles after the role map, marked content, alternate text and
//! table attributes, and the ParentTree that maps marked content back to its element.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Object, ObjectId};

use crate::objects::{
    TextBudget, Tree, TreeKey, dict, get, get_dict, get_int, get_name, get_text, get_text_checked,
    reference, resolve, text_string, unclosed_issue, walk_tree,
};
use crate::{Issue, IssueKind, Pdf};

/// The structure tree of a tagged file. Elements are listed in tree order, parents before
/// their children.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructTree {
    pub elems: Vec<StructElem>,
    /// Indexes into `elems` of the elements right below the root.
    pub roots: Vec<usize>,
}

/// One structure element.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructElem {
    /// The structure type after `/RoleMap`, for example `H1`, `P`, `TD` or `Figure`.
    pub role: String,
    /// The page of `/Pg`, here or on the nearest parent that has one, else of the first
    /// marked content reference that names one.
    pub page: Option<u32>,
    /// Marked content ids of the element's own content, in order.
    pub mcids: Vec<u32>,
    /// The content that a reference puts on another page than `page` or into a form: its index
    /// in `mcids` with its place, in order. The rest is in the content of `page`.
    pub places: Vec<(usize, McidPlace)>,
    pub alt: Option<String>,
    pub actual_text: Option<String>,
    pub lang: Option<String>,
    /// `/Headers` of a table cell: the `/ID` of each header cell.
    pub headers: Vec<String>,
    /// `/Scope` of a table header cell: `Row`, `Column` or `Both`.
    pub scope: Option<String>,
    /// 1 unless the cell spans more columns.
    pub col_span: u32,
    /// 1 unless the cell spans more rows.
    pub row_span: u32,
    /// `/ID`, which `headers` of other elements refer to.
    pub id: Option<String>,
    /// Indexes into [`StructTree::elems`].
    pub children: Vec<usize>,
    /// The index of the parent element; `None` for elements right below the root.
    pub parent: Option<usize>,
}

/// Where the marked content of one entry of [`StructElem::mcids`] is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct McidPlace {
    /// The `/Pg` of the marked content reference, which wins over the one of the element, else
    /// the page of the element.
    pub page: Option<u32>,
    /// `/Stm` of the reference, as object and generation number: the form XObject whose
    /// content holds it. `None` for the content of the page, whose own stream a `/Stm` can
    /// name too.
    pub stream: Option<(u32, u16)>,
}

impl StructElem {
    /// The marked content ids of the element's own content with their places, in order.
    pub fn content(&self) -> impl Iterator<Item = (u32, McidPlace)> + '_ {
        let of_elem = McidPlace {
            page: self.page,
            stream: None,
        };
        let mut places = self.places.iter().peekable();
        self.mcids.iter().enumerate().map(move |(k, &m)| {
            let own = places.next_if(|(at, _)| *at == k);
            (m, own.map_or(of_elem, |(_, place)| *place))
        })
    }
}

/// What one marked content id of an element takes, and what a place of its own adds.
const MCID_BYTES: u64 = size_of::<u32>() as u64;
const PLACE_BYTES: u64 = size_of::<(usize, McidPlace)>() as u64;

/// The tree read once, with the ParentTree as indexes.
#[derive(Debug, Default)]
pub(crate) struct Built {
    tree: StructTree,
    /// `/StructParents` key of a page or a form to the element of each marked content id.
    parents: HashMap<i64, Vec<Option<usize>>>,
}

/// Most role map steps followed for one role.
const ROLE_HOPS: usize = 32;

const WHERE: &str = "structure tree";

struct Walk<'a> {
    pdf: &'a Pdf,
    role_map: Option<&'a Dictionary>,
    roles: HashMap<Vec<u8>, String>,
    seen: HashSet<ObjectId>,
    index: HashMap<ObjectId, usize>,
    elems: Vec<StructElem>,
    issues: Vec<Issue>,
    /// Alternate and actual texts whose language escape does not close, and the first
    /// element that holds one.
    unclosed: usize,
    first_unclosed: Option<usize>,
    /// What the tree may still copy out of the document.
    budget: TextBudget<'a>,
    /// `/K` entries and attribute entries visited so far, bounded by `max_items`.
    work: usize,
    /// `/K` array objects read so far, and the elements that named one again.
    k_arrays: HashSet<ObjectId>,
    shared_k: usize,
    first_shared_k: Option<ObjectId>,
    /// Elements reached a second time, and the first of them.
    repeats: usize,
    first_repeat: Option<ObjectId>,
    /// A limit was hit; nothing more is read.
    full: bool,
}

impl Pdf {
    /// The structure tree, or `None` when the file has no `/StructTreeRoot`. It is read on
    /// the first call and kept. A cycle or an element that two parents share is a Damaged
    /// issue; the rest is still read.
    pub fn struct_tree(&self) -> Option<&StructTree> {
        self.built_structure().map(|b| &b.tree)
    }

    /// The element that holds marked content `mcid` of page `page`, as an index into
    /// [`StructTree::elems`], found through the ParentTree.
    pub fn role_of(&self, page: u32, mcid: u32) -> Option<usize> {
        self.role_at(self.struct_parents(page)?, mcid)
    }

    /// The element that holds marked content `mcid` of the page or form XObject whose
    /// `/StructParents` is `key`, as an index into [`StructTree::elems`].
    pub fn role_at(&self, key: i64, mcid: u32) -> Option<usize> {
        self.built_structure()?
            .parents
            .get(&key)?
            .get(mcid as usize)
            .copied()
            .flatten()
    }

    /// The `/StructParents` key of page `page`.
    pub fn struct_parents(&self, page: u32) -> Option<i64> {
        let node = self
            .pages
            .get(usize::try_from(page).ok()?.checked_sub(1)?)?;
        let pd = self
            .doc
            .objects
            .get(&node.id)
            .and_then(|o| dict(&self.doc, o))?;
        get_int(&self.doc, pd, b"StructParents")
    }

    fn built_structure(&self) -> Option<&Built> {
        self.structure
            .get_or_init(|| self.read_structure())
            .as_ref()
    }

    fn read_structure(&self) -> Option<Built> {
        let doc = &self.doc;
        let root = get_dict(doc, self.catalog()?, b"StructTreeRoot")?;
        let mut walk = Walk {
            pdf: self,
            role_map: get_dict(doc, root, b"RoleMap"),
            roles: HashMap::new(),
            seen: HashSet::new(),
            index: HashMap::new(),
            elems: Vec::new(),
            issues: Vec::new(),
            unclosed: 0,
            first_unclosed: None,
            budget: self.text_budget(),
            work: 0,
            k_arrays: HashSet::new(),
            shared_k: 0,
            first_shared_k: None,
            repeats: 0,
            first_repeat: None,
            full: false,
        };
        let mut roots = Vec::new();
        if let Ok(k) = root.get(b"K") {
            for kid in kids(doc, k) {
                if let Some(i) = walk.elem(kid, None, 1) {
                    roots.push(i);
                }
            }
        }
        let parents = walk.parent_tree(root);
        if let Some(id) = walk.first_repeat {
            walk.issues.push(Issue::new(
                WHERE,
                IssueKind::Damaged,
                format!(
                    "{} {} reached twice: the tree has a cycle or a shared element (the first is object {} {})",
                    walk.repeats,
                    if walk.repeats == 1 { "element is" } else { "elements are" },
                    id.0,
                    id.1
                ),
            ));
        }
        if let Some(id) = walk.first_shared_k {
            walk.issues.push(Issue::new(
                WHERE,
                IssueKind::Damaged,
                format!(
                    "{} {} a /K array that another element names; it is read for the first only (the first is object {} {})",
                    walk.shared_k,
                    if walk.shared_k == 1 { "element names" } else { "elements name" },
                    id.0,
                    id.1
                ),
            ));
        }
        if let Some(k) = walk.first_unclosed {
            let first = format!("element {} of the tree", k + 1);
            walk.issues
                .push(unclosed_issue(WHERE, walk.unclosed, &first));
        }
        let Walk { elems, issues, .. } = walk;
        self.note(issues);
        Some(Built {
            tree: StructTree { elems, roots },
            parents,
        })
    }
}

/// The entries of a `/K` value: one value or an array of them.
fn kids<'a>(doc: &'a lopdf::Document, k: &'a Object) -> Vec<&'a Object> {
    match resolve(doc, k) {
        Some(Object::Array(a)) => a.iter().collect(),
        Some(_) => vec![k],
        None => Vec::new(),
    }
}

/// The form XObject that `obj` refers to. Another stream, such as the content of the page, is
/// none.
fn form(doc: &lopdf::Document, obj: &Object) -> Option<ObjectId> {
    let id = reference(obj)?;
    let d = &doc.objects.get(&id)?.as_stream().ok()?.dict;
    (get_name(doc, d, b"Subtype")? == b"Form").then_some(id)
}

impl Walk<'_> {
    /// Reads the element `obj` and its subtree. Returns its index.
    fn elem(&mut self, obj: &Object, page: Option<u32>, depth: usize) -> Option<usize> {
        let pdf = self.pdf;
        let doc = &pdf.doc;
        let limits = &pdf.limits;
        if self.full {
            return None;
        }
        if depth > limits.max_depth {
            self.issues.push(Issue::new(
                WHERE,
                IssueKind::Limit,
                format!(
                    "the structure tree is deeper than {} levels",
                    limits.max_depth
                ),
            ));
            return None;
        }
        let id = reference(obj);
        if let Some(id) = id
            && !self.seen.insert(id)
        {
            self.repeats += 1;
            self.first_repeat.get_or_insert(id);
            return None;
        }
        let d = dict(doc, obj)?;
        let s = get_name(doc, d, b"S")?;
        if self.elems.len() >= limits.max_items {
            self.full = true;
            self.issues.push(Issue::new(
                WHERE,
                IssueKind::Limit,
                format!(
                    "the structure tree has more than {} elements",
                    limits.max_items
                ),
            ));
            return None;
        }
        let page = d
            .get(b"Pg")
            .ok()
            .and_then(reference)
            .and_then(|p| pdf.page_number(p))
            .or(page);
        let mut open = false;
        let mut text = |key: &[u8]| {
            let (t, o) = get_text_checked(doc, d, key)?;
            open |= o;
            Some(t)
        };
        let (alt, actual_text) = (text(b"Alt"), text(b"ActualText"));
        if open {
            self.unclosed += 1;
            self.first_unclosed.get_or_insert(self.elems.len());
        }
        let mut elem = StructElem {
            role: self.role(s),
            page,
            alt,
            actual_text,
            lang: get_text(doc, d, b"Lang"),
            id: match get(doc, d, b"ID") {
                Some(Object::String(s, _)) => Some(text_string(s)),
                _ => None,
            },
            col_span: 1,
            row_span: 1,
            ..StructElem::default()
        };
        let text = |s: &Option<String>| s.as_ref().map_or(0, String::len);
        let copied = elem.role.len()
            + text(&elem.alt)
            + text(&elem.actual_text)
            + text(&elem.lang)
            + text(&elem.id);
        if !self.budget.charge(copied) {
            self.spent();
            return None;
        }
        match attributes(pdf, d, &mut elem, &mut self.budget, &mut self.work) {
            Ok(()) => {}
            Err(Cut::Budget) => {
                self.spent();
                return None;
            }
            Err(Cut::Work) => {
                self.too_many();
                return None;
            }
        }
        let index = self.elems.len();
        if let Some(id) = id {
            self.index.insert(id, index);
        }
        self.elems.push(elem);
        let mut children = Vec::new();
        let mut mcids = Vec::new();
        let mut places: Vec<(usize, McidPlace)> = Vec::new();
        let mut mcr_page = None;
        let mut k = d.get(b"K").ok();
        // A /K array object that another element named is not read again.
        if let Some(id) = k.and_then(reference)
            && matches!(doc.objects.get(&id), Some(Object::Array(_)))
            && !self.k_arrays.insert(id)
        {
            self.shared_k += 1;
            self.first_shared_k.get_or_insert(id);
            k = None;
        }
        if let Some(k) = k {
            for kid in kids(doc, k) {
                if self.full {
                    break;
                }
                self.work += 1;
                if self.work > limits.max_items {
                    self.too_many();
                    break;
                }
                match resolve(doc, kid) {
                    Some(Object::Integer(m)) => {
                        if let Ok(m) = u32::try_from(*m) {
                            if !self.budget.take(MCID_BYTES) {
                                self.spent();
                                break;
                            }
                            mcids.push(m);
                        }
                    }
                    Some(Object::Dictionary(kd)) => match get_name(doc, kd, b"Type") {
                        // Some producers leave out /Type on a marked content reference.
                        Some(b"MCR") | None
                            if kd.has(b"MCID") && get_name(doc, kd, b"S").is_none() =>
                        {
                            let page_of = kd.get(b"Pg").ok().and_then(reference);
                            let own_page = page_of.and_then(|p| pdf.page_number(p));
                            mcr_page = mcr_page.or(own_page);
                            let stream = kd.get(b"Stm").ok().and_then(|s| form(doc, s));
                            let elsewhere = own_page.is_some() && own_page != page.or(mcr_page);
                            let own = stream.is_some() || elsewhere;
                            if let Some(m) =
                                get_int(doc, kd, b"MCID").and_then(|m| u32::try_from(m).ok())
                            {
                                let place = if own { PLACE_BYTES } else { 0 };
                                if !self.budget.take(MCID_BYTES + place) {
                                    self.spent();
                                    break;
                                }
                                if own {
                                    let page = own_page.or(page);
                                    places.push((mcids.len(), McidPlace { page, stream }));
                                }
                                mcids.push(m);
                            }
                        }
                        // A reference to an annotation or another object.
                        Some(b"OBJR") => {}
                        _ => {
                            if let Some(c) = self.elem(kid, page, depth + 1) {
                                children.push(c);
                            }
                        }
                    },
                    _ => {}
                }
            }
        }
        for &c in &children {
            self.elems[c].parent = Some(index);
        }
        let elem = &mut self.elems[index];
        elem.children = children;
        elem.mcids = mcids;
        if elem.page.is_none() {
            elem.page = mcr_page;
            for (_, at) in &mut places {
                at.page = at.page.or(mcr_page);
            }
        }
        elem.places = places;
        Some(index)
    }

    /// Too many entries were visited: one Limit issue, and nothing more is read.
    fn too_many(&mut self) {
        if !self.full {
            self.full = true;
            self.issues.push(Issue::new(
                WHERE,
                IssueKind::Limit,
                format!(
                    "the structure tree has more than {} entries; the rest is not read",
                    self.pdf.limits.max_items
                ),
            ));
        }
    }

    /// The budget is spent: one Limit issue, and nothing more is read.
    fn spent(&mut self) {
        if !self.full {
            self.full = true;
            self.issues
                .push(self.budget.limit_issue(WHERE, "structure elements"));
        }
    }

    /// The role of structure type `s` after the role map.
    fn role(&mut self, s: &[u8]) -> String {
        if let Some(r) = self.roles.get(s) {
            return r.clone();
        }
        let doc = &self.pdf.doc;
        let mut current = s;
        let mut path: Vec<&[u8]> = vec![s];
        if let Some(map) = self.role_map {
            for hop in 0..=ROLE_HOPS {
                let Some(next) = get_name(doc, map, current) else {
                    break;
                };
                if hop == ROLE_HOPS {
                    self.issues.push(Issue::new(
                        WHERE,
                        IssueKind::Limit,
                        format!(
                            "the role map chain from {} is longer than {ROLE_HOPS} steps",
                            String::from_utf8_lossy(s)
                        ),
                    ));
                    break;
                }
                if path.contains(&next) {
                    self.issues.push(Issue::new(
                        WHERE,
                        IssueKind::Damaged,
                        format!(
                            "the role map has a loop at {}",
                            String::from_utf8_lossy(next)
                        ),
                    ));
                    break;
                }
                path.push(next);
                current = next;
            }
        }
        let role = String::from_utf8_lossy(current).into_owned();
        self.roles.insert(s.to_vec(), role.clone());
        role
    }

    /// The ParentTree as indexes: for each `/StructParents` key, the element of each marked
    /// content id.
    fn parent_tree(&mut self, root: &Dictionary) -> HashMap<i64, Vec<Option<usize>>> {
        let pdf = self.pdf;
        let doc = &pdf.doc;
        let mut out = HashMap::new();
        let Ok(tree) = root.get(b"ParentTree") else {
            return out;
        };
        // The rows have their own bound, so a tree whose elements spent the copy budget
        // still maps marked content to the elements that were read.
        let mut left = pdf.limits.max_items;
        let mut own = TextBudget::own(u64::MAX);
        for (k, v) in walk_tree(
            doc,
            tree,
            Tree::Number,
            &pdf.limits,
            &mut own,
            WHERE,
            &mut self.issues,
        ) {
            let TreeKey::Number(key) = k else {
                continue;
            };
            // A single element is the parent of an annotation or a form; only arrays map
            // marked content.
            let Some(Object::Array(a)) = resolve(doc, v) else {
                continue;
            };
            if a.len() > left {
                self.issues.push(Issue::new(
                    WHERE,
                    IssueKind::Limit,
                    format!(
                        "the parent tree has more than {} entries",
                        pdf.limits.max_items
                    ),
                ));
                break;
            }
            left -= a.len();
            let row = a
                .iter()
                .map(|o| reference(o).and_then(|id| self.index.get(&id).copied()))
                .collect();
            out.insert(key, row);
        }
        out
    }
}

/// Why reading attributes stopped.
enum Cut {
    Budget,
    Work,
}

/// Table attributes from `/A`: one attribute dictionary, or an array of them with revision
/// numbers in between. The copied headers are charged to `budget`, and every entry visited
/// counts toward `work`.
fn attributes(
    pdf: &Pdf,
    d: &Dictionary,
    elem: &mut StructElem,
    budget: &mut TextBudget<'_>,
    work: &mut usize,
) -> Result<(), Cut> {
    let doc = &pdf.doc;
    let mut visit = |n: usize| {
        *work = work.saturating_add(n);
        if *work > pdf.limits.max_items {
            Err(Cut::Work)
        } else {
            Ok(())
        }
    };
    let Ok(a) = d.get(b"A") else {
        return Ok(());
    };
    let list: Vec<&Dictionary> = match resolve(doc, a) {
        Some(Object::Array(items)) => {
            visit(items.len())?;
            items.iter().filter_map(|o| dict(doc, o)).collect()
        }
        Some(_) => dict(doc, a).into_iter().collect(),
        None => Vec::new(),
    };
    for attr in list {
        if get_name(doc, attr, b"O") != Some(b"Table") {
            continue;
        }
        if let Some(Object::Array(h)) = get(doc, attr, b"Headers") {
            visit(h.len())?;
            let mut headers = Vec::new();
            for o in h {
                if let Some(Object::String(s, _)) = resolve(doc, o) {
                    if !budget.charge(s.len()) {
                        return Err(Cut::Budget);
                    }
                    headers.push(text_string(s));
                }
            }
            elem.headers = headers;
        }
        if let Some(s) = get_name(doc, attr, b"Scope") {
            elem.scope = Some(String::from_utf8_lossy(s).into_owned());
        }
        let span = |key: &[u8]| {
            get_int(doc, attr, key)
                .filter(|n| *n >= 1)
                .map(|n| n.min(i64::from(u32::MAX)) as u32)
        };
        if let Some(n) = span(b"ColSpan") {
            elem.col_span = n;
        }
        if let Some(n) = span(b"RowSpan") {
            elem.row_span = n;
        }
    }
    Ok(())
}
