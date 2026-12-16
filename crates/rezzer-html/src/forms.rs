// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The form controls of a page as form fields (spec 10): one [`FormField`] per control, the
//! buttons of a radio group merged into one field; each form with fields as an `Embedded`
//! entry of kind `form`. Nothing is ever submitted.
//!
//! Anchors (Rezzer's call 25): `field:<prefix>form<k>/<name>` for a control of the `k`th form
//! (1-based), `field:<prefix><name>` for one outside any form. An anchor already given gets
//! `#2`, `#3`, checked against every anchor of the body, so a control outside the forms named
//! `form1/a` cannot take the anchor of control `a` of form 1.
//!
//! Secret values (spec 10.4, Global Constraints): `htmlparts` never copies them; a secret field
//! says "value withheld" in its format, with no length, and is counted.

use std::collections::BTreeSet;

use htmlparts::{Forms, HControl, HForm};
use rezzer_model::{Anchor, Embedded, FormField, Role, Value};

use crate::work;

/// The fields of a page's forms and what the mapping needs of them.
#[derive(Debug, Default)]
pub(crate) struct FormsOut {
    pub(crate) fields: Vec<FormField>,
    /// One entry per form with fields, in document order.
    pub(crate) embedded: Vec<Embedded>,
    /// For each control (by its `ControlRef`): the index of its field.
    pub(crate) field_of: Vec<usize>,
    /// Secret fields whose value was withheld.
    pub(crate) withheld: u64,
    /// The clock stopped the writing: the controls after that point are no fields.
    pub(crate) stopped: bool,
}

/// Where the form addresses are resolved: the page's base, or the scheme of a base that was
/// too long to keep (an address that needs it is stored as written).
pub(crate) struct Bases<'a> {
    pub(crate) base: Option<&'a htmlparts::Base>,
    pub(crate) unknown: Option<&'a str>,
}

impl Bases<'_> {
    /// An address as written (already stored without login, `data:` payload or script body),
    /// resolved against the base when the base decides where it goes and is known.
    fn target(&self, written: &str) -> String {
        if let Some(sc) = self.unknown
            && htmlparts::needs_base(sc, written)
        {
            return written.to_owned();
        }
        match self.base {
            Some(b)
                if htmlparts::needs_base(
                    &htmlparts::scheme(b.as_str()).unwrap_or_default(),
                    written,
                ) =>
            {
                htmlparts::resolve_checked_with(Some(b), written)
                    .map(|r| htmlparts::stored_href(&r))
                    .unwrap_or_else(|_| written.to_owned())
            }
            _ => written.to_owned(),
        }
    }
}

/// The type of an `input` in words (spec 10.1); `None` for a type that says nothing more than
/// its kind (text, check box, radio button, buttons).
fn type_words(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "search" => "search",
        "tel" => "phone number",
        "url" => "web address",
        "email" => "email address",
        "password" => "password",
        "number" | "range" => "number",
        "date" => "date",
        "time" => "time",
        "datetime-local" => "date and time",
        "month" => "month",
        "week" => "week",
        "color" => "colour",
        "file" => "file upload",
        "hidden" => "hidden field",
        _ => return None,
    })
}

/// A pattern in backticks, with a run longer than any in it when it holds one.
fn code(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    if longest == 0 {
        return format!("`{text}`");
    }
    let fence = "`".repeat(longest + 1);
    format!("{fence} {text} {fence}")
}

