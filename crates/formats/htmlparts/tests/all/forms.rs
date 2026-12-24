// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Form controls read before the walk (spec 10.1, R11): one test per row of the controls
//! table, the label order, groups, caps, secret values and the control places in the walk.

use htmlparts::{
    Caps, ControlMap, ControlRef, Forms, HBlock, HControl, HInline, Tree, WalkOptions, forms,
    hidden, parse_page, walk,
};

fn tree(html: &str) -> Tree {
    parse_page(html, false, &Caps::default(), &mut || true)
        .0
        .tree
}

fn read(html: &str) -> Forms {
    forms(&tree(html), &Caps::default(), &mut || true).0
}

fn read_caps(html: &str, caps: &Caps) -> Forms {
    forms(&tree(html), caps, &mut || true).0
}

/// The one control of a page.
fn one(html: &str) -> HControl {
    let f = read(html);
    assert_eq!(f.controls.len(), 1, "{:#?}", f.controls);
    f.controls.into_iter().next().unwrap()
}

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn text_like_inputs_are_text_with_their_type() {
    for (ty, want) in [
        ("text", "text"),
        ("search", "search"),
        ("tel", "tel"),
        ("url", "url"),
        ("email", "email"),
        ("TEXT", "text"),
        ("bogus", "text"),
    ] {
        let c = one(&format!(
            "<form><input type=\"{ty}\" name=\"q\" value=\"v\"></form>"
        ));
        assert_eq!(c.kind, "text", "{ty}");
        assert_eq!(c.input_type.as_deref(), Some(want), "{ty}");
        assert_eq!(c.name, s("q"));
        assert_eq!(c.value, s("v"));
        assert_eq!(c.form, Some(0));
        assert!(!c.value_secret);
    }
    // No type is a text input.
    let c = one("<input name=q value=v>");
    assert_eq!(c.kind, "text");
    assert_eq!(c.input_type.as_deref(), Some("text"));
    assert_eq!(c.form, None);
}

#[test]
fn a_text_input_takes_the_options_of_its_datalist() {
    let c = one(
        "<input name=c list=cities><datalist id=cities><option value=Berlin>\
         <option value=Paris label=\"City of light\"><option>Rome</option></datalist>",
    );
    assert_eq!(c.options, strings(&["Berlin", "Paris", "Rome"]));
}

#[test]
fn a_password_input_has_the_password_flag_and_no_value() {
    let c = one("<input type=password name=pw value=hunter2>");
    assert_eq!(c.kind, "text");
    assert_eq!(c.input_type.as_deref(), Some("password"));
    assert!(c.flags.contains(&"password".to_owned()), "{:?}", c.flags);
    assert!(c.value_secret);
    assert_eq!(c.value, None);
}

#[test]
fn number_and_range_keep_their_rules() {
    let c = one("<input type=range name=r min=0 max=100 step=5 value=20>");
    assert_eq!(c.kind, "text");
    assert_eq!(c.input_type.as_deref(), Some("range"));
    assert_eq!(c.value, s("20"));
    assert_eq!(c.constraints, strings(&["min 0", "max 100", "step 5"]));
    let c = one("<input type=number name=n min=1>");
    assert_eq!(c.input_type.as_deref(), Some("number"));
    assert_eq!(c.constraints, strings(&["min 1"]));
    assert_eq!(c.value, None);
}

#[test]
fn dates_and_times_keep_their_rules() {
    for ty in ["date", "time", "datetime-local", "month", "week"] {
        let c = one(&format!(
            "<input type={ty} name=d min=2026-01-01 max=2026-12-31 value=2026-05-05>"
        ));
        assert_eq!(c.kind, "text", "{ty}");
        assert_eq!(c.input_type.as_deref(), Some(ty));
        assert_eq!(c.value, s("2026-05-05"));
        assert_eq!(
            c.constraints,
            strings(&["min 2026-01-01", "max 2026-12-31"])
        );
    }
}

#[test]
fn a_colour_input_is_text() {
    let c = one("<input type=color name=c value=#ff0000>");
    assert_eq!(c.kind, "text");
    assert_eq!(c.input_type.as_deref(), Some("color"));
    assert_eq!(c.value, s("#ff0000"));
}

#[test]
fn a_checkbox_has_its_value_only_when_checked() {
    let c = one("<input type=checkbox name=a value=yes checked>");
    assert_eq!(c.kind, "checkbox");
    assert_eq!(c.value, s("yes"));
    assert_eq!(c.options, strings(&["yes"]));
    let c = one("<input type=checkbox name=a checked>");
    assert_eq!(c.value, s("on"));
    let c = one("<input type=checkbox name=a value=yes>");
    assert_eq!(c.value, None);
    assert_eq!(c.options, strings(&["yes"]));
}

#[test]
fn radio_buttons_are_one_control_each_with_their_value() {
    // The group is merged into one field by the adapter (C2b); here each button keeps its
    // value (in `options`) and its label.
    let f = read(
        "<form><label><input type=radio name=size value=s> Small</label>\
         <label><input type=radio name=size value=l checked> Large</label></form>",
    );
    assert_eq!(f.controls.len(), 2);
    assert!(f.controls.iter().all(|c| c.kind == "radio"));
    assert_eq!(f.controls[0].options, strings(&["s"]));
    assert_eq!(f.controls[0].value, None);
    assert_eq!(f.controls[0].label, s("Small"));
    assert_eq!(f.controls[1].value, s("l"));
    assert_eq!(f.controls[1].label, s("Large"));
}

