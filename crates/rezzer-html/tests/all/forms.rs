// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Form controls as form fields (spec 10): one field per control, a radio group merged, anchors
//! unique across forms, a mark at each control's place, each form listed as an embedded entry,
//! secret values withheld.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{Block, FormField, Inline, LossReason, Role, Severity, Value, plain_text};

fn input<'a>(bytes: &'a [u8], caps: &'a Caps) -> BodyInput<'a> {
    BodyInput {
        bytes,
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base: None,
        resolver: None,
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: false,
        caps,
    }
}

fn run(i: &BodyInput<'_>) -> Body {
    read_body(
        i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    let caps = Caps::default();
    run(&input(html.as_bytes(), &caps))
}

fn field<'a>(body: &'a Body, name: &str) -> &'a FormField {
    body.fields
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no field {name}: {:?}", body.fields))
}

fn text(v: &str) -> Option<Value> {
    Some(Value::Text { value: v.into() })
}

fn marks_in(list: &[Inline], out: &mut Vec<String>) {
    for i in list {
        match i {
            Inline::AnchorMark { anchor } => out.push(anchor.0.clone()),
            Inline::Link { inlines, .. } => marks_in(inlines, out),
            _ => {}
        }
    }
}

fn walk<'a>(blocks: &'a [Block], f: &mut dyn FnMut(&'a Block)) {
    for b in blocks {
        f(b);
        match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => walk(blocks, f),
            Block::List { items, .. } => items.iter().for_each(|i| walk(i, f)),
            _ => {}
        }
    }
}

/// Every mark in the blocks, in output order.
fn marks(blocks: &[Block]) -> Vec<String> {
    let mut out = Vec::new();
    walk(blocks, &mut |b| match b {
        Block::Paragraph { inlines, .. }
        | Block::Heading { inlines, .. }
        | Block::Task { inlines, .. } => marks_in(inlines, &mut out),
        Block::Table { rows, .. } => rows
            .iter()
            .flatten()
            .for_each(|c| marks_in(&c.inlines, &mut out)),
        _ => {}
    });
    out
}

fn anchors(body: &Body) -> Vec<&str> {
    body.fields.iter().map(|f| f.anchor.0.as_str()).collect()
}

#[test]
fn radio_group_is_one_field() {
    let body = read(
        "<form><fieldset><legend>Size</legend>\
         <label><input type=radio name=size value=s> Small</label>\
         <label><input type=radio name=size value=m checked required> Medium</label>\
         <label><input type=radio name=size value=l> Large</label></fieldset>\
         <p><input type=radio name=other value=x id=o><label for=o>Other</label></p></form>",
    );
    assert_eq!(body.fields.len(), 2, "{:?}", body.fields);
    let size = field(&body, "size");
    assert_eq!(size.kind, "radio");
    assert_eq!(size.anchor.0, "field:form1/size");
    assert_eq!(size.value, text("m"));
    assert_eq!(
        size.options,
        ["s (Small)", "m (Medium)", "l (Large)"],
        "each button's value with its label"
    );
    // The labels name the buttons, not the group: they are in the options.
    assert_eq!(size.label, None);
    assert_eq!(size.group.as_deref(), Some("Size"));
    assert_eq!(size.flags, ["required"]);
    let other = field(&body, "other");
    assert_eq!(other.value, None);
    assert_eq!(other.options, ["x (Other)"]);
    // One mark per field, at its first button: anchors stay unique in the text.
    assert_eq!(
        marks(&body.blocks),
        ["field:form1/size", "field:form1/other"]
    );
    // Radios without a name are no group: each is a field of its own.
    let body = read("<form><input type=radio value=a><input type=radio value=b></form>");
    assert_eq!(body.fields.len(), 2, "{:?}", body.fields);
}

