// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use rezzer_model::Registry;
use rezzer_pipeline::{Config, ConfigError, Pipeline, Request};

fn load(text: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, text).unwrap();
    Config::load_from(&path)
}

fn pipeline(addresses: &[&str]) -> Pipeline {
    let mut config = Config::default();
    config.mail.account_addresses = addresses.iter().map(|a| a.to_string()).collect();
    Pipeline::new(config, Registry::new())
}

#[test]
fn mail_table_parses_and_refuses_unknown_keys() {
    let config =
        load("[mail]\naccount_addresses = [\"me@example.org\", \"Me@Example.com\"]\n").unwrap();
    assert_eq!(
        config.mail.account_addresses,
        vec!["me@example.org", "Me@Example.com"]
    );
    assert!(Config::default().mail.account_addresses.is_empty());
    assert!(load("").unwrap().mail.account_addresses.is_empty());

    let err = load("[mail]\naccount_adresses = [\"me@example.org\"]\n").unwrap_err();
    let text = err.to_string();
    assert!(text.contains("account_adresses"), "{text}");
    assert!(!text.contains("me@example.org"), "{text}");
}

#[test]
fn request_addresses_override_config() {
    let p = pipeline(&["config@example.org"]);
    let padded = Request {
        account_addresses: Some(vec!["  Req@Example.NET ".to_string()]),
        ..Request::default()
    };
    assert_eq!(p.account_addresses(&padded), vec!["req@example.net"]);
    assert_eq!(
        p.account_addresses(&Request::default()),
        vec!["config@example.org"]
    );
    let req = Request {
        account_addresses: Some(vec!["req@example.net".to_string()]),
        ..Request::default()
    };
    assert_eq!(p.account_addresses(&req), vec!["req@example.net"]);
    // An empty list in the request is an override too: no addresses.
    let none = Request {
        account_addresses: Some(Vec::new()),
        ..Request::default()
    };
    assert!(p.account_addresses(&none).is_empty());
    assert!(Request::default().account_addresses.is_none());
}

#[test]
fn addresses_are_normalized() {
    let p = pipeline(&[
        "  B@Example.org ",
        "a@example.com",
        "b@example.ORG",
        "",
        "   ",
    ]);
    assert_eq!(
        p.account_addresses(&Request::default()),
        vec!["a@example.com", "b@example.org"]
    );
}

#[test]
fn mail_type_errors_do_not_echo_values() {
    for text in [
        "[mail]\naccount_addresses = \"me@example.org\"\n",
        "[mail]\naccount_addresses = [\"me@example.org\", 7351]\n",
        "[mail]\naccount_addresses = { x = \"me@example.org\" }\n",
        "mail = \"me@example.org\"\n",
    ] {
        let err = load(text).unwrap_err().to_string();
        assert!(err.contains("mail"), "{err}");
        assert!(!err.contains("example.org"), "{err}");
        assert!(!err.contains("7351"), "{err}");
    }
    let err = load("[mail]\naccount_addresses = \"me@example.org\"\n")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("mail.account_addresses must be a list of strings"),
        "{err}"
    );
}

#[test]
fn debug_output_holds_no_address() {
    let mut config = Config::default();
    config.mail.account_addresses = vec!["me@example.org".to_string()];
    let shown = format!("{config:?}");
    assert!(!shown.contains("example.org"), "{shown}");
    let shown = format!("{:?}", config.mail);
    assert!(!shown.contains("example.org"), "{shown}");
    assert!(shown.contains('1'), "{shown}");
    let req = Request {
        account_addresses: Some(vec!["me@example.org".to_string()]),
        ..Request::default()
    };
    let shown = format!("{req:?}");
    assert!(!shown.contains("example.org"), "{shown}");
    assert!(shown.contains("account_addresses"), "{shown}");
}
