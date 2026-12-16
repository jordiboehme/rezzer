// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The forms and form controls of a page (spec 10.1, 10.2), read before the walk (R11): the
//! walk places each control by the [`ControlMap`] built here, never by its own count, so a
//! control the walk does not show (a hidden input) cannot shift the controls after it.
//!
//! One pass over the document tree and the attached shadow trees (a shadow tree is a tree of
//! its own: a form, a fieldset or a label outside it does not reach into it). Template contents
//! are not read: they are not children. Each control is a [`HControl`] in document order; a
//! radio button is a control of its own (the adapter merges a group).
//!
//! Names (spec 10.1): the `label` whose `for` names the control (the first element with that
//! id must be the control), else the `label` without `for` that holds it (a label names its
//! first labelable control only), else `aria-label`, else the `aria-labelledby` text, else
//! `placeholder` (flagged), else `title`. White space folded, cut at 200 characters. The name
//! readers are shared with the landmarks and the links ([`crate::landmarks`]): the page's ids
//! are read once into an index, each label text once, and a reference is never followed
//! further, so a cycle cannot loop. The options of a `select` and the text of a `textarea` are
//! never name text.
//!
//! Secret values (spec 10.4, Global Constraints): the value of a `password` or `hidden` input
//! and of a control whose `autocomplete` names a secret token is never copied, not even its
//! length: [`HControl::value_secret`] is set and [`HControl::value`] is `None`.
//!
//! A value that has the form of an address is stored as an address is ([`crate::stored_href`]):
//! no login, no `data:` payload, no script body; one over [`Caps::max_link_bytes`] is left out,
//! never cut. A text value is cut at [`Caps::max_value_chars`]. Every cap is recorded in
//! [`Forms::cut`].

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::landmarks::Names;
use crate::tree::{NodeId, NodeKind, Ns, Tree};
use crate::walk::{ControlMap, ControlRef};
use crate::{CapHit, Caps, address_form, record, work};

/// `autocomplete` tokens whose field value is a secret (Global Constraints): passwords, one
/// time codes and the card number, security code and expiry.
const SECRET_TOKENS: [&str; 8] = [
    "current-password",
    "new-password",
    "one-time-code",
    "cc-number",
    "cc-csc",
    "cc-exp",
    "cc-exp-month",
    "cc-exp-year",
];

/// The forms and controls of a page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Forms {
    /// The `form` elements, in document order, at most [`Caps::max_forms`].
    pub forms: Vec<HForm>,
    /// The controls, in document order, at most [`Caps::max_fields`]. [`ControlRef`] is an
    /// index into this list.
    pub controls: Vec<HControl>,
    /// The caps reached: `"forms"` (value: the forms on the page; the controls of a form over
    /// the cap are not read), `"fields"` (value: the controls that could be read), `"options"`
    /// (value: the options the controls would hold), `"value_chars"` (a value, name, group or
    /// rule cut; value: its length in characters) and `"link_bytes"` (an address left out;
    /// value: its stored length).
    pub cut: Vec<CapHit>,
}

/// A `form` element (spec 10.2). Nothing is ever submitted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HForm {
    /// The `name`, else the `id`.
    pub name: Option<String>,
    /// The `action` as written, stored as an address is ([`crate::stored_written_href`]: no
    /// login, no `data:` payload, no script body), not resolved.
    pub action: Option<String>,
    /// `get`, `post` or `dialog` (lowercased); `None` when missing or not one of them.
    pub method: Option<String>,
    /// `application/x-www-form-urlencoded`, `multipart/form-data` or `text/plain`; `None`
    /// when missing or not one of them.
    pub enctype: Option<String>,
}