/// The `format` of a field in words (spec 10.1): the type with its range, then the rules the
/// page states, the `autocomplete` tokens, and "value withheld" for a secret.
fn format(c: &HControl, bases: &Bases<'_>) -> Option<String> {
    let rule = |name: &str| {
        c.constraints
            .iter()
            .find_map(|r| r.strip_prefix(name).and_then(|v| v.strip_prefix(' ')))
    };
    let mut parts: Vec<String> = Vec::new();
    let mut head: Vec<String> = c
        .input_type
        .as_deref()
        .and_then(type_words)
        .map(str::to_owned)
        .into_iter()
        .collect();
    if let Some(v) = rule("min") {
        head.push(format!("from {v}"));
    }
    if let Some(v) = rule("max") {
        head.push(format!("to {v}"));
    }
    if let Some(v) = rule("step") {
        head.push(format!("in steps of {v}"));
    }
    if !head.is_empty() {
        parts.push(head.join(" "));
    }
    if let Some(v) = rule("pattern") {
        parts.push(format!("pattern {}", code(v)));
    }
    // A length rule is the page's, never the length of a value: said without "characters",
    // which only a value's length would need.
    if let Some(v) = rule("minlength") {
        parts.push(format!("minimum length {v}"));
    }
    if let Some(v) = rule("maxlength") {
        parts.push(format!("maximum length {v}"));
    }
    if let Some(v) = rule("accept") {
        parts.push(format!("accepts {v}"));
    }
    if let Some(v) = rule("formaction") {
        parts.push(format!("sends to {}", bases.target(v)));
    }
    if let Some(v) = rule("for") {
        parts.push(format!("result of {v}"));
    }
    if let Some(a) = &c.autocomplete {
        parts.push(format!("autocomplete {a}"));
    }
    if c.value_secret {
        parts.push(htmlparts::WITHHELD.to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// The flags of a field: the control's, `result` left out (it is the role).
fn flags(c: &HControl) -> Vec<String> {
    c.flags.iter().filter(|f| *f != "result").cloned().collect()
}

/// The anchors given so far in the document: in other bodies, and in this one.
struct Anchors<'p> {
    prefix: &'p str,
    used: &'p mut BTreeSet<String>,
    /// For each base anchor: the repeat number to try next. A repeat number is never tried
    /// twice for one base, so `n` controls of one name cost `n` tries, plus one for each
    /// anchor a literal name (`a#2`) took on the way.
    next: std::collections::BTreeMap<String, u64>,
}

impl Anchors<'_> {
    fn give(&mut self, form: Option<u32>, name: &str) -> Anchor {
        let base = match form {
            Some(k) => format!("field:{}form{}/{name}", self.prefix, u64::from(k) + 1),
            None => format!("field:{}{name}", self.prefix),
        };
        let mut n = self.next.get(&base).copied().unwrap_or(1);
        let mut a = if n == 1 {
            base.clone()
        } else {
            format!("{base}#{n}")
        };
        while self.used.contains(&a) {
            work::add(1);
            n += 1;
            a = format!("{base}#{n}");
        }
        self.next.insert(base, n + 1);
        self.used.insert(a.clone());
        Anchor(a)
    }
}

/// A field for one control (a radio button starts its group's field).
fn field(c: &HControl, name: String, anchor: Anchor, bases: &Bases<'_>) -> FormField {
    let radio = c.kind == "radio";
    FormField {
        anchor,
        name,
        // The labels of a group's buttons name the buttons: they go with the options. The
        // group's own name is its legend (the Group column) or its `name`.
        label: if radio { None } else { c.label.clone() },
        // A web page prints no label by a box of its own: the label is the `label` element.
        printed_label: None,
        kind: c.kind.clone(),
        value: c.value.clone().map(|value| Value::Text { value }),
        role: c
            .flags
            .iter()
            .any(|f| f == "result")
            .then_some(Role::Result),
        format: format(c, bases),
        calc_order: None,
        actions: Vec::new(),
        flags: flags(c),
        options: if radio {
            radio_option(c).into_iter().collect()
        } else {
            c.options.clone()
        },
        // The page keeps no export value apart from the text a choice shows: the options carry it.
        display: None,
        pages: Vec::new(),
        group: c.group.clone(),
    }
}

/// A radio button as an option of its group: its value with its label.
fn radio_option(c: &HControl) -> Option<String> {
    let value = c.options.first()?;
    Some(match c.label.as_deref().filter(|l| *l != value.as_str()) {
        Some(l) => format!("{value} ({l})"),
        None => value.clone(),
    })
}

/// Adds a radio button to its group's field; `secret` says whether the group is secret.
fn join_radio(f: &mut FormField, secret: &mut bool, c: &HControl, bases: &Bases<'_>) {
    if c.value_secret || *secret {
        // One secret button makes the group secret: its value is one of the options.
        f.value = None;
        f.options.clear();
        if !*secret {
            f.format = format(c, bases);
            *secret = true;
        }
    } else {
        f.options.extend(radio_option(c));
        if let Some(v) = &c.value {
            f.value = Some(Value::Text { value: v.clone() });
        }
    }
    for flag in flags(c) {
        if !f.flags.contains(&flag) {
            f.flags.push(flag);
        }
    }
    // The flags keep the order of the spec, whichever button brought them.
    let order = [
        "required",
        "read-only",
        "disabled",
        "multiple",
        "password",
        "multiline",
        "autofocus",
        "placeholder-label",
    ];
    f.flags
        .sort_by_key(|x| order.iter().position(|o| o == x).unwrap_or(order.len()));
}

/// Maps the forms and controls of a page into fields and form entries. `taken` holds the
/// anchors other bodies of the document gave; the field anchors are added to it.
/// `tick` is asked before each control; false stops the writing there: the controls after it
/// are no fields and leave no mark ([`FormsOut::stopped`]).
pub(crate) fn fields(
    forms: &Forms,
    prefix: &str,
    taken: &mut BTreeSet<String>,
    bases: &Bases<'_>,
    tick: &mut dyn FnMut() -> bool,
) -> FormsOut {
    let mut out = FormsOut::default();
    let mut anchors = Anchors {
        prefix,
        used: taken,
        next: std::collections::BTreeMap::new(),
    };
    // The field of each radio group: (form, name) -> field index.
    let mut groups: std::collections::BTreeMap<(Option<u32>, &str), usize> =
        std::collections::BTreeMap::new();
    // Whether each field's value is withheld.
    let mut secret: Vec<bool> = Vec::new();
    for c in &forms.controls {
        work::add(1);
        if !tick() {
            out.stopped = true;
            break;
        }
        if c.kind == "radio"
            && let Some(name) = c.name.as_deref()
            && let Some(&at) = groups.get(&(c.form, name))
        {
            join_radio(&mut out.fields[at], &mut secret[at], c, bases);
            out.field_of.push(at);
            continue;
        }
        let name = c
            .name
            .clone()
            .unwrap_or_else(|| format!("field{}", out.fields.len() + 1));
        let anchor = anchors.give(c.form, &name);
        let at = out.fields.len();
        if c.kind == "radio"
            && let Some(n) = c.name.as_deref()
        {
            groups.insert((c.form, n), at);
        }
        out.fields.push(field(c, name, anchor, bases));
        secret.push(c.value_secret);
        out.field_of.push(at);
    }
    out.withheld = secret.iter().filter(|s| **s).count() as u64;
    out.embedded = entries(forms, &out, bases);
    out
}

/// One `form` entry per form with fields (spec 10.2).
fn entries(forms: &Forms, out: &FormsOut, bases: &Bases<'_>) -> Vec<Embedded> {
    // The fields of each form, and the `formaction` addresses of its buttons.
    let mut count = vec![0u64; forms.forms.len()];
    let mut actions: Vec<Vec<String>> = vec![Vec::new(); forms.forms.len()];
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    for (c, &at) in forms.controls.iter().zip(&out.field_of) {
        work::add(1);
        let Some(k) = c.form.map(|k| k as usize).filter(|&k| k < count.len()) else {
            continue;
        };
        if seen.insert(at) {
            count[k] += 1;
        }
        if let Some(a) = c
            .constraints
            .iter()
            .find_map(|r| r.strip_prefix("formaction "))
        {
            let a = bases.target(a);
            if !actions[k].contains(&a) {
                actions[k].push(a);
            }
        }
    }
    let mut list = Vec::new();
    for (k, f) in forms.forms.iter().enumerate() {
        work::add(1);
        if count[k] == 0 {
            continue;
        }
        list.push(entry(k, f, count[k], &actions[k], bases));
    }
    list
}

fn entry(k: usize, f: &HForm, fields: u64, actions: &[String], bases: &Bases<'_>) -> Embedded {
    let mut detail: Vec<String> = Vec::new();
    match f.method.as_deref() {
        Some("dialog") => detail.push("closes a dialog".to_owned()),
        Some(m) => detail.push(m.to_owned()),
        // Not stated: the HTML default is not written as if the page said it.
        None => {}
    }
    if let Some(e) = &f.enctype {
        detail.push(e.clone());
    }
    detail.push(crate::plural::count(fields, "field", "fields"));
    for a in actions {
        detail.push(format!("a button sends to {a}"));
    }
    Embedded {
        kind: "form".into(),
        name: f.name.clone().unwrap_or_else(|| format!("form {}", k + 1)),
        detail: Some(detail.join(", ")),
        target: f.action.as_deref().map(|a| bases.target(a)),
        text: None,
    }
}
