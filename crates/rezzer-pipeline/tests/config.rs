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