#[test]
fn a_file_input_has_no_value_and_keeps_accept() {
    let c = one("<input type=file name=f value=C:\\x.txt accept=\"image/*,.pdf\" multiple>");
    assert_eq!(c.kind, "text");
    assert_eq!(c.input_type.as_deref(), Some("file"));
    assert_eq!(c.value, None);
    assert_eq!(c.constraints, strings(&["accept image/*,.pdf"]));
    assert!(c.flags.contains(&"multiple".to_owned()));
}

#[test]
fn a_hidden_input_is_listed_with_its_value_withheld() {
    let c = one("<form><input type=hidden name=token value=s3cr3t></form>");
    assert_eq!(c.kind, "text");
    assert_eq!(c.input_type.as_deref(), Some("hidden"));
    assert!(c.value_secret);
    assert_eq!(c.value, None);
}

#[test]
fn buttons_take_their_text_or_value() {
    let f = read(
        "<form action=/a><input type=submit name=go value=Send formaction=\"/b\">\
         <input type=reset value=Clear><input type=button value=Do>\
         <input type=image src=b.png alt=Search><button name=x>Save <b>now</b></button>\
         <button value=v></button></form>",
    );
    let kinds: Vec<&str> = f.controls.iter().map(|c| c.kind.as_str()).collect();
    assert_eq!(kinds, ["button"; 6]);
    let values: Vec<Option<&str>> = f.controls.iter().map(|c| c.value.as_deref()).collect();
    assert_eq!(
        values,
        [
            Some("Send"),
            Some("Clear"),
            Some("Do"),
            Some("Search"),
            Some("Save now"),
            Some("v")
        ]
    );
    assert_eq!(f.controls[0].constraints, strings(&["formaction /b"]));
    assert_eq!(f.controls[4].input_type, None);
}

#[test]
fn a_select_is_a_combo_or_a_list_with_group_labels() {
    let c = one(
        "<select name=car><optgroup label=German><option>Audi<option selected>BMW\
         </optgroup><option value=x label=Fiat>ignored</select>",
    );
    assert_eq!(c.kind, "combo");
    assert_eq!(c.options, strings(&["German: Audi", "German: BMW", "Fiat"]));
    assert_eq!(c.value, s("German: BMW"));
    // A single select with nothing selected shows its first option that is not disabled.
    let c = one("<select name=a><option disabled>A<option>B</select>");
    assert_eq!(c.value, s("B"));
    let c = one("<select name=a multiple><option selected>A<option>B<option selected>C</select>");
    assert_eq!(c.kind, "list");
    assert_eq!(c.value, s("A, C"));
    assert!(c.flags.contains(&"multiple".to_owned()));
    let c = one("<select name=a size=3><option>A</select>");
    assert_eq!(c.kind, "list");
    assert_eq!(c.value, None);
    let c = one("<select name=a size=1><option>A</select>");
    assert_eq!(c.kind, "combo");
}

#[test]
fn a_textarea_is_multiline_text() {
    let c =
        one("<textarea name=t minlength=2 maxlength=9 required>\nline one\nline two</textarea>");
    assert_eq!(c.kind, "text");
    assert_eq!(c.input_type, None);
    assert_eq!(c.value, s("line one\nline two"));
    assert!(c.flags.contains(&"multiline".to_owned()));
    assert!(c.flags.contains(&"required".to_owned()));
    assert_eq!(c.constraints, strings(&["minlength 2", "maxlength 9"]));
}

#[test]
fn an_xhtml_textarea_value_is_its_own_text_only() {
    // HTML: a textarea's value is its child text content. XHTML can give it element
    // children: their text is not the value (a browser does not show it in the box).
    let page = "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body>\
                <form><textarea name=\"t\">Own <b>CHILD</b>text</textarea></form></body></html>";
    let tree = parse_page(page, true, &Caps::default(), &mut || true)
        .0
        .tree;
    let f = forms(&tree, &Caps::default(), &mut || true).0;
    assert_eq!(f.controls.len(), 1, "{:#?}", f.controls);
    assert_eq!(f.controls[0].value, s("Own text"));
}

#[test]
fn a_textarea_value_under_the_depth_cap_is_its_own_text() {
    // XHTML: the cap lifts the text of an element in the textarea up into the textarea. It is
    // still not the textarea's own text.
    let page = "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body>\
                <form><textarea name=\"t\">Own<b>CHILD</b></textarea></form></body></html>";
    for depth in [5, 6, 64] {
        let caps = Caps {
            max_depth: depth,
            ..Caps::default()
        };
        let tree = parse_page(page, true, &caps, &mut || true).0.tree;
        let f = forms(&tree, &caps, &mut || true).0;
        assert_eq!(f.controls[0].value, s("Own"), "depth {depth}");
    }
    // A textarea at the cap: its own text was lifted out next to it, and is still its value.
    let page = "<form><textarea name=t>Kept text</textarea></form><p>after</p>";
    for depth in [4, 5, 64] {
        let caps = Caps {
            max_depth: depth,
            ..Caps::default()
        };
        let tree = parse_page(page, false, &caps, &mut || true).0.tree;
        // At depth 4 the cap lifted the textarea's text out of it.
        let mut stack = vec![tree.document()];
        let mut lifted = false;
        while let Some(n) = stack.pop() {
            lifted |= tree.lifted_from(n).is_some();
            stack.extend(tree.children(n));
        }
        assert_eq!(lifted, depth == 4, "depth {depth}");
        let f = read_caps_tree(page, &caps);
        assert_eq!(f.controls[0].value, s("Kept text"), "depth {depth}");
    }
}

fn read_caps_tree(html: &str, caps: &Caps) -> Forms {
    let tree = parse_page(html, false, caps, &mut || true).0.tree;
    forms(&tree, caps, &mut || true).0
}