/// A form control (spec 10.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HControl {
    /// The element.
    pub node: NodeId,
    /// Its form: an index into [`Forms::forms`] (the form that holds it, or the form its
    /// `form` attribute names).
    pub form: Option<u32>,
    /// `text`, `checkbox`, `radio`, `button`, `combo` (a single `select`) or `list` (a
    /// `select` with `multiple` or a `size` over 1).
    pub kind: String,
    /// For an `input`: its type, lowercased; an unknown or missing type is `text`.
    pub input_type: Option<String>,
    /// The `name`, else the `id`.
    pub name: Option<String>,
    /// The accessible name by spec 10.1 (see the module documentation).
    pub label: Option<String>,
    /// The name came from the `placeholder`.
    pub label_from_placeholder: bool,
    /// The value the page holds: a text field's `value`, a checked box's value, the selected
    /// options, a `textarea`'s or `output`'s text, a button's text or value. `None` for a
    /// secret ([`HControl::value_secret`]) and for a file input.
    pub value: Option<String>,
    /// The options: of a `select` ("Group: Option" inside an `optgroup`), of a text field's
    /// `datalist`, or the value a checkbox or radio button gives when checked. Empty for a
    /// secret control: an option can be its value.
    pub options: Vec<String>,
    /// `required`, `read-only`, `disabled`, `multiple`, `password`, `multiline`, `autofocus`,
    /// `placeholder-label`, `result` (an `output`), in this order.
    pub flags: Vec<String>,
    /// The rules the page states, each as `"<attribute> <value>"`: `pattern`, `minlength`,
    /// `maxlength`, `min`, `max`, `step`, `accept`, `formaction` (stored as an address is),
    /// `for` (an `output`'s inputs).
    pub constraints: Vec<String>,
    /// The `autocomplete` tokens, lowercased, white space folded.
    pub autocomplete: Option<String>,
    /// The `legend` texts of the enclosing `fieldset` elements, outermost first, joined with
    /// " > ".
    pub group: Option<String>,
    /// The value is a secret and was not copied (spec 10.4).
    pub value_secret: bool,
}

/// What the pass knows about one control before its facts are read.
struct Found {
    node: NodeId,
    /// The `form` that holds it in its tree.
    holder_form: Option<NodeId>,
    /// The `label` without `for` that holds it and names it.
    holder_label: Option<NodeId>,
    group: Option<Rc<str>>,
}

/// What an element passes to its children.
#[derive(Clone, Default)]
struct Ctx {
    form: Option<NodeId>,
    label: Option<NodeId>,
    group: Option<Rc<str>>,
}

/// Elements a `label` can name (HTML "labelable elements"; `meter` and `progress` are not
/// controls here). A hidden input is not one.
fn labelable(tree: &Tree, id: NodeId, local: &str) -> bool {
    match local {
        "input" => !tree
            .attr(id, "type")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("hidden")),
        "button" | "select" | "textarea" | "output" => true,
        _ => false,
    }
}

fn is_control(local: &str) -> bool {
    matches!(local, "input" | "select" | "textarea" | "button" | "output")
}

/// The input types of the HTML standard; any other type is `text`.
const INPUT_TYPES: [&str; 22] = [
    "hidden",
    "text",
    "search",
    "tel",
    "url",
    "email",
    "password",
    "date",
    "month",
    "week",
    "time",
    "datetime-local",
    "number",
    "range",
    "color",
    "checkbox",
    "radio",
    "file",
    "submit",
    "image",
    "reset",
    "button",
];

/// The type of an `input`, by the HTML rules: lowercased, unknown or missing is `text`.
fn input_type(tree: &Tree, id: NodeId) -> &'static str {
    let t = tree.attr(id, "type").unwrap_or("").trim();
    INPUT_TYPES
        .iter()
        .find(|k| t.eq_ignore_ascii_case(k))
        .copied()
        .unwrap_or("text")
}