#[test]
fn select_in_a_sentence_keeps_the_sentence() {
    let body = read(
        "<form><p>Show <select name=n><option>10</option><option selected>25</option>\
         </select> entries</p></form>",
    );
    let paragraphs: Vec<&Block> = body
        .blocks
        .iter()
        .filter(|b| matches!(b, Block::Paragraph { .. }))
        .collect();
    assert_eq!(paragraphs.len(), 1, "{:?}", body.blocks);
    let Block::Paragraph { inlines, .. } = paragraphs[0] else {
        unreachable!()
    };
    assert_eq!(plain_text(inlines), "Show entries", "{inlines:?}");
    assert!(
        inlines.iter().any(|i| matches!(
            i,
            Inline::AnchorMark { anchor } if anchor.0 == "field:form1/n"
        )),
        "{inlines:?}"
    );
    let n = field(&body, "n");
    assert_eq!(n.kind, "combo");
    assert_eq!(n.value, text("25"));
    assert_eq!(n.options, ["10", "25"]);
}

#[test]
fn field_anchors_are_unique_across_forms() {
    let page = "<form><input name=q><input name=a><input name=a></form>\
                <form id=f2><input name=q></form>\
                <input name=z form=f2><input name=\"form1/a\"><input name=x>\
                <input><textarea></textarea>";
    let body = read(page);
    assert_eq!(
        anchors(&body),
        [
            "field:form1/q",
            "field:form1/a",
            "field:form1/a#2",
            "field:form2/q",
            "field:form2/z",
            // Outside any form: its name would give the anchor of a field of form 1.
            "field:form1/a#3",
            "field:x",
            // No name and no id: `field<n>` by its place among the fields.
            "field:field8",
            "field:field9",
        ]
    );
    assert_eq!(body.fields[7].name, "field8");
    // The marks in the text are those anchors, each once.
    let mut m = marks(&body.blocks);
    assert_eq!(m.len(), 9, "{m:?}");
    m.sort();
    m.dedup();
    assert_eq!(m.len(), 9, "{m:?}");
    // The anchor prefix of a mail body goes after `field:`.
    let caps = Caps::default();
    let mut i = input(page.as_bytes(), &caps);
    i.anchor_prefix = "p2-";
    let body = run(&i);
    assert_eq!(anchors(&body)[0], "field:p2-form1/q");
    assert_eq!(anchors(&body)[6], "field:p2-x");
    assert_eq!(marks(&body.blocks)[0], "field:p2-form1/q");
}

#[test]
fn field_cap_cut_is_a_warning_and_partial() {
    let page = "<form><input name=a><input name=b><input name=c></form>";
    let caps = Caps {
        max_fields: 2,
        ..Caps::default()
    };
    let body = run(&input(page.as_bytes(), &caps));
    assert_eq!(anchors(&body), ["field:form1/a", "field:form1/b"]);
    assert!(body.cut);
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("more than the cap of 2"))
        .unwrap_or_else(|| panic!("{:?}", body.losses));
    assert_eq!((l.severity, l.why), (Severity::Warning, LossReason::Limit));
    // A control not read leaves no mark.
    assert_eq!(marks(&body.blocks), ["field:form1/a", "field:form1/b"]);
    // Under the cap: whole, no loss.
    let caps = Caps {
        max_fields: 3,
        ..Caps::default()
    };
    let body = run(&input(page.as_bytes(), &caps));
    assert_eq!(body.fields.len(), 3);
    assert!(!body.cut);
}

/// The model of a body as JSON, every part that reaches the output.
fn json(body: &Body) -> String {
    let parts = [
        serde_json::to_string(&body.blocks),
        serde_json::to_string(&body.fields),
        serde_json::to_string(&body.embedded),
        serde_json::to_string(&body.page),
        serde_json::to_string(&body.losses),
        serde_json::to_string(&body.assets),
    ];
    parts.map(|p| p.expect("json")).join("\n")
}