#[test]
fn an_output_is_a_result_naming_its_inputs() {
    let c = one("<form><output name=sum for=\"a  b\">42</output></form>");
    assert_eq!(c.kind, "text");
    assert_eq!(c.value, s("42"));
    assert!(c.flags.contains(&"result".to_owned()));
    assert_eq!(c.constraints, strings(&["for a b"]));
}

#[test]
fn flags_and_constraints_are_read() {
    let c = one(
        "<input name=a required readonly disabled autofocus pattern=\"[0-9]+\" \
         minlength=1 maxlength=4 autocomplete=\"postal-code\">",
    );
    assert_eq!(
        c.flags,
        strings(&["required", "read-only", "disabled", "autofocus"])
    );
    assert_eq!(
        c.constraints,
        strings(&["pattern [0-9]+", "minlength 1", "maxlength 4"])
    );
    assert_eq!(c.autocomplete, s("postal-code"));
}

#[test]
fn the_name_is_the_name_else_the_id() {
    assert_eq!(one("<input name=a id=b>").name, s("a"));
    assert_eq!(one("<input id=b>").name, s("b"));
    assert_eq!(one("<input>").name, None);
}

#[test]
fn forms_are_listed_and_controls_find_their_form() {
    let f = read(
        "<form name=one action=\"https://u:p@x.example/send?a=1\" method=POST \
         enctype=\"multipart/form-data\"><input name=a></form>\
         <form id=two action=\"javascript:alert(1)\" method=dialog><input name=b></form>\
         <input name=c form=two><input name=d form=nothing>\
         <form action=\"data:text/html,<p>x</p>\" method=bogus enctype=bogus><input name=e></form>",
    );
    assert_eq!(f.forms.len(), 3);
    assert_eq!(f.forms[0].name, s("one"));
    assert_eq!(f.forms[0].action, s("https://x.example/send?a=1"));
    assert_eq!(f.forms[0].method, s("post"));
    assert_eq!(f.forms[0].enctype, s("multipart/form-data"));
    assert_eq!(f.forms[1].name, s("two"));
    assert_eq!(f.forms[1].action, s("javascript:"));
    assert_eq!(f.forms[1].method, s("dialog"));
    assert_eq!(f.forms[2].action, s("data:text/html;8 bytes"));
    assert_eq!(f.forms[2].method, None);
    assert_eq!(f.forms[2].enctype, None);
    let owners: Vec<Option<u32>> = f.controls.iter().map(|c| c.form).collect();
    assert_eq!(owners, [Some(0), Some(1), Some(1), None, Some(2)]);
}

#[test]
fn address_values_are_stored_as_addresses_are() {
    // A value that is an address goes through the stored form of an address: no login, no
    // `data:` payload, no script body.
    let f = read(
        "<input type=url name=a value=\"https://user:pw@x.example/p\">\
         <input name=b value=\" java\tscript:alert(1)\">\
         <input name=c value=\"data:text/plain,SECRETPAYLOAD\">\
         <input name=d value=\"JavaScript: the good parts\">",
    );
    let values: Vec<Option<&str>> = f.controls.iter().map(|c| c.value.as_deref()).collect();
    assert_eq!(
        values,
        [
            Some("https://x.example/p"),
            Some("javascript:"),
            Some("data:text/plain;13 bytes"),
            Some("JavaScript: the good parts"),
        ]
    );
}

#[test]
fn a_for_label_names_the_control_by_its_own_name() {
    // HTML-AAM: the control's name is the label element's name, by accname: its
    // `aria-labelledby`, else its `aria-label`, else its text, else its `title`.
    let f = read(
        "<input type=checkbox id=a><label for=a aria-label=\"Toggle Table of Contents\" \
         title=Toggle><svg><path d=M0/></svg></label>\
         <input id=b><label for=b aria-label=Named>Visible</label>\
         <input id=c><label for=c title=Titled><svg></svg></label>\
         <span id=n>Referenced</span><input id=d><label for=d aria-labelledby=n>Text</label>\
         <label aria-label=Holder>Shown <input name=e></label>",
    );
    let labels: Vec<Option<String>> = f.controls.iter().map(|c| c.label.clone()).collect();
    assert_eq!(
        labels,
        [
            s("Toggle Table of Contents"),
            s("Named"),
            s("Titled"),
            s("Referenced"),
            s("Holder"),
        ]
    );
}

#[test]
fn label_order() {
    // Spec 10.1: the label whose `for` names the control, else the label holding it, else
    // `aria-label`, else the `aria-labelledby` text, else `placeholder` (flagged), else
    // `title`. Text folded.
    let f = read(
        "<label for=a>  For\n label </label>\
         <label>Holding <input id=a aria-label=AL></label>\
         <label>Holding  <input id=b aria-label=AL title=T></label>\
         <input id=c aria-label=AL aria-labelledby=n placeholder=P title=T>\
         <input id=d aria-labelledby=\"n m\" placeholder=P title=T>\
         <input id=e placeholder=\" P  h \" title=T>\
         <input id=f title=T>\
         <input id=g>\
         <span id=n>Named</span><span id=m>by two</span>",
    );
    let labels: Vec<Option<&str>> = f.controls.iter().map(|c| c.label.as_deref()).collect();
    assert_eq!(
        labels,
        [
            Some("For label"),
            Some("Holding"),
            Some("AL"),
            Some("Named by two"),
            Some("P h"),
            Some("T"),
            None,
        ]
    );
    let from_placeholder: Vec<bool> = f
        .controls
        .iter()
        .map(|c| c.label_from_placeholder)
        .collect();
    assert_eq!(
        from_placeholder,
        [false, false, false, false, true, false, false]
    );
    assert!(
        f.controls[4]
            .flags
            .contains(&"placeholder-label".to_owned())
    );
}