/// White space stripped and folded; `None` when nothing is left.
fn folded(raw: &str) -> Option<String> {
    work::add(raw.len() as u64 / 64 + 1);
    let mut out = String::new();
    for w in raw.split(|c: char| c.is_ascii_whitespace()) {
        if w.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    (!out.is_empty()).then_some(out)
}

/// True when the `autocomplete` tokens name a secret (any token, any case).
fn secret_tokens(value: &str) -> bool {
    value
        .split_ascii_whitespace()
        .any(|t| SECRET_TOKENS.iter().any(|s| t.eq_ignore_ascii_case(s)))
}

/// The reader's state while it reads one page.
struct Reader<'t, 'c> {
    tree: &'t Tree,
    caps: &'c Caps,
    names: Names<'t>,
    cut: Vec<CapHit>,
    /// Options stored so far, on the whole page.
    options: usize,
    /// Options the controls would hold.
    options_seen: u64,
}

impl Reader<'_, '_> {
    /// A text value cut at [`Caps::max_value_chars`], recorded when cut.
    fn cut_text(&mut self, value: String) -> String {
        match value.char_indices().nth(self.caps.max_value_chars) {
            Some((at, _)) => {
                let len = value.chars().count() as u64;
                record(
                    &mut self.cut,
                    "value_chars",
                    len,
                    self.caps.max_value_chars as u64,
                );
                let mut v = value;
                v.truncate(at);
                v
            }
            None => value,
        }
    }

    /// An address as written, stored as an address is; `None` when it is empty or over
    /// [`Caps::max_link_bytes`] (recorded, never cut).
    fn address(&mut self, raw: &str) -> Option<String> {
        let t = raw.trim_matches(|c: char| c <= ' ');
        if t.is_empty() {
            return None;
        }
        let stored = crate::stored_written_href(None, t);
        self.fits(stored)
    }

    fn fits(&mut self, stored: String) -> Option<String> {
        if stored.len() > self.caps.max_link_bytes {
            record(
                &mut self.cut,
                "link_bytes",
                stored.len() as u64,
                self.caps.max_link_bytes as u64,
            );
            return None;
        }
        Some(stored)
    }

    /// A value as a field holds it: an address is stored as an address is, any other text is
    /// cut at [`Caps::max_value_chars`]. Empty is `None`.
    fn value(&mut self, raw: &str) -> Option<String> {
        if raw.is_empty() {
            return None;
        }
        if address_form(raw) {
            let t = raw.trim_matches(|c: char| c <= ' ');
            let stored = crate::stored_href(t);
            return self.fits(stored);
        }
        Some(self.cut_text(raw.to_owned()))
    }

    /// The text of an element's text nodes, the elements that never show text left out.
    fn raw_text(&self, id: NodeId) -> String {
        let tree = self.tree;
        let mut out = String::new();
        let mut guard = crate::tree::TextGuard::default();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            work::add(1);
            if n != id && guard.skip(tree, n) {
                continue;
            }
            match tree.kind(n) {
                NodeKind::Text(t) => {
                    work::add(t.len() as u64 / 64);
                    // Stop growing far past what is kept: the value is cut anyway.
                    if out.len() <= self.caps.max_value_chars.saturating_mul(4) {
                        out.push_str(t);
                    }
                }
                _ => stack.extend(tree.children(n).iter().rev().copied()),
            }
        }
        out
    }

    /// The text of an `option`: its `label`, else its text folded.
    fn option_text(&mut self, id: NodeId) -> Option<String> {
        let tree = self.tree;
        let t = tree
            .attr(id, "label")
            .and_then(folded)
            .or_else(|| folded(&self.raw_text(id)))?;
        Some(self.cut_text(t))
    }

    /// Adds an option to a control's list, within [`Caps::max_options`] for the page.
    fn push_option(&mut self, list: &mut Vec<String>, text: String) {
        self.options_seen = self.options_seen.saturating_add(1);
        if self.options >= self.caps.max_options {
            record(
                &mut self.cut,
                "options",
                self.options_seen,
                self.caps.max_options as u64,
            );
            return;
        }
        self.options += 1;
        list.push(text);
    }

    /// The options of a `select` with their group labels, and its selected options. A select
    /// without `multiple` with several selected keeps the last one; a drop-down (`combo`) with
    /// none selected shows its first option that is not disabled.
    fn select(&mut self, id: NodeId, single: bool, combo: bool) -> (Vec<String>, Vec<String>) {
        let tree = self.tree;
        let mut list = Vec::new();
        let mut selected: Vec<String> = Vec::new();
        let mut first: Option<String> = None;
        let mut selected_chars = 0usize;
        // Each node with the label of the `optgroup` it is in and whether that is disabled.
        let mut stack: Vec<(NodeId, Option<Rc<str>>, bool)> = tree
            .children(id)
            .iter()
            .rev()
            .map(|&c| (c, None, false))
            .collect();
        while let Some((n, group, off)) = stack.pop() {
            work::add(1);
            let Some(e) = tree.element(n) else {
                continue;
            };
            if e.ns != Ns::Html {
                continue;
            }
            match e.local.as_str() {
                "optgroup" => {
                    let label: Option<Rc<str>> =
                        tree.attr(n, "label").and_then(folded).map(Rc::from);
                    let off = off || tree.attr(n, "disabled").is_some();
                    stack.extend(
                        tree.children(n)
                            .iter()
                            .rev()
                            .map(|&c| (c, label.clone(), off)),
                    );
                }
                "option" => {
                    let Some(text) = self.option_text(n) else {
                        continue;
                    };
                    let text = match &group {
                        Some(g) => self.cut_text(format!("{g}: {text}")),
                        None => text,
                    };
                    let disabled = off || tree.attr(n, "disabled").is_some();
                    if tree.attr(n, "selected").is_some() {
                        if single {
                            selected.clear();
                            selected_chars = 0;
                        }
                        // The value is cut at `max_value_chars`: the selected options past it
                        // are not kept, and the cut is recorded.
                        selected_chars = selected_chars
                            .saturating_add(text.chars().count())
                            .saturating_add(2);
                        // The first one is always kept (the join cuts it).
                        if selected.is_empty()
                            || selected_chars <= self.caps.max_value_chars.saturating_add(2)
                        {
                            selected.push(text.clone());
                        } else {
                            record(
                                &mut self.cut,
                                "value_chars",
                                selected_chars.saturating_sub(2) as u64,
                                self.caps.max_value_chars as u64,
                            );
                        }
                    } else if first.is_none() && !disabled {
                        first = Some(text.clone());
                    }
                    self.push_option(&mut list, text);
                }
                // Other content of a select (an `hr`, or what XHTML puts there) holds no
                // options of its own but may hold option elements.
                _ => stack.extend(
                    tree.children(n)
                        .iter()
                        .rev()
                        .map(|&c| (c, group.clone(), off)),
                ),
            }
        }
        if combo && selected.is_empty() {
            selected.extend(first);
        }
        (list, selected)
    }

    /// The options of a `datalist`: each `option`'s `value`, else its label or text.
    fn datalist(&mut self, id: NodeId) -> Vec<String> {
        let tree = self.tree;
        let mut list = Vec::new();
        let mut stack: Vec<NodeId> = tree.children(id).iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            work::add(1);
            let Some(e) = tree.element(n) else {
                continue;
            };
            if e.ns == Ns::Html && e.local == "option" {
                let text = tree
                    .attr(n, "value")
                    .and_then(folded)
                    .map(|v| self.cut_text(v))
                    .or_else(|| self.option_text(n));
                if let Some(text) = text {
                    self.push_option(&mut list, text);
                }
            } else if !tree.hides_text(n) {
                stack.extend(tree.children(n).iter().rev().copied());
            }
        }
        list
    }
}