#[test]
fn secret_values_appear_nowhere() {
    let mut controls = vec![
        (
            "<label>Password <input type=password name=pw value=PwSecretValue1></label>".to_owned(),
            "PwSecretValue1".to_owned(),
        ),
        (
            "<input type=hidden name=csrf value=HiddenSecretValue2>".to_owned(),
            "HiddenSecretValue2".to_owned(),
        ),
    ];
    for token in [
        "current-password",
        "new-password",
        "one-time-code",
        "cc-number",
        "cc-csc",
        "cc-exp",
        "cc-exp-month",
        "cc-exp-year",
    ] {
        let secret = format!("TokenSecret{}", token.replace('-', ""));
        controls.push((
            format!("<input name=a autocomplete=\"{token}\" value=\"{secret}\">"),
            secret,
        ));
    }
    controls.push((
        "<select name=s autocomplete=cc-exp-month><option selected>SelectSecret12</option>\
         </select>"
            .to_owned(),
        "SelectSecret12".to_owned(),
    ));
    controls.push((
        "<textarea name=t autocomplete=one-time-code>TextareaSecret34</textarea>".to_owned(),
        "TextareaSecret34".to_owned(),
    ));
    // A datalist that a secret field and a plain field share: withheld for both.
    controls.push((
        "<input name=c autocomplete=cc-number list=d><input name=p list=d>\
         <datalist id=d><option value=DatalistSecret56></datalist>"
            .to_owned(),
        "DatalistSecret56".to_owned(),
    ));
    for (control, secret) in &controls {
        let page = format!(
            "<form name=f action=/send method=post><h1>Form</h1>{control}<button>Send</button>\
             </form>"
        );
        let body = read(&page);
        let all = json(&body);
        let length = format!("{} characters", secret.chars().count());
        assert!(!all.contains(secret.as_str()), "{control}: {all}");
        assert!(!all.contains(&length), "{control}: a length in {all}");
        // The secret field says so, with no length.
        let withheld: Vec<&FormField> = body
            .fields
            .iter()
            .filter(|f| {
                f.format
                    .as_deref()
                    .is_some_and(|t| t.contains("value withheld"))
            })
            .collect();
        assert_eq!(withheld.len(), 1, "{control}: {:?}", body.fields);
        assert_eq!(withheld[0].value, None);
        assert!(withheld[0].options.is_empty());
        assert_eq!(body.page.counts.withheld, 1, "{control}");
        let l = body
            .losses
            .iter()
            .filter(|l| l.what.contains("withheld"))
            .collect::<Vec<_>>();
        assert_eq!(l.len(), 1, "{control}: {:?}", body.losses);
        assert_eq!(
            (l[0].severity, l[0].why),
            (Severity::Info, LossReason::Unsupported)
        );
        assert!(l[0].what.contains("1 form value"), "{:?}", l[0]);
        // The form entry names the fields, never a value.
        let form = body
            .embedded
            .iter()
            .find(|e| e.kind == "form")
            .unwrap_or_else(|| panic!("{:?}", body.embedded));
        assert!(
            !form
                .detail
                .as_deref()
                .unwrap_or("")
                .contains(secret.as_str()),
            "{form:?}"
        );
    }
    // The plain field that shares the secret datalist has no options.
    let body = read(
        "<input name=c autocomplete=cc-number list=d><input name=p list=d>\
         <datalist id=d><option value=x></datalist>",
    );
    assert!(field(&body, "p").options.is_empty(), "{:?}", body.fields);
    // Two secret fields: one loss counts both.
    let body = read("<input type=password name=a><input type=hidden name=b value=v>");
    assert_eq!(body.page.counts.withheld, 2);
    let l: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.what.contains("withheld"))
        .collect();
    assert_eq!(l.len(), 1, "{:?}", body.losses);
    assert!(l[0].what.contains("2 form values"), "{:?}", l[0]);
    assert_eq!(
        field(&body, "b").format.as_deref(),
        Some("hidden field, value withheld")
    );
    assert_eq!(
        field(&body, "a").format.as_deref(),
        Some("password, value withheld")
    );
    // No secret field: no such loss.
    let body = read("<input name=a value=v>");
    assert_eq!(body.page.counts.withheld, 0);
    assert!(!body.losses.iter().any(|l| l.what.contains("withheld")));
}