#[test]
fn a_label_names_only_the_control_its_for_finds() {
    // `for` names the first element with that id; a label without `for` names its first
    // control only.
    let f = read(
        "<label for=x>L1</label><p id=x>not a control</p><input id=x>\
         <label>Both <input id=p><input id=q></label>",
    );
    let labels: Vec<Option<&str>> = f.controls.iter().map(|c| c.label.as_deref()).collect();
    assert_eq!(labels, [None, Some("Both"), None]);
}

#[test]
fn labelledby_is_bounded() {
    // A reference to itself, a cycle and a missing id never loop; the targets are read once
    // through an index; the joined text is cut at 200 characters.
    let long = "word ".repeat(100);
    let f = read(&format!(
        "<input id=a aria-labelledby=a value=v><span id=b aria-labelledby=c>B</span>\
         <span id=c aria-labelledby=b>C</span><input aria-labelledby=\"b c zz\">\
         <span id=l>{long}</span><input aria-labelledby=\"l l l\">"
    ));
    assert_eq!(f.controls[0].label, None);
    assert_eq!(f.controls[1].label, s("B C"));
    let long_label = f.controls[2].label.clone().unwrap();
    assert!(long_label.chars().count() <= 203, "{long_label}");
    assert!(long_label.ends_with("..."), "{long_label}");
}

#[test]
fn labelledby_work_is_linear_in_the_references() {
    // Many controls pointing at the same long target: the target is read once.
    let steps = |n: usize| {
        let page = format!(
            "<span id=t>{}</span>{}",
            "x ".repeat(2000),
            "<input aria-labelledby=\"t t t t t t t t t t t t t t t t t t\">".repeat(n)
        );
        let t = tree(&page);
        let before = htmlparts::work_steps();
        let _ = forms(&t, &Caps::default(), &mut || true);
        htmlparts::work_steps().zip(before).map(|(a, b)| a - b)
    };
    if let (Some(a), Some(b)) = (steps(100), steps(200)) {
        // Twice the controls: at most a bit over twice the work, not the target's text again
        // for each.
        assert!(b < a * 2 + 2_000, "{a} {b}");
        assert!(b < 200 * 18 * 40, "{b}");
    }
}

#[test]
fn fieldset_legends_give_the_group() {
    let f = read(
        "<fieldset><legend>Address</legend><input name=a>\
         <fieldset><legend> Street </legend><input name=b></fieldset>\
         <fieldset><input name=c></fieldset></fieldset><input name=d>",
    );
    let groups: Vec<Option<&str>> = f.controls.iter().map(|c| c.group.as_deref()).collect();
    assert_eq!(
        groups,
        [
            Some("Address"),
            Some("Address > Street"),
            Some("Address"),
            None
        ]
    );
}

#[test]
fn hidden_input_between_two_text_inputs_keeps_refs_right() {
    // R11: refs come from the map `forms` builds, not from walk order. The walk never shows
    // the hidden input, so a count in walk order would point the second text input at it.
    let t = tree(
        "<form><p>A <input name=a> B <input type=hidden name=h value=x> C <input name=c></p></form>",
    );
    let (f, map) = forms(&t, &Caps::default(), &mut || true);
    assert_eq!(f.controls.len(), 3);
    let h = hidden(&t, &[], &|_| false);
    let w = walk(
        &t,
        &h,
        &map,
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    );
    let mut refs = Vec::new();
    let mut stack: Vec<&HBlock> = w.blocks.iter().collect();
    while let Some(b) = stack.pop() {
        if let HBlock::Paragraph { inlines, .. } = b {
            for i in inlines {
                if let HInline::Control(r) = i {
                    refs.push(*r);
                }
            }
        }
    }
    let names: Vec<Option<&str>> = refs
        .iter()
        .map(|r| f.controls[r.0 as usize].name.as_deref())
        .collect();
    assert_eq!(names, [Some("a"), Some("c")]);
    for (node, r) in &map.0 {
        assert_eq!(f.controls[r.0 as usize].node, *node);
    }
}

#[test]
fn the_walk_places_controls_and_reads_no_values() {
    let t = tree(
        "<p>Show <select name=n><option>10<option>25</select> entries</p>\
         <p><textarea name=t>secret text</textarea></p><p><button name=b>Go</button></p>",
    );
    let (_, map) = forms(&t, &Caps::default(), &mut || true);
    let h = hidden(&t, &[], &|_| false);
    let w = walk(
        &t,
        &h,
        &map,
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    );
    let flat = format!("{:?}", w.blocks);
    assert!(!flat.contains("secret text"), "{flat}");
    assert!(!flat.contains("25"), "{flat}");
    assert!(flat.contains("Go"), "{flat}");
    match &w.blocks[0] {
        HBlock::Paragraph { inlines, .. } => {
            assert!(
                matches!(inlines[1], HInline::Control(ControlRef(0))),
                "{inlines:?}"
            );
        }
        b => panic!("{b:?}"),
    }
    assert_eq!(w.facts.not_read, 0);
    // Without the map the walk counts what it did not read, as before.
    let w = walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    );
    assert_eq!(w.facts.not_read, 2);
}

#[test]
fn controls_in_shadow_trees_count_and_template_content_does_not() {
    let f = read(
        "<div><template shadowrootmode=open><input name=inside></template></div>\
         <template><input name=inert></template><input name=out>",
    );
    let names: Vec<Option<&str>> = f.controls.iter().map(|c| c.name.as_deref()).collect();
    assert_eq!(names, [Some("inside"), Some("out")]);
}