/// Reads the forms and controls of `tree` (see the module documentation), and the map from
/// each control's node to its [`ControlRef`] that the walk places them by.
pub fn forms(tree: &Tree, caps: &Caps) -> (Forms, ControlMap) {
    let mut found: Vec<Found> = Vec::new();
    // Every `form` element in document order, and its index among the listed ones.
    let mut form_nodes: Vec<NodeId> = Vec::new();
    // The first `label` with each `for`, by the tree it is in.
    let mut label_for: BTreeMap<(Option<NodeId>, String), NodeId> = BTreeMap::new();
    // Holding labels already naming their first control.
    let mut taken: BTreeSet<NodeId> = BTreeSet::new();
    let mut r = Reader {
        tree,
        caps,
        names: Names::new(tree),
        cut: Vec::new(),
        options: 0,
        options_seen: 0,
    };

    let mut stack: Vec<(NodeId, Ctx)> = tree
        .children(tree.document())
        .iter()
        .rev()
        .map(|&c| (c, Ctx::default()))
        .collect();
    while let Some((id, ctx)) = stack.pop() {
        work::add(1);
        let Some(e) = tree.element(id) else {
            continue;
        };
        let mut inner = ctx.clone();
        if e.ns == Ns::Html {
            let local = e.local.as_str();
            match local {
                "form" => {
                    form_nodes.push(id);
                    inner.form = Some(id);
                }
                "label" => match tree.attr(id, "for") {
                    Some(f) => {
                        label_for
                            .entry((tree.tree_root(id), f.to_owned()))
                            .or_insert(id);
                    }
                    None => inner.label = Some(id),
                },
                "fieldset" => {
                    let legend = tree.children(id).iter().copied().find(|&c| {
                        tree.element(c)
                            .is_some_and(|l| l.ns == Ns::Html && l.local == "legend")
                    });
                    if let Some(text) = legend.and_then(|l| r.names.text(l)) {
                        let joined = match &ctx.group {
                            Some(g) => format!("{g} > {text}"),
                            None => text,
                        };
                        inner.group = Some(Rc::from(r.cut_text(joined)));
                    }
                }
                _ => {}
            }
            if is_control(local) {
                let holder_label = ctx
                    .label
                    .filter(|l| labelable(tree, id, local) && taken.insert(*l));
                found.push(Found {
                    node: id,
                    holder_form: ctx.form,
                    holder_label,
                    group: ctx.group.clone(),
                });
                // A select's options and a textarea's text are its value, read with it.
                if matches!(local, "select" | "textarea") {
                    continue;
                }
            }
        }
        let kids = tree.children(id).iter().rev().map(|&c| (c, inner.clone()));
        stack.extend(kids);
        // A shadow tree is read first, as it is shown, with nothing of the host's context.
        if let Some(root) = e.shadow {
            stack.extend(
                tree.children(root)
                    .iter()
                    .rev()
                    .map(|&c| (c, Ctx::default())),
            );
        }
    }

    // The listed forms, within the cap.
    let mut out = Forms::default();
    let mut form_index: BTreeMap<NodeId, Option<u32>> = BTreeMap::new();
    for &f in &form_nodes {
        work::add(1);
        if out.forms.len() >= caps.max_forms {
            record(
                &mut r.cut,
                "forms",
                form_nodes.len() as u64,
                caps.max_forms as u64,
            );
            form_index.insert(f, None);
            continue;
        }
        form_index.insert(f, Some(out.forms.len() as u32));
        let name = tree
            .attr(f, "name")
            .and_then(folded)
            .or_else(|| tree.attr(f, "id").and_then(folded))
            .map(|n| r.cut_text(n));
        let action = tree.attr(f, "action").and_then(|a| r.address(a));
        let method = tree.attr(f, "method").and_then(|m| {
            let m = m.trim().to_ascii_lowercase();
            matches!(m.as_str(), "get" | "post" | "dialog").then_some(m)
        });
        let enctype = tree.attr(f, "enctype").and_then(|m| {
            let m = m.trim().to_ascii_lowercase();
            matches!(
                m.as_str(),
                "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain"
            )
            .then_some(m)
        });
        out.forms.push(HForm {
            name,
            action,
            method,
            enctype,
        });
    }

    // Each control's form: the one its `form` attribute names (a form or nothing), else the
    // one that holds it. A control of a form over the cap is not read.
    let mut kept: Vec<(Found, Option<u32>)> = Vec::new();
    for f in found {
        work::add(1);
        let owner = match tree.attr(f.node, "form") {
            Some(v) => {
                let ids = r.names.ids();
                ids.get(tree.tree_root(f.node), v)
                    .filter(|n| form_index.contains_key(n))
            }
            None => f.holder_form,
        };
        let index = match owner {
            Some(n) => match form_index.get(&n).copied().flatten() {
                Some(i) => Some(i),
                None => continue,
            },
            None => None,
        };
        kept.push((f, index));
    }
    let seen = kept.len();
    if seen > caps.max_fields {
        record(&mut r.cut, "fields", seen as u64, caps.max_fields as u64);
    }
    let mut map = BTreeMap::new();
    for (f, form) in kept.into_iter().take(caps.max_fields) {
        let c = control(&mut r, &label_for, f, form);
        map.insert(c.node, ControlRef(out.controls.len() as u32));
        out.controls.push(c);
    }
    out.cut = r.cut;
    (out, ControlMap(map))
}