#[test]
fn form_is_listed_with_its_target_and_detail() {
    let body = read(
        "<form name=signup action=\"https://user:pw@example.org/send?x=1\" method=POST \
         enctype=multipart/form-data><input name=a><input name=b>\
         <input type=radio name=r value=1><input type=radio name=r value=2>\
         <button formaction=/other>Other</button></form>",
    );
    let forms: Vec<_> = body.embedded.iter().filter(|e| e.kind == "form").collect();
    assert_eq!(forms.len(), 1, "{:?}", body.embedded);
    assert_eq!(forms[0].name, "signup");
    assert_eq!(
        forms[0].target.as_deref(),
        Some("https://example.org/send?x=1")
    );
    assert_eq!(
        forms[0].detail.as_deref(),
        Some("post, multipart/form-data, 4 fields, a button sends to /other")
    );
    // The action resolved against the page's base; a form without a name is `form <k>`; one
    // field; no method stated: none written.
    let caps = Caps::default();
    let page = "<form><input name=a></form><form action=send id=two><input name=b></form>";
    let mut i = input(page.as_bytes(), &caps);
    i.base = Some("https://example.org/dir/page.html");
    let body = run(&i);
    let forms: Vec<_> = body.embedded.iter().filter(|e| e.kind == "form").collect();
    assert_eq!(forms[0].name, "form 1");
    assert_eq!(forms[0].target, None);
    assert_eq!(forms[0].detail.as_deref(), Some("1 field"));
    assert_eq!(forms[1].name, "two");
    assert_eq!(
        forms[1].target.as_deref(),
        Some("https://example.org/dir/send")
    );
    // A form that closes a dialog; a script address and a data address stored short; a form
    // without fields is not listed.
    let body = read(
        "<form method=dialog><button>Close</button></form>\
         <form action=\"javascript:alert(document.cookie)\"><input name=a></form>\
         <form action=\"data:text/html,<b>DataPayload</b>\"><input name=a></form>\
         <form action=/empty></form>",
    );
    let forms: Vec<_> = body.embedded.iter().filter(|e| e.kind == "form").collect();
    assert_eq!(forms.len(), 3, "{forms:?}");
    assert_eq!(forms[0].detail.as_deref(), Some("closes a dialog, 1 field"));
    assert_eq!(forms[1].target.as_deref(), Some("javascript:"));
    let data = forms[2].target.as_deref().unwrap_or("");
    assert!(data.starts_with("data:text/html"), "{data}");
    assert!(!json(&body).contains("DataPayload"));
    assert!(!json(&body).contains("cookie"));
}

#[test]
fn field_facts_in_words() {
    let body = read(
        "<form><fieldset><legend>Account</legend><fieldset><legend>Contact</legend>\
         <label>Mail <input type=email name=mail autocomplete=email required></label>\
         </fieldset></fieldset>\
         <input type=number name=n min=0 max=100 step=5 value=10>\
         <input type=date name=d min=2026-01-01>\
         <input name=code pattern=\"[A-Z]{3}\" minlength=3 maxlength=3 placeholder=ABC>\
         <input type=color name=c><input type=file name=f accept=\"image/*,.pdf\">\
         <input type=checkbox name=ok checked><input type=checkbox name=no value=y>\
         <output name=sum for=\"n d\">110</output><textarea name=t>Hello</textarea>\
         <input type=url name=u value=\"https://user:pw@example.org/\"></form>",
    );
    let mail = field(&body, "mail");
    assert_eq!(mail.label.as_deref(), Some("Mail"));
    assert_eq!(
        mail.format.as_deref(),
        Some("email address, autocomplete email")
    );
    assert_eq!(mail.group.as_deref(), Some("Account > Contact"));
    assert_eq!(mail.flags, ["required"]);
    let n = field(&body, "n");
    assert_eq!(
        n.format.as_deref(),
        Some("number from 0 to 100 in steps of 5")
    );
    assert_eq!(n.value, text("10"));
    assert_eq!(n.group, None);
    assert_eq!(
        field(&body, "d").format.as_deref(),
        Some("date from 2026-01-01")
    );
    let code = field(&body, "code");
    assert_eq!(
        code.format.as_deref(),
        Some("pattern `[A-Z]{3}`, minimum length 3, maximum length 3")
    );
    assert_eq!(code.label.as_deref(), Some("ABC"));
    assert_eq!(code.flags, ["placeholder-label"]);
    assert_eq!(field(&body, "c").format.as_deref(), Some("colour"));
    let f = field(&body, "f");
    assert_eq!(
        f.format.as_deref(),
        Some("file upload, accepts image/*,.pdf")
    );
    assert_eq!(f.value, None);
    let ok = field(&body, "ok");
    assert_eq!(
        (ok.kind.as_str(), ok.value.clone()),
        ("checkbox", text("on"))
    );
    let no = field(&body, "no");
    assert_eq!(
        (no.value.clone(), no.options.clone()),
        (None, vec!["y".to_owned()])
    );
    let sum = field(&body, "sum");
    assert_eq!(sum.role, Some(Role::Result));
    assert_eq!(sum.value, text("110"));
    assert_eq!(sum.format.as_deref(), Some("result of n d"));
    assert!(sum.flags.is_empty(), "{:?}", sum.flags);
    let t = field(&body, "t");
    assert_eq!(t.value, text("Hello"));
    assert_eq!(t.flags, ["multiline"]);
    let u = field(&body, "u");
    assert_eq!(u.value, text("https://example.org/"));
    assert_eq!(u.format.as_deref(), Some("web address"));
    // Option lists, field values and a textarea's text are not in the body.
    let shown: String = body
        .blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { inlines, .. } => plain_text(inlines),
            _ => String::new(),
        })
        .collect();
    assert!(!shown.contains("Hello"), "{shown}");
}