#[test]
fn forms_fields_and_options_caps_both_ways() {
    let page = "<form><input name=a></form><form><input name=b><select name=s>\
                <option>1<option>2<option>3</select></form><input name=c>";
    // At the default caps nothing is cut.
    let f = read(page);
    assert_eq!(f.forms.len(), 2);
    assert_eq!(f.controls.len(), 4);
    assert_eq!(f.controls[2].options.len(), 3);
    assert!(f.cut.is_empty(), "{:?}", f.cut);
    // One form: the controls of the second form are not read (their owner is not listed),
    // the control outside any form is.
    let f = read_caps(
        page,
        &Caps {
            max_forms: 1,
            ..Caps::default()
        },
    );
    assert_eq!(f.forms.len(), 1);
    let names: Vec<Option<&str>> = f.controls.iter().map(|c| c.name.as_deref()).collect();
    assert_eq!(names, [Some("a"), Some("c")]);
    let hit = f.cut.iter().find(|h| h.cap == "forms").expect("forms cut");
    assert_eq!((hit.value, hit.max), (2, 1));
    // Two fields.
    let (f, map) = forms(
        &tree(page),
        &Caps {
            max_fields: 2,
            ..Caps::default()
        },
        &mut || true,
    );
    assert_eq!(f.controls.len(), 2);
    assert_eq!(map.0.len(), 2);
    let hit = f
        .cut
        .iter()
        .find(|h| h.cap == "fields")
        .expect("fields cut");
    assert_eq!((hit.value, hit.max), (4, 2));
    // Two options.
    let f = read_caps(
        page,
        &Caps {
            max_options: 2,
            ..Caps::default()
        },
    );
    assert_eq!(f.controls[2].options, strings(&["1", "2"]));
    let hit = f
        .cut
        .iter()
        .find(|h| h.cap == "options")
        .expect("options cut");
    assert_eq!((hit.value, hit.max), (3, 2));
    // At exactly the counts nothing is cut.
    let f = read_caps(
        page,
        &Caps {
            max_forms: 2,
            max_fields: 4,
            max_options: 3,
            ..Caps::default()
        },
    );
    assert!(f.cut.is_empty(), "{:?}", f.cut);
}

#[test]
fn values_are_cut_like_other_values() {
    let long = "v".repeat(50);
    let f = read_caps(
        &format!("<input name=a value={long}><textarea name=t>{long}</textarea>"),
        &Caps {
            max_value_chars: 10,
            ..Caps::default()
        },
    );
    assert_eq!(f.controls[0].value, s(&"v".repeat(10)));
    assert_eq!(f.controls[1].value, s(&"v".repeat(10)));
    assert!(f.cut.iter().any(|h| h.cap == "value_chars"), "{:?}", f.cut);
}

#[test]
fn form_caps_defaults_are_pinned() {
    let c = Caps::default();
    assert_eq!(c.max_forms, 1_000);
    assert_eq!(c.max_fields, 10_000);
    assert_eq!(c.max_options, 10_000);
}

/// Every secret kind: each value must be in no field of the control and of the forms.
fn assert_withheld(page: &str, secret: &str) {
    let f = read(page);
    assert_eq!(f.controls.len(), 1, "{page}");
    let c = &f.controls[0];
    assert!(c.value_secret, "{page}");
    assert_eq!(c.value, None, "{page}");
    let all = format!("{f:?}");
    assert!(!all.contains(secret), "{page}: {all}");
}

#[test]
fn secret_values_are_never_copied_password() {
    assert_withheld(
        "<input type=password name=p value=PW_SECRET_1>",
        "PW_SECRET_1",
    );
    assert_withheld(
        "<input type=PassWord name=p value=PW_SECRET_2>",
        "PW_SECRET_2",
    );
}

#[test]
fn secret_values_are_never_copied_hidden() {
    assert_withheld(
        "<input type=hidden name=csrf value=HIDDEN_SECRET>",
        "HIDDEN_SECRET",
    );
    // An address in a hidden field is withheld too, not stored as an address.
    assert_withheld(
        "<input type=hidden name=next value=\"https://x.example/TOKEN_IN_URL\">",
        "TOKEN_IN_URL",
    );
}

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

fn token_case(token: &str) {
    let secret = format!("SECRET_{}", token.replace('-', "_").to_uppercase());
    // On an input, in a token list with a section and a mode, in any case.
    assert_withheld(
        &format!("<input name=a autocomplete=\"{token}\" value={secret}>"),
        &secret,
    );
    assert_withheld(
        &format!(
            "<input name=a autocomplete=\"section-a billing {}\" value={secret}>",
            token.to_uppercase()
        ),
        &secret,
    );
    // On a textarea and on a select, whose selected option is the value.
    assert_withheld(
        &format!("<textarea name=a autocomplete={token}>{secret}</textarea>"),
        &secret,
    );
    // On a select, whose selected option is the value: a select with one option or one
    // option selected shows it, so the options of a secret select are not kept either.
    assert_withheld(
        &format!("<select name=a autocomplete={token}><option>x<option selected>{secret}</select>"),
        &secret,
    );
    assert_withheld(
        &format!("<select name=a autocomplete={token}><option>{secret}</select>"),
        &secret,
    );
    // A datalist of a secret field holds values the page offers for it (saved card numbers).
    let page = format!(
        "<input name=a autocomplete={token} list=l><datalist id=l><option value={secret}>\
         </datalist>"
    );
    assert_withheld(&page, &secret);
}

#[test]
fn secret_values_are_never_copied_current_password() {
    token_case("current-password");
}

#[test]
fn secret_values_are_never_copied_new_password() {
    token_case("new-password");
}