/// The facts of one control.
fn control(
    r: &mut Reader<'_, '_>,
    label_for: &BTreeMap<(Option<NodeId>, String), NodeId>,
    f: Found,
    form: Option<u32>,
) -> HControl {
    let tree = r.tree;
    let id = f.node;
    let local = tree.element(id).map_or("", |e| e.local.as_str());
    let attr = |n: &str| tree.attr(id, n);
    let ty = (local == "input").then(|| input_type(tree, id));
    let autocomplete = attr("autocomplete").and_then(folded);
    let value_secret = matches!(ty, Some("password" | "hidden"))
        || autocomplete.as_deref().is_some_and(secret_tokens);

    let mut c = HControl {
        node: id,
        form,
        kind: String::new(),
        input_type: ty.map(str::to_owned),
        name: None,
        label: None,
        label_from_placeholder: false,
        value: None,
        options: Vec::new(),
        flags: Vec::new(),
        constraints: Vec::new(),
        autocomplete: autocomplete.map(|a| {
            let a = a.to_ascii_lowercase();
            r.cut_text(a)
        }),
        group: f.group.map(|g| g.to_string()),
        value_secret,
    };
    c.name = attr("name")
        .and_then(folded)
        .or_else(|| attr("id").and_then(folded))
        .map(|n| r.cut_text(n));

    // The value, the kind and the options.
    let mut flag_multiple = attr("multiple").is_some();
    match (local, ty) {
        ("input", Some("checkbox" | "radio")) => {
            c.kind = ty.unwrap_or("checkbox").to_owned();
            let v = attr("value").unwrap_or("on");
            if !value_secret && let Some(v) = r.value(v) {
                if attr("checked").is_some() {
                    c.value = Some(v.clone());
                }
                c.options.push(v);
            }
        }
        ("input", Some("submit" | "reset" | "button" | "image")) => {
            c.kind = "button".to_owned();
            let v = if ty == Some("image") {
                attr("alt").and_then(folded)
            } else {
                attr("value").map(str::to_owned)
            };
            c.value = v.and_then(|v| r.value(&v));
        }
        ("input", Some("file")) => {
            c.kind = "text".to_owned();
        }
        ("input", t) => {
            c.kind = "text".to_owned();
            if !value_secret {
                let raw: String = attr("value")
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !matches!(c, '\n' | '\r'))
                    .collect();
                let raw = if matches!(t, Some("url" | "email")) {
                    raw.trim_matches(|c: char| c.is_ascii_whitespace())
                        .to_owned()
                } else {
                    raw
                };
                c.value = r.value(&raw);
            }
            if let Some(list) = attr("list") {
                let ids = r.names.ids();
                let target = ids.get(tree.tree_root(id), list).filter(|&n| {
                    tree.element(n)
                        .is_some_and(|e| e.ns == Ns::Html && e.local == "datalist")
                });
                // The options offered for a secret field may be secrets (saved card
                // numbers): not read.
                if let Some(d) = target.filter(|_| !value_secret) {
                    c.options = r.datalist(d);
                }
            }
        }
        ("select", _) => {
            let size = attr("size")
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(1);
            let combo = !flag_multiple && size <= 1;
            c.kind = if combo { "combo" } else { "list" }.to_owned();
            // The options of a secret select are not read either: with one option, or one
            // shown as selected, the option is the value.
            let (options, selected) = if value_secret {
                (Vec::new(), Vec::new())
            } else {
                r.select(id, !flag_multiple, combo)
            };
            c.options = options;
            if !value_secret && !selected.is_empty() {
                let joined = selected.join(", ");
                c.value = Some(r.cut_text(joined));
            }
        }
        ("textarea", _) => {
            c.kind = "text".to_owned();
            if !value_secret {
                let raw = r.raw_text(id).replace("\r\n", "\n").replace('\r', "\n");
                c.value = r.value(&raw);
            }
        }
        ("button", _) => {
            c.kind = "button".to_owned();
            let text = r.names.text(id);
            let v = text.or_else(|| attr("value").map(str::to_owned));
            c.value = v.and_then(|v| r.value(&v));
        }
        ("output", _) => {
            c.kind = "text".to_owned();
            let text = folded(&r.raw_text(id));
            c.value = text.and_then(|v| r.value(&v));
        }
        _ => c.kind = "text".to_owned(),
    }
    if local != "select" && local != "input" {
        flag_multiple = false;
    }

    // The name.
    let labelable = labelable(tree, id, local);
    let by_for = if labelable {
        attr("id")
            .filter(|v| !v.is_empty())
            .and_then(|v| {
                let root = tree.tree_root(id);
                let l = *label_for.get(&(root, v.to_owned()))?;
                (r.names.ids().get(root, v) == Some(id)).then_some(l)
            })
            .and_then(|l| r.names.text(l))
    } else {
        None
    };
    let mut from_placeholder = false;
    c.label = by_for
        .or_else(|| f.holder_label.and_then(|l| r.names.text(l)))
        .or_else(|| r.names.aria_label(id))
        .or_else(|| r.names.labelledby(id))
        .or_else(|| {
            let p = r.names.attr_text(id, "placeholder");
            from_placeholder = p.is_some();
            p
        })
        .or_else(|| r.names.attr_text(id, "title"));
    c.label_from_placeholder = from_placeholder;

    // Flags, in the order of the spec.
    let mut flags: Vec<&str> = Vec::new();
    if attr("required").is_some() {
        flags.push("required");
    }
    if attr("readonly").is_some() {
        flags.push("read-only");
    }
    if attr("disabled").is_some() {
        flags.push("disabled");
    }
    if flag_multiple {
        flags.push("multiple");
    }
    if ty == Some("password") {
        flags.push("password");
    }
    if local == "textarea" {
        flags.push("multiline");
    }
    if attr("autofocus").is_some() {
        flags.push("autofocus");
    }
    if from_placeholder {
        flags.push("placeholder-label");
    }
    if local == "output" {
        flags.push("result");
    }
    c.flags = flags.into_iter().map(str::to_owned).collect();

    // The rules the page states.
    for name in [
        "pattern",
        "minlength",
        "maxlength",
        "min",
        "max",
        "step",
        "accept",
    ] {
        let Some(v) = attr(name) else {
            continue;
        };
        let v = if name == "pattern" {
            Some(v.to_owned()).filter(|v| !v.is_empty())
        } else {
            folded(v)
        };
        if let Some(v) = v {
            let rule = r.cut_text(format!("{name} {v}"));
            c.constraints.push(rule);
        }
    }
    if let Some(a) = attr("formaction").and_then(|a| r.address(a)) {
        c.constraints.push(format!("formaction {a}"));
    }
    if local == "output"
        && let Some(v) = attr("for").and_then(folded)
    {
        let rule = r.cut_text(format!("for {v}"));
        c.constraints.push(rule);
    }
    c
}