#[test]
fn a_label_holding_its_button_keeps_the_button_text() {
    // accname 1.2: a label's text is its content; the button it labels is not an embedded
    // control whose value replaces its text (rule 2E covers text boxes, lists and ranges
    // only), so the button's own text is part of the name, as a browser computes it.
    let body = read("<form><label>Name <button name=b>Clear</button></label></form>");
    let b = field(&body, "b");
    assert_eq!(b.label.as_deref(), Some("Name Clear"));
    assert_eq!(
        (b.kind.as_str(), b.value.clone()),
        ("button", text("Clear"))
    );
}

#[test]
fn a_radio_group_with_a_secret_button_is_withheld() {
    // One button of the group names a secret token: the whole group keeps no value and no
    // options (the checked value is one of them), counted once.
    let body = read(
        "<form><input type=radio name=e value=PlainOpt checked>\
         <input type=radio name=e value=SecretOpt autocomplete=cc-exp></form>",
    );
    assert_eq!(body.fields.len(), 1);
    let e = field(&body, "e");
    assert_eq!((e.value.clone(), e.options.len()), (None, 0));
    assert_eq!(
        e.format.as_deref(),
        Some("autocomplete cc-exp, value withheld")
    );
    assert_eq!(body.page.counts.withheld, 1);
    assert!(!json(&body).contains("PlainOpt"));
}

/// The work steps of reading `n` controls that all have the name `a`.
fn same_name_steps(n: usize) -> u64 {
    let page = format!("<form>{}</form>", "<input name=a>".repeat(n));
    let steps = || htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    let before = steps();
    let body = read(&page);
    let after = steps();
    assert_eq!(body.fields.len(), n);
    assert_eq!(
        body.fields[n - 1].anchor.0,
        format!("field:form1/a#{n}"),
        "{n}"
    );
    after - before
}

#[test]
fn same_named_fields_cost_linear_work() {
    if htmlparts::work_steps().is_none() {
        return;
    }
    let small = same_name_steps(1_000);
    let large = same_name_steps(10_000);
    // Ten times the controls cost about ten times the work, never a hundred times.
    assert!(large < small * 12, "{small} -> {large}");
    // A literal name with `#` takes its own anchor; the repeats go round it.
    let body = read(
        "<form><input name=a><input name=\"a#2\"><input name=a><input name=a>\
         <input name=\"a#2\"></form>",
    );
    assert_eq!(
        anchors(&body),
        [
            "field:form1/a",
            "field:form1/a#2",
            "field:form1/a#3",
            "field:form1/a#4",
            "field:form1/a#2#2",
        ]
    );
}

/// The page of `stop_while_writing_fields` read with a token that cancels after `questions`.
fn cancelled_fields(questions: u64) -> (Body, rezzer_limits::CancelToken) {
    let page = format!("<form>{}</form><p>after</p>", "<input name=a>".repeat(40));
    let caps = Caps::default();
    let token = rezzer_limits::CancelToken::after(questions);
    let budget = Budget::with_cancel(Limits::default(), token.clone());
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    (body, token)
}