#[test]
fn secret_values_are_never_copied_one_time_code() {
    token_case("one-time-code");
}

#[test]
fn secret_values_are_never_copied_cc_number() {
    token_case("cc-number");
}

#[test]
fn secret_values_are_never_copied_cc_csc() {
    token_case("cc-csc");
}

#[test]
fn secret_values_are_never_copied_cc_exp() {
    token_case("cc-exp");
}

#[test]
fn secret_values_are_never_copied_cc_exp_month() {
    token_case("cc-exp-month");
}

#[test]
fn secret_values_are_never_copied_cc_exp_year() {
    token_case("cc-exp-year");
}

#[test]
fn every_secret_token_is_tested() {
    // The list above is the list of the Global Constraints.
    assert_eq!(SECRET_TOKENS.len(), 8);
    for t in SECRET_TOKENS {
        token_case(t);
    }
}

#[test]
fn a_secret_inside_a_label_or_a_labelledby_target_is_not_copied() {
    // A label holding a secret textarea or select names the other control: the secret text
    // is never label text.
    let f = read(
        "<label>Card <input name=a><textarea autocomplete=cc-number>4111SECRET</textarea>\
         </label><span id=n>Exp <select autocomplete=cc-exp-month><option selected>SECRETMONTH\
         </select></span><input name=b aria-labelledby=n>",
    );
    // The options of a secret select are withheld with its value.
    let all = format!("{f:?}");
    assert!(!all.contains("4111SECRET"), "{all}");
    assert!(!all.contains("SECRETMONTH"), "{all}");
    assert_eq!(f.controls[0].label, s("Card"));
    assert_eq!(f.controls[3].label, s("Exp"));
}

