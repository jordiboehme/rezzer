// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Secret form values through the whole pipeline (Global Constraints, spec 10.4): the value of
//! a `password` or `hidden` input and of a field whose `autocomplete` names a secret is in no
//! Markdown, no model JSON and no loss, and no length of it is given anywhere.

use rezzer_model::Registry;
use rezzer_pipeline::{Config, OutputKind, Pipeline, Request};
use rezzer_read_html::HtmlReader;

fn pipeline() -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(HtmlReader));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    Pipeline::new(config, registry)
}

/// Reads `body` in a page as Markdown and as JSON and checks that `secret` (and its length
/// written as a number of characters) is nowhere in either, nor in a loss.
fn assert_nowhere(body: &str, secret: &str) {
    let page = format!(
        "<!DOCTYPE html><html><head><title>t</title></head><body><h1>Form</h1>\
         <form action=\"/send\" method=post>{body}<button>Send</button></form></body></html>"
    );
    let md = pipeline().run_bytes(
        "page.html",
        page.clone().into_bytes(),
        None,
        &Request::default(),
    );
    let doc = md.document.as_ref().expect("a document");
    let markdown = md.markdown_pages.concat();
    assert!(markdown.contains("Form"), "{markdown}");
    let json = pipeline()
        .run_bytes(
            "page.html",
            page.into_bytes(),
            None,
            &Request {
                output: OutputKind::Json,
                ..Request::default()
            },
        )
        .json
        .expect("json");
    let losses: Vec<String> = doc.losses.iter().map(|l| l.what.clone()).collect();
    let length = format!("{} characters", secret.chars().count());
    for (what, text) in [
        ("markdown", markdown.as_str()),
        ("json", json.as_str()),
        ("losses", &losses.join("\n")),
    ] {
        assert!(
            !text.contains(secret),
            "{body}: the secret is in the {what}"
        );
        assert!(!text.contains(&length), "{body}: a length is in the {what}");
    }
}

#[test]
fn a_password_value_appears_nowhere() {
    assert_nowhere(
        "<label>Password <input type=password name=pw value=Hunter2Secret></label>",
        "Hunter2Secret",
    );
}

#[test]
fn a_hidden_value_appears_nowhere() {
    assert_nowhere(
        "<input type=hidden name=authenticity_token value=CsrfTokenSecretValue>",
        "CsrfTokenSecretValue",
    );
}

fn token(token: &str) {
    let secret = format!("Secret{}", token.replace('-', ""));
    assert_nowhere(
        &format!("<input name=a autocomplete=\"{token}\" value=\"{secret}\">"),
        &secret,
    );
    assert_nowhere(
        &format!("<textarea name=a autocomplete=\"{token}\">{secret}</textarea>"),
        &secret,
    );
    assert_nowhere(
        &format!("<select name=a autocomplete=\"{token}\"><option>{secret}</option></select>"),
        &secret,
    );
}

#[test]
fn a_current_password_value_appears_nowhere() {
    token("current-password");
}

#[test]
fn a_new_password_value_appears_nowhere() {
    token("new-password");
}

#[test]
fn a_one_time_code_value_appears_nowhere() {
    token("one-time-code");
}

#[test]
fn a_cc_number_value_appears_nowhere() {
    token("cc-number");
}

#[test]
fn a_cc_csc_value_appears_nowhere() {
    token("cc-csc");
}

#[test]
fn a_cc_exp_value_appears_nowhere() {
    token("cc-exp");
}

#[test]
fn a_cc_exp_month_value_appears_nowhere() {
    token("cc-exp-month");
}

#[test]
fn a_cc_exp_year_value_appears_nowhere() {
    token("cc-exp-year");
}

#[test]
fn form_controls_are_form_fields() {
    // The controls are written as form fields: the interim loss that counted them is gone.
    let page = "<!DOCTYPE html><html><body><form><input name=a><select name=s><option>x\
                </select><textarea name=t>y</textarea></form></body></html>";
    let out = pipeline().run_bytes(
        "page.html",
        page.as_bytes().to_vec(),
        None,
        &Request::default(),
    );
    let doc = out.document.expect("a document");
    let names: Vec<&str> = doc.facets.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["a", "s", "t"]);
    let losses: Vec<String> = doc.losses.iter().map(|l| l.what.clone()).collect();
    assert!(
        !losses.iter().any(|l| l.contains("form controls in")),
        "{losses:?}"
    );
    let markdown = out.markdown_pages.concat();
    assert!(markdown.contains("\n### Form\n"), "{markdown}");
}