#[test]
fn a_cancel_while_writing_fields_stops_them() {
    // The questions a whole read asks.
    let big = 1_000_000u64;
    let (whole, token) = cancelled_fields(big);
    assert_eq!(whole.fields.len(), 40);
    let mut left = 0u64;
    while !token.is_cancelled() {
        left += 1;
    }
    let asked = big - left;
    // Some cancel point falls inside the writing of the fields: it stops there, and the
    // controls after it are no fields and leave no mark.
    let hit = (0..asked).find_map(|q| {
        let (body, _) = cancelled_fields(q);
        body.losses
            .iter()
            .any(|l| l.what.contains("while writing the form fields"))
            .then_some(body)
    });
    let body = hit.expect("a cancel inside the field writing");
    assert!(body.fields.len() < 40, "{}", body.fields.len());
    assert!(body.cut);
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("while writing the form fields"))
        .unwrap();
    assert!(l.what.starts_with("the read was cancelled"), "{l:?}");
    let m = marks(&body.blocks);
    assert!(m.len() <= body.fields.len(), "{m:?}");
}

#[test]
fn fields_past_a_stop_are_counted_as_not_placed() {
    // A cancel after the forms were read but before the text reached every control: the
    // fields past the stop have no mark, and the loss counts each of them, none twice.
    let big = 1_000_000u64;
    let (_, token) = cancelled_fields(big);
    let mut left = 0u64;
    while !token.is_cancelled() {
        left += 1;
    }
    let asked = big - left;
    let mut seen = 0;
    for q in 0..asked {
        let (body, _) = cancelled_fields(q);
        let placed = marks(&body.blocks).len();
        let missing = body.fields.len() - placed;
        match not_placed(&body) {
            Some(what) => {
                let n: usize = what.split(' ').next().unwrap().parse().unwrap();
                assert_eq!(n, missing, "{q}: {what}");
                seen += 1;
            }
            None => assert_eq!(missing, 0, "{q}"),
        }
    }
    assert!(
        seen > 0,
        "no cancel point fell between the forms and the text"
    );
}

/// The work steps of the not-placed check for `n` fields whose controls are not shown.
fn unplaced_steps(n: usize) -> u64 {
    let page = format!(
        "<form><div hidden>{}</div></form>",
        "<input name=a>".repeat(n)
    );
    let steps = || htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    let before = steps();
    let body = read(&page);
    let after = steps();
    let what = not_placed(&body).unwrap_or_else(|| panic!("{:?}", body.losses));
    assert!(
        what.starts_with(&format!("{n} form fields not placed")),
        "{what}"
    );
    after - before
}

#[test]
fn unplaced_fields_cost_linear_work() {
    if htmlparts::work_steps().is_none() {
        return;
    }
    let small = unplaced_steps(1_000);
    let large = unplaced_steps(4_000);
    // Four times the fields cost about four times the work, never sixteen times.
    assert!(large <= small * 9 / 2, "{small} -> {large}");
}