#[test]
fn a_controls_place_writes_no_white_space_of_its_own() {
    // Two buttons with spaces inside and between: one space between their texts, as shown.
    let t = tree("<p><button> Yes </button> <button> No </button></p><p><input name=a> after</p>");
    let (_, map) = forms(&t, &Caps::default(), &mut || true);
    let h = hidden(&t, &[], &|_| false);
    let w = walk(
        &t,
        &h,
        &map,
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    );
    let texts: Vec<String> = w
        .blocks
        .iter()
        .map(|b| match b {
            HBlock::Paragraph { inlines, .. } => inlines
                .iter()
                .map(|i| match i {
                    HInline::Text { text, .. } => text.clone(),
                    HInline::Control(r) => format!("[{}]", r.0),
                    other => format!("{other:?}"),
                })
                .collect(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(texts, ["[0]Yes [1]No", "[2]after"]);
}

#[test]
fn the_selected_options_are_kept_only_up_to_the_value_cut() {
    let page = format!(
        "<select name=a multiple>{}</select>",
        "<option selected>abcd".repeat(50)
    );
    let f = read_caps(
        &page,
        &Caps {
            max_value_chars: 10,
            ..Caps::default()
        },
    );
    assert_eq!(f.controls[0].value, s("abcd, abcd"));
    assert!(f.cut.iter().any(|h| h.cap == "value_chars"), "{:?}", f.cut);
    // One long selected option is kept, cut.
    let f = read_caps(
        &format!(
            "<select name=a multiple><option selected>{}</select>",
            "x".repeat(30)
        ),
        &Caps {
            max_value_chars: 10,
            ..Caps::default()
        },
    );
    assert_eq!(f.controls[0].value, s(&"x".repeat(10)));
    // With room for all, all are kept.
    let f = read(&page);
    assert_eq!(
        f.controls[0].value.as_deref().map(|v| v.len()),
        Some(50 * 6 - 2)
    );
}

/// No field of any control holds `secret`.
fn assert_no_name_leak(page: &str, secret: &str) {
    let f = read(page);
    let all = format!("{f:?}");
    assert!(!all.contains(secret), "{page}: {all}");
}

#[test]
fn names_never_read_option_optgroup_or_datalist_text() {
    // An `aria-labelledby` to an option or an optgroup of a secret select, a label holding a
    // secret field's datalist, an `aria-labelledby` to that datalist.
    assert_no_name_leak(
        "<form><select name=cc autocomplete=cc-number><option id=o selected>4111OPT</option>\
         </select><input name=x aria-labelledby=o></form>",
        "4111OPT",
    );
    assert_no_name_leak(
        "<select name=cc autocomplete=cc-exp><optgroup id=g label=L><option selected>EXPGRP\
         </option></optgroup></select><input name=x aria-labelledby=g>",
        "EXPGRP",
    );
    assert_no_name_leak(
        "<label>Card <input name=c autocomplete=cc-number list=d><datalist id=d><option>4111DL\
         </option></datalist></label>",
        "4111DL",
    );
    assert_no_name_leak(
        "<input name=c autocomplete=cc-number list=d><datalist id=d><option>4111DL2</option>\
         </datalist><input name=y aria-labelledby=d>",
        "4111DL2",
    );
    // An `aria-labelledby` to a secret textarea and to a hidden input.
    assert_no_name_leak(
        "<textarea id=t autocomplete=one-time-code>OTC_TEXT</textarea>\
         <input name=y aria-labelledby=t>",
        "OTC_TEXT",
    );
    assert_no_name_leak(
        "<input type=hidden id=h name=h value=HIDDEN_VAL><input name=y aria-labelledby=h>",
        "HIDDEN_VAL",
    );
    // An option of a plain select is no name text either (a value, spec 10.3).
    let f =
        read("<select name=s><option id=o>Plain</option></select><input name=y aria-labelledby=o>");
    assert_eq!(f.controls[1].label, None);
}

#[test]
fn a_secret_controls_subtree_is_never_name_text() {
    // A secret button or output: its text is its value, withheld, and no name reads it.
    assert_no_name_leak(
        "<button id=b autocomplete=cc-number>BTN_SECRET</button><input name=y aria-labelledby=b>\
         <label>L <output autocomplete=cc-csc>OUT_SECRET</output><input name=z></label>",
        "_SECRET",
    );
}

#[test]
fn value_secret_means_no_value_for_every_kind() {
    let kinds = [
        "<input name=a autocomplete=cc-number value=V_SECRET>",
        "<input type=checkbox name=a checked autocomplete=cc-number value=V_SECRET>",
        "<input type=radio name=a checked autocomplete=cc-number value=V_SECRET>",
        "<input type=submit autocomplete=one-time-code value=V_SECRET>",
        "<input type=reset autocomplete=one-time-code value=V_SECRET>",
        "<input type=button autocomplete=one-time-code value=V_SECRET>",
        "<input type=image autocomplete=one-time-code alt=V_SECRET src=i.png>",
        "<input type=file autocomplete=cc-number value=V_SECRET>",
        "<input type=range autocomplete=cc-exp-month value=7 min=1 max=12>",
        "<button autocomplete=cc-number>V_SECRET</button>",
        "<button autocomplete=cc-number value=V_SECRET></button>",
        "<output autocomplete=cc-csc>V_SECRET</output>",
        "<select autocomplete=cc-exp><option selected>V_SECRET</select>",
        "<textarea autocomplete=cc-csc>V_SECRET</textarea>",
    ];
    for page in kinds {
        let f = read(page);
        let c = &f.controls[0];
        assert!(c.value_secret, "{page}");
        assert_eq!(c.value, None, "{page}");
        assert!(c.options.is_empty(), "{page}");
        assert!(!format!("{f:?}").contains("V_SECRET"), "{page}: {f:?}");
    }
}

#[test]
fn a_secret_buttons_text_is_not_shown_in_the_walk() {
    let t = tree("<p>Pay <button autocomplete=cc-number>BTN_SECRET</button> now</p>");
    let (_, map) = forms(&t, &Caps::default(), &mut || true);
    let h = hidden(&t, &[], &|_| false);
    let w = walk(
        &t,
        &h,
        &map,
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    );
    let all = format!("{:?}", w.blocks);
    assert!(!all.contains("BTN_SECRET"), "{all}");
    assert!(all.contains("Pay"), "{all}");
}

#[test]
fn a_datalist_shared_with_a_secret_field_is_withheld_everywhere() {
    let f = read(
        "<input name=c autocomplete=cc-number list=d><input name=p list=d>\
         <datalist id=d><option value=4111SHARED></datalist>",
    );
    assert!(!format!("{f:?}").contains("4111SHARED"), "{f:?}");
    // A datalist no secret field names is read.
    let f = read("<input name=p list=d><datalist id=d><option value=Berlin></datalist>");
    assert_eq!(f.controls[0].options, strings(&["Berlin"]));
}

#[test]
fn below_the_depth_cap_a_control_keeps_its_form_label_and_group() {
    // The cap flattens the tree: the control's tree parent is no longer its form, fieldset
    // or label. Its page parent still is.
    let caps = Caps {
        max_depth: 6,
        ..Caps::default()
    };
    let page = "<form name=f><div><div><fieldset><legend>Group</legend><div><div><label>Name \
                <span><span><input name=a></span></span></label></div></div></fieldset></div>\
                </div></form><input name=out>";
    let t = parse_page(page, false, &caps, &mut || true).0.tree;
    let f = forms(&t, &caps, &mut || true).0;
    let a = &f.controls[0];
    assert_eq!(a.name, s("a"));
    // The form comes from the page parent: the control is not read as outside its form.
    assert_eq!(a.form, Some(0), "{f:?}");
    assert_eq!(f.controls[1].form, None);
    // The legend's and the label's text were cut by the cap (lifted next to them, not in
    // them): never guessed, said in a named loss.
    assert_eq!(a.group, None, "{f:?}");
    assert_eq!(a.label, None, "{f:?}");
    let hit = f
        .cut
        .iter()
        .find(|h| h.cap == "depth_names")
        .expect("a named loss");
    assert_eq!(hit.value, 1);
    // A cap above the fieldset and the label reads them whole, with no loss.
    let caps = Caps {
        max_depth: 14,
        ..Caps::default()
    };
    let t = parse_page(page, false, &caps, &mut || true).0.tree;
    let f = forms(&t, &caps, &mut || true).0;
    assert_eq!(f.controls[0].form, Some(0));
    assert_eq!(f.controls[0].group, s("Group"));
    assert_eq!(f.controls[0].label, s("Name"));
    assert!(f.cut.iter().all(|h| h.cap != "depth_names"), "{:?}", f.cut);
    // A form the cap lifted too: its controls are lifted next to it and still read as in it,
    // the control after it is not.
    let caps = Caps {
        max_depth: 4,
        ..Caps::default()
    };
    let deep = "<div><div><div><form name=deep><div><span><input name=in></span></div>\
                </form><input name=after></div></div></div>";
    let t = parse_page(deep, false, &caps, &mut || true).0.tree;
    let f = forms(&t, &caps, &mut || true).0;
    assert_eq!(f.forms.len(), 1);
    assert_eq!(f.controls[0].name, s("in"));
    assert_eq!(f.controls[0].form, Some(0), "{f:?}");
    assert_eq!(f.controls[1].name, s("after"));
    assert_eq!(f.controls[1].form, None, "{f:?}");
    // The same page under the default caps reads the same.
    let g = read(page);
    assert_eq!(g.controls[0].form, Some(0));
    assert_eq!(g.controls[0].group, s("Group"));
    assert_eq!(g.controls[0].label, s("Name"));
}

#[test]
fn forms_stop_when_the_clock_says_so() {
    // The clock is read once per form, per control found, per control built and per option:
    // it can stop the reading, and the controls read before the stop are whole and placed.
    let page = format!(
        "<form>{}<select name=s>{}</select></form><p>no form work</p>",
        "<input name=a>".repeat(100),
        "<option>o</option>".repeat(100)
    );
    let t = tree(&page);
    let mut asked = 0u32;
    let (f, _) = forms(&t, &Caps::default(), &mut || {
        asked += 1;
        true
    });
    assert!(!f.stopped);
    assert_eq!(f.controls.len(), 101);
    // 1 form, 101 controls found and built, 100 options.
    assert_eq!(asked, 1 + 101 + 101 + 100);
    for stop_at in [1u32, 150, asked] {
        let mut n = 0u32;
        let (f, map) = forms(&t, &Caps::default(), &mut || {
            n += 1;
            n < stop_at
        });
        assert!(f.stopped, "{stop_at}");
        assert!(f.controls.len() < 101, "{stop_at}: {}", f.controls.len());
        assert_eq!(map.0.len(), f.controls.len());
    }
    // A page with no controls reads no clock.
    let mut asked = 0u32;
    let _ = forms(
        &tree("<p>text</p>".repeat(50).as_str()),
        &Caps::default(),
        &mut || {
            asked += 1;
            true
        },
    );
    assert_eq!(asked, 0);
}

/// The controls and cut of `page` read under a depth cap.
fn read_depth(page: &str, depth: u32) -> Forms {
    let caps = Caps {
        max_depth: depth,
        ..Caps::default()
    };
    let t = parse_page(page, false, &caps, &mut || true).0.tree;
    forms(&t, &caps, &mut || true).0
}

#[test]
fn a_for_label_or_labelledby_target_cut_by_the_depth_cap_is_a_named_loss() {
    let deep = |inner: &str| format!("<div><div><div><div>{inner}</div></div></div></div>");
    let for_label =
        deep("<label for=x><span><span><b>FORLABEL</b></span></span></label><input id=x name=x>");
    let target = deep(
        "<div id=d>Card <span><span><b>No</b></span></span></div><input name=y aria-labelledby=d>",
    );
    for cap in 3..=7 {
        for (page, name) in [(&for_label, "x"), (&target, "y")] {
            let f = read_depth(page, cap);
            let c = f
                .controls
                .iter()
                .find(|c| c.name == s(name))
                .expect("the control");
            assert_eq!(c.label, None, "{cap} {f:?}");
            let hit = f.cut.iter().find(|h| h.cap == "depth_names");
            assert_eq!(hit.map(|h| h.value), Some(1), "{cap} {f:?}");
        }
    }
    // Above the cap both read whole, with no loss.
    let f = read_depth(&for_label, 12);
    assert_eq!(f.controls[0].label, s("FORLABEL"));
    assert!(f.cut.is_empty(), "{:?}", f.cut);
    let f = read_depth(&target, 12);
    assert_eq!(f.controls[0].label, s("Card No"));
    assert!(f.cut.is_empty(), "{:?}", f.cut);
}

#[test]
fn secrecy_never_depends_on_a_cap() {
    // The secret field's form is over the forms cap: the field is not read, but the datalist
    // it names stays withheld for the plain field that shares it.
    let caps = Caps {
        max_forms: 1,
        ..Caps::default()
    };
    let f = read_caps(
        "<form name=one></form><form name=two><input autocomplete=cc-number list=d name=c>\
         </form><input name=p list=d><datalist id=d><option value=4111OVERFORMS></datalist>",
        &caps,
    );
    assert_eq!(f.controls.len(), 1, "{f:?}");
    assert!(!format!("{f:?}").contains("4111OVERFORMS"), "{f:?}");
    // The secret field is over the fields cap: the same.
    let caps = Caps {
        max_fields: 1,
        ..Caps::default()
    };
    let f = read_caps(
        "<input name=p list=d><input autocomplete=cc-number list=d name=c value=4111VALUE>\
         <datalist id=d><option value=4111OVERFIELDS></datalist>",
        &caps,
    );
    assert_eq!(f.controls.len(), 1, "{f:?}");
    let all = format!("{f:?}");
    assert!(
        !all.contains("4111OVERFIELDS") && !all.contains("4111VALUE"),
        "{all}"
    );
    // A secret button over the fields cap still shows no text in the walk, and no name reads it.
    let page = "<input name=a><p>Pay <button id=b autocomplete=cc-number>BTNOVERCAP</button></p>\
                <input name=z aria-labelledby=b>";
    let t = tree(page);
    let (f, map) = forms(&t, &caps, &mut || true);
    let h = hidden(&t, &[], &|_| false);
    let w = walk(&t, &h, &map, &WalkOptions::default(), &caps, &mut || true);
    let all = format!("{f:?} {:?}", w.blocks);
    assert!(!all.contains("BTNOVERCAP"), "{all}");
}

#[test]
fn options_past_the_cap_are_counted_and_a_late_selected_one_still_read() {
    let caps = Caps {
        max_options: 2,
        ..Caps::default()
    };
    let f = read_caps(
        "<select name=s><option>A<option>B<option>C<option selected>D<option>E</select>",
        &caps,
    );
    let c = &f.controls[0];
    assert_eq!(c.options, strings(&["A", "B"]));
    assert_eq!(c.value, s("D"));
    let hit = f
        .cut
        .iter()
        .find(|h| h.cap == "options")
        .expect("options cut");
    assert_eq!(hit.value, 5);
}