/// [`assert_nowhere`], and the secret field says "value withheld" in the Markdown and in the
/// JSON, where the page facet counts it.
fn assert_withheld(body: &str, secret: &str) {
    assert_nowhere(body, secret);
    let page = format!(
        "<!DOCTYPE html><html><body><form action=/send method=post>{body}</form></body></html>"
    );
    let md = pipeline()
        .run_bytes(
            "page.html",
            page.clone().into_bytes(),
            None,
            &Request::default(),
        )
        .markdown_pages
        .concat();
    assert!(md.contains("value withheld"), "{body}: {md}");
    let json = pipeline()
        .run_bytes(
            "page.html",
            page.into_bytes(),
            None,
            &Request {
                output: OutputKind::Json,
                ..Request::default()
            },
        )
        .json
        .expect("json");
    assert!(json.contains("value withheld"), "{body}: {json}");
    assert!(json.contains("\"withheld\":"), "{body}: {json}");
}

#[test]
fn secret_values_appear_nowhere() {
    assert_withheld(
        "<label>Password <input type=password name=pw value=PipePwSecret1></label>",
        "PipePwSecret1",
    );
    assert_withheld(
        "<input type=hidden name=authenticity_token value=PipeHiddenSecret2>",
        "PipeHiddenSecret2",
    );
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
        let secret = format!("PipeToken{}", token.replace('-', ""));
        assert_withheld(
            &format!("<input name=a autocomplete=\"{token}\" value=\"{secret}\">"),
            &secret,
        );
    }
    assert_withheld(
        "<select name=s autocomplete=cc-exp-year><option selected>PipeSelect2031</option>\
         </select>",
        "PipeSelect2031",
    );
    assert_withheld(
        "<textarea name=t autocomplete=one-time-code>PipeTextarea77</textarea>",
        "PipeTextarea77",
    );
    assert_withheld(
        "<input name=c autocomplete=cc-number list=d><input name=p list=d>\
         <datalist id=d><option value=PipeDatalist4111></datalist>",
        "PipeDatalist4111",
    );
}

#[test]
fn a_secret_never_reaches_a_name() {
    // A link, a landmark and labels named by an option, an optgroup, a datalist, a secret
    // textarea or a hidden input.
    for (body, secret) in [
        (
            "<p>Pay <a href=/x aria-labelledby=o></a></p><select name=cc autocomplete=cc-number>\
             <option id=o selected>4111LINKLEAK</option></select>",
            "4111LINKLEAK",
        ),
        (
            "<nav aria-labelledby=o><ul><li><a href=/a>A</a></li></ul></nav>\
             <select name=cc autocomplete=cc-number><option id=o selected>4111NAVLEAK</option>\
             </select>",
            "4111NAVLEAK",
        ),
        (
            "<p><a href=/x aria-labelledby=g></a></p><select name=cc autocomplete=cc-exp>\
             <optgroup id=g label=L><option selected>EXPGRPLEAK</option></optgroup></select>",
            "EXPGRPLEAK",
        ),
        (
            "<label>Card <input name=c autocomplete=cc-number list=d><datalist id=d>\
             <option>4111DLMD</option></datalist></label>",
            "4111DLMD",
        ),
        (
            "<input name=c autocomplete=cc-number list=d><datalist id=d><option>4111DL2MD\
             </option></datalist><p><a href=/x aria-labelledby=d></a></p>",
            "4111DL2MD",
        ),
        (
            "<textarea id=t autocomplete=one-time-code>OTCLEAKTEXT</textarea>\
             <p><a href=/x aria-labelledby=t></a></p>",
            "OTCLEAKTEXT",
        ),
        (
            "<input type=hidden id=h name=h value=HIDDENLEAKVAL>\
             <p><a href=/x aria-labelledby=h></a></p>",
            "HIDDENLEAKVAL",
        ),
        (
            "<p>Pay <button autocomplete=cc-number>BUTTONLEAK</button></p>",
            "BUTTONLEAK",
        ),
    ] {
        assert_nowhere(body, secret);
    }
}