#[test]
fn a_control_between_two_words_keeps_them_apart() {
    let line = |html: &str| -> String {
        let body = read(html);
        body.blocks
            .iter()
            .map(|b| match b {
                Block::Paragraph { inlines, .. } => plain_text(inlines),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join("|")
    };
    // A control is a box in the line: the words on both sides stay two words.
    assert_eq!(
        line(
            "<form><label><input type=radio name=r value=s>Small</label><label><input \
             type=radio name=r value=m>Medium</label></form>"
        ),
        "Small Medium"
    );
    assert_eq!(
        line("<p>Show<select name=n><option>1</option></select>entries</p>"),
        "Show entries"
    );
    // White space on one side is kept once.
    assert_eq!(
        line("<p>Show <select name=n><option>1</option></select>entries</p>"),
        "Show entries"
    );
    assert_eq!(
        line("<p>Show<select name=n><option>1</option></select> entries</p>"),
        "Show entries"
    );
    // A hidden input shows no box: the words join as the page shows them.
    assert_eq!(
        line("<p>ab<input type=hidden name=h value=v>cd</p>"),
        "abcd"
    );
}

/// The `what` of the loss about fields with no place in the text.
fn not_placed(body: &Body) -> Option<&str> {
    body.losses
        .iter()
        .find(|l| l.what.contains("not placed"))
        .map(|l| l.what.as_str())
}

#[test]
fn fields_with_no_place_in_the_text_are_counted() {
    // A control in a part the page does not show is a field with no mark; a hidden input has
    // no place by design and is not counted.
    let body = read(
        "<form><p>Name <input name=a></p><div hidden><input name=b>\
         <select name=c><option>x</select></div><input type=hidden name=d value=1></form>",
    );
    assert_eq!(marks(&body.blocks), ["field:form1/a"]);
    assert_eq!(body.fields.len(), 4);
    let what = not_placed(&body).unwrap_or_else(|| panic!("{:?}", body.losses));
    assert_eq!(
        what,
        "2 form fields not placed: no mark in the text shows where their controls stand; they \
         are listed with the form fields: field:form1/b, field:form1/c"
    );
    assert!(!what.contains("hidden"), "{what}");
    let loss = body.losses.iter().find(|l| l.what == what).unwrap();
    assert_eq!(
        (loss.severity, loss.why),
        (Severity::Info, LossReason::Unsupported)
    );
    // One is said in the singular.
    let body = read("<form><p>Name <input name=a></p><div hidden><input name=b></div></form>");
    assert_eq!(
        not_placed(&body),
        Some(
            "1 form field not placed: no mark in the text shows where its control stands; it \
             is listed with the form fields: field:form1/b"
        )
    );
    // Every field placed, or only hidden inputs: nothing to say.
    assert_eq!(
        not_placed(&read(
            "<form><input name=a><input type=hidden name=t></form>"
        )),
        None
    );
}

#[test]
fn a_loss_about_unplaced_fields_names_the_first_five() {
    let shown: String = (0..7).map(|k| format!("<input name=f{k}>")).collect();
    let body = read(&format!(
        "<form><div style=\"display:none\">{shown}</div></form>"
    ));
    let what = not_placed(&body).unwrap_or_else(|| panic!("{:?}", body.losses));
    assert!(
        what.starts_with("7 form fields not placed")
            && what.ends_with(
                "field:form1/f0, field:form1/f1, field:form1/f2, field:form1/f3, \
                 field:form1/f4 and 2 more"
            ),
        "{what}"
    );
}

#[test]
fn a_button_or_meter_between_two_words_keeps_them_apart() {
    let line = |html: &str| -> String {
        let body = read(html);
        body.blocks
            .iter()
            .map(|b| match b {
                Block::Paragraph { inlines, .. } => plain_text(inlines),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join("|")
    };
    // A button, a meter and a progress bar are boxes with edges: the words around them stay
    // apart, with white space or without.
    assert_eq!(
        line("<p>Press <button>Go</button>back to start.</p>"),
        "Press Go back to start."
    );
    assert_eq!(line("<p>Press<button>Go</button>back</p>"), "Press Go back");
    assert_eq!(
        line("<p>Press <button>Go</button> back</p>"),
        "Press Go back"
    );
    assert_eq!(
        line("<p>Level<meter value=0.5>half</meter>done</p>"),
        "Level half done"
    );
    assert_eq!(
        line("<p>Load<progress value=1 max=2>half</progress>ing</p>"),
        "Load half ing"
    );
    // Punctuation next to a box gets no space.
    assert_eq!(line("<p>Press <button>Go</button>.</p>"), "Press Go.");
    assert_eq!(line("<p>(<meter value=0.6>60%</meter>)</p>"), "(60%)");
    // An inline element is no box: the words join as the page shows them.
    assert_eq!(line("<p>a<span>b</span>c</p>"), "abc");
}

#[test]
fn a_label_from_text_with_a_button_keeps_the_words_apart() {
    let body = read(
        "<form><p><span id=lb>Press<button>Go</button>back</span> \
         <input name=x aria-labelledby=lb></p></form>",
    );
    assert_eq!(field(&body, "x").label.as_deref(), Some("Press Go back"));
    // Inline elements in the label text join.
    let body =
        read("<form><p><span id=lb>a<b>b</b>c</span> <input name=x aria-labelledby=lb></p></form>");
    assert_eq!(field(&body, "x").label.as_deref(), Some("abc"));
}
