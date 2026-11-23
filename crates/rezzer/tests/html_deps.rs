// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The four HTML and MIME crates keep a short list of dependencies, and nothing below them
//! opens a socket. The lint in each crate's clippy.toml forbids the calls; this test forbids
//! the crates that would make them.

use std::collections::{BTreeMap, BTreeSet};

const MANIFESTS: [(&str, &str, &[&str]); 4] = [
    (
        "htmlparts",
        include_str!("../../formats/htmlparts/Cargo.toml"),
        &[
            "html5ever",
            "xml5ever",
            "markup5ever",
            "encoding_rs",
            "textenc",
            "serde_json",
            "base64",
            "percent-encoding",
        ],
    ),
    (
        "mimeparts",
        include_str!("../../formats/mimeparts/Cargo.toml"),
        &["mail-parser", "encoding_rs", "base64", "percent-encoding"],
    ),
    (
        "rezzer-html",
        include_str!("../../rezzer-html/Cargo.toml"),
        &[
            "rezzer-model",
            "rezzer-limits",
            "htmlparts",
            "mimeparts",
            "barcodes",
            "png",
            "zune-jpeg",
            "serde_json",
        ],
    ),
    (
        "rezzer-read-html",
        include_str!("../../readers/rezzer-read-html/Cargo.toml"),
        &[
            "rezzer-model",
            "rezzer-limits",
            "htmlparts",
            "mimeparts",
            "rezzer-html",
            "textenc",
        ],
    ),
];
const LOCK: &str = include_str!("../../../Cargo.lock");
/// Crates that open sockets or run an async network stack.
const NETWORK: [&str; 12] = [
    "tokio",
    "mio",
    "socket2",
    "hyper",
    "h2",
    "reqwest",
    "ureq",
    "curl",
    "isahc",
    "attohttpc",
    "surf",
    "async-std",
];

/// The dependency names a manifest declares for the build (dev-dependencies are left out):
/// keys of `[dependencies]`, `[build-dependencies]` and their `target` forms, and the name
/// of a `[dependencies.name]` table.
fn declared(manifest: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut in_deps = false;
    for line in manifest.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let header = header.trim();
            in_deps = header == "dependencies"
                || header == "build-dependencies"
                || (header.starts_with("target.")
                    && (header.ends_with(".dependencies")
                        || header.ends_with(".build-dependencies")));
            if let Some((section, name)) = header.split_once("dependencies.")
                && (section.is_empty() || section.starts_with("target.") || section == "build-")
                && !name.is_empty()
            {
                names.insert(name.trim_matches('"').to_string());
            }
            continue;
        }
        if in_deps
            && !line.starts_with('#')
            && let Some((key, _)) = line.split_once('=')
        {
            // `name.workspace = true` and `name = { .. }` both start with the name.
            let key = key.trim().split('.').next().unwrap_or("").trim_matches('"');
            if !key.is_empty() {
                names.insert(key.to_string());
            }
        }
    }
    names
}

/// package name -> names of the packages it depends on, from Cargo.lock (all versions of a
/// name are merged).
fn lock_graph() -> BTreeMap<String, BTreeSet<String>> {
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    let mut in_deps = false;
    for line in LOCK.lines() {
        if line == "[[package]]" {
            current = None;
            in_deps = false;
        } else if let Some(name) = line.strip_prefix("name = \"") {
            let name = name.trim_end_matches('"').to_string();
            graph.entry(name.clone()).or_default();
            current = Some(name);
        } else if line.starts_with("dependencies = [") {
            in_deps = true;
        } else if in_deps && line == "]" {
            in_deps = false;
        } else if in_deps && let Some(cur) = &current {
            let entry = line.trim().trim_end_matches(',').trim_matches('"');
            let dep = entry.split(' ').next().unwrap_or("");
            if !dep.is_empty() {
                graph
                    .entry(cur.clone())
                    .or_default()
                    .insert(dep.to_string());
            }
        }
    }
    graph
}

#[test]
fn html_crates_depend_only_on_the_allow_list() {
    for (name, manifest, allowed) in MANIFESTS {
        let names = declared(manifest);
        let extra: Vec<_> = names
            .iter()
            .filter(|n| !allowed.contains(&n.as_str()))
            .collect();
        assert!(
            extra.is_empty(),
            "{name} depends on {extra:?}, which is not on its allow list"
        );
    }
}

#[test]
fn the_manifest_reader_sees_dependencies() {
    // Guards the test above against reading nothing.
    let names = declared(MANIFESTS[0].1);
    assert!(names.contains("html5ever"), "htmlparts: {names:?}");
    let sample = "[dependencies]\na.workspace = true\nb = { path = \"x\" }\n[dev-dependencies]\nc = 1\n\
                  [target.'cfg(unix)'.dependencies]\nd = 1\n[dependencies.e]\nversion = \"1\"\n";
    let got: Vec<_> = declared(sample).into_iter().collect();
    assert_eq!(got, ["a", "b", "d", "e"]);
}

#[test]
fn no_network_crate_below_the_html_crates() {
    let graph = lock_graph();
    for (name, _, _) in MANIFESTS {
        assert!(graph.contains_key(name), "{name} is not in Cargo.lock");
        let mut seen = BTreeSet::new();
        let mut todo = vec![name.to_string()];
        while let Some(pkg) = todo.pop() {
            if !seen.insert(pkg.clone()) {
                continue;
            }
            assert!(
                !NETWORK.contains(&pkg.as_str()),
                "{name} reaches the network crate {pkg}"
            );
            if let Some(deps) = graph.get(&pkg) {
                todo.extend(deps.iter().cloned());
            }
        }
        assert!(seen.len() > 1, "{name} walked no dependency");
    }
}
