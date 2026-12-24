// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Without the `fmt-mail` feature the mail dispatch is off too: a mail file reads the same
//! way through a plain path and through a symlink. Run it with
//! `cargo nextest run -p rezzer --no-default-features --features fmt-text --test all no_mail::`.

#![cfg(all(not(feature = "fmt-mail"), unix))]

use assert_cmd::cargo::cargo_bin_cmd;

#[test]
fn a_mail_reads_the_same_through_a_path_and_a_symlink() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config/rezzer");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.toml"),
        format!(
            "cache_dir = {:?}\n",
            root.path().join("cache").to_str().unwrap()
        ),
    )
    .unwrap();
    let eml = root.path().join("notes.eml");
    std::fs::write(
        &eml,
        "From: Anne <anne@example.org>\r\nTo: Bert <bert@example.org>\r\n\
         Subject: Notes\r\nDate: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
         Message-ID: <nomail@example.org>\r\n\r\nHello Bert.\r\n",
    )
    .unwrap();
    let link = root.path().join("link.eml");
    std::os::unix::fs::symlink(&eml, &link).unwrap();
    let read = |path: &std::path::Path| {
        let out = cargo_bin_cmd!("rezzer")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("REZZER_GENERATED_AT", "2026-12-07T10:00:00Z")
            .current_dir(root.path())
            .arg("read")
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let by_path = read(&eml);
    let by_link = read(&link);
    assert!(!by_path.contains("Attachment:"), "{by_path}");
    // The file name is in the output; compare with it replaced.
    assert_eq!(
        by_path.replace("notes.eml", "X"),
        by_link.replace("link.eml", "X")
    );
}
