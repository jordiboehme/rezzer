// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sent names, mailbox roles, folder tags and Gmail labels.

use mailstore::{
    GmailLabel, MailboxPath, MailboxRole, SENT_NAMES, fold_tag, folder_tag, gmail_label,
    is_sent_mailbox, mailbox_role, parse_gmail_labels,
};
use unicode_normalization::UnicodeNormalization;

fn path(segments: &[&str]) -> MailboxPath {
    MailboxPath(segments.iter().map(|s| s.to_string()).collect())
}

#[test]
fn sent_names_match_after_case_fold() {
    assert!(is_sent_mailbox(&path(&["gesendete objekte"])));
    assert!(is_sent_mailbox(&path(&["Gesendete Objekte"])));
    assert!(is_sent_mailbox(&path(&["ENVOYÉS"])));
    let nfd: String = "ENVOYÉS".nfd().collect();
    assert_ne!(nfd, "ENVOYÉS");
    assert!(is_sent_mailbox(&path(&[&nfd])));
    assert!(is_sent_mailbox(&path(&["[Gmail]", "Sent Mail"])));
    assert!(is_sent_mailbox(&path(&["Sent Messages"])));
    assert!(is_sent_mailbox(&path(&["INBOX", "Sent"])));
    assert!(!is_sent_mailbox(&path(&["Sentinel"])));
}

#[test]
fn every_listed_name_is_sent() {
    assert_eq!(SENT_NAMES.len(), 15);
    for name in SENT_NAMES {
        assert!(is_sent_mailbox(&path(&[name])), "{name}");
        let nfd: String = name.to_uppercase().nfd().collect();
        assert!(is_sent_mailbox(&path(&["x", &nfd])), "{name}");
    }
}

#[test]
fn sent_matches_whole_last_segment_never_a_substring() {
    for name in [
        "Sentinel",
        "Unsent",
        "Sent-old",
        "Sent 2019",
        "Resent",
        "Sent Items Old",
        "Sent Mails",
        "Presented",
        " Sent",
        "Sent ",
        "Gesendet2",
        "",
    ] {
        assert!(!is_sent_mailbox(&path(&[name])), "{name:?}");
    }
    // Only the last segment counts: a folder below Sent is not Sent.
    assert!(!is_sent_mailbox(&path(&["Sent", "2019"])));
    assert!(!is_sent_mailbox(&path(&["Sent Items", "Archive"])));
    // A parent of any name does not matter.
    assert!(is_sent_mailbox(&path(&["Work", "Sent"])));
    assert!(!is_sent_mailbox(&path(&[])));
}

#[test]
fn mailbox_roles() {
    assert_eq!(mailbox_role(&path(&[]), true), MailboxRole::Unknown);
    assert_eq!(mailbox_role(&path(&[]), false), MailboxRole::Unknown);
    assert_eq!(mailbox_role(&path(&["INBOX"]), true), MailboxRole::Other);
    assert_eq!(
        mailbox_role(&path(&["exports", "2020"]), false),
        MailboxRole::Unknown
    );
    assert_eq!(mailbox_role(&path(&["Sent"]), true), MailboxRole::Sent);
    assert_eq!(mailbox_role(&path(&["Sent"]), false), MailboxRole::Sent);
}

#[test]
fn folder_tags_spell_out_umlauts() {
    assert_eq!(
        folder_tag(&path(&["Gesendete Objekte"])).as_deref(),
        Some("folder-gesendete-objekte")
    );
    assert_eq!(
        folder_tag(&path(&["Archiv", "Übersicht 2019"])).as_deref(),
        Some("folder-archiv-uebersicht-2019")
    );
    assert_eq!(
        folder_tag(&path(&["Réunion"])).as_deref(),
        Some("folder-reunion")
    );
    assert_eq!(folder_tag(&path(&["!!!"])), None);
    assert_eq!(folder_tag(&path(&[])), None);
    // A segment with nothing left is skipped, the others stay.
    assert_eq!(
        folder_tag(&path(&["a", "!!", "b"])).as_deref(),
        Some("folder-a-b")
    );
}

#[test]
fn fold_tag_is_the_same_for_nfc_and_nfd() {
    for raw in [
        "Übersicht Straße",
        "Réunion  été",
        "ÄÖÜ äöü ß",
        "naïve café",
        "İstanbul",
    ] {
        let nfc: String = raw.nfc().collect();
        let nfd: String = raw.nfd().collect();
        assert_eq!(fold_tag(&nfc), fold_tag(&nfd), "{raw}");
        assert_eq!(fold_tag(&nfc), fold_tag(&nfc));
    }
    assert_eq!(
        fold_tag("Übersicht Straße").as_deref(),
        Some("uebersicht-strasse")
    );
    assert_eq!(fold_tag("ÄÖÜ").as_deref(), Some("aeoeue"));
    assert_eq!(fold_tag("  --A__b..  ").as_deref(), Some("a-b"));
    assert_eq!(fold_tag(""), None);
    assert_eq!(fold_tag("  \u{301} "), None);
}

#[test]
fn two_folders_may_share_a_tag() {
    // Two different folders folding to one tag only join labels, never mails.
    assert_eq!(fold_tag("A B"), fold_tag("a-b"));
    assert_eq!(folder_tag(&path(&["a", "b"])), folder_tag(&path(&["a b"])));
}

#[test]
fn gmail_labels_map_or_skip() {
    assert_eq!(gmail_label("Sent"), GmailLabel::Sent);
    assert_eq!(gmail_label("sent"), GmailLabel::Sent);
    assert_eq!(gmail_label("Inbox"), GmailLabel::Tag("label-inbox".into()));
    assert_eq!(
        gmail_label("Drafts"),
        GmailLabel::Tag("label-drafts".into())
    );
    assert_eq!(gmail_label("Spam"), GmailLabel::Tag("label-spam".into()));
    assert_eq!(gmail_label("Trash"), GmailLabel::Tag("label-trash".into()));
    assert_eq!(gmail_label("Chat"), GmailLabel::Tag("label-chat".into()));
    for skip in [
        "Important",
        "Starred",
        "Opened",
        "Unread",
        "Archived",
        "Category Personal",
        "Category Social",
        "category promotions",
        "IMAP_Seen",
        "IMAP_Flagged",
        "",
        "!!!",
    ] {
        assert_eq!(gmail_label(skip), GmailLabel::Skip, "{skip:?}");
    }
    assert_eq!(
        gmail_label("Work 2020"),
        GmailLabel::Tag("label-work-2020".into())
    );
    assert_eq!(gmail_label("A/B"), GmailLabel::Tag("label-a-b".into()));
    assert_eq!(
        gmail_label("Rechnungen/Büro"),
        GmailLabel::Tag("label-rechnungen-buero".into())
    );
    // Not a substring match: a user label that starts like a system label.
    assert_eq!(
        gmail_label("Categories"),
        GmailLabel::Tag("label-categories".into())
    );
    assert_eq!(
        gmail_label("Important stuff"),
        GmailLabel::Tag("label-important-stuff".into())
    );
}

#[test]
fn gmail_label_list_honours_quotes() {
    assert_eq!(
        parse_gmail_labels("Inbox,\"Work, 2020\",Opened"),
        vec!["Inbox", "Work, 2020", "Opened"]
    );
    assert_eq!(parse_gmail_labels(""), Vec::<String>::new());
    assert_eq!(parse_gmail_labels(" a , ,b,, "), vec!["a", "b"]);
    assert_eq!(parse_gmail_labels("\"\""), Vec::<String>::new());
    assert_eq!(parse_gmail_labels("\"a\\\"b\",c"), vec!["a\"b", "c"]);
}

#[test]
fn unclosed_quote_takes_the_rest_as_one_label() {
    assert_eq!(parse_gmail_labels("a,\"b,c"), vec!["a", "b,c"]);
    assert_eq!(parse_gmail_labels("\"\\"), vec!["\\"]);
}

#[test]
fn long_label_list_is_linear_and_total() {
    let raw = format!("\"{}", "x,".repeat(200_000));
    assert_eq!(parse_gmail_labels(&raw).len(), 1);
    let raw = "a,".repeat(200_000);
    assert_eq!(parse_gmail_labels(&raw).len(), 200_000);
}

/// The Takeout support rule moves both ways at its cutoff: one message is never support, two
/// are when both are labelled; one unlabelled message takes it away.
#[test]
fn takeout_support_needs_two_labelled_messages() {
    assert_eq!(mailstore::TAKEOUT_MIN_MESSAGES, 2);
    assert!(!mailstore::is_takeout(0, 0));
    assert!(!mailstore::is_takeout(1, 1));
    assert!(mailstore::is_takeout(2, 2));
    assert!(mailstore::is_takeout(100, 100));
    assert!(!mailstore::is_takeout(2, 1));
    assert!(!mailstore::is_takeout(100, 99));
}

/// A file loses its labels without support only when every message read is labelled and some
/// of the file was not read: then its documents say why. Each condition moves the answer.
#[test]
fn labels_are_unknown_only_when_a_labelled_file_was_not_read_whole() {
    use mailstore::{TAKEOUT_MIN_MESSAGES as MIN, labels_unknown};
    // One message of three not read, both read ones labelled.
    assert!(labels_unknown(3, 2, 2, false));
    // The walk was cut: unknown even when every found message was read.
    assert!(labels_unknown(MIN, MIN, MIN, true));
    // The whole file read: the support is known (yes or no), no note.
    assert!(!labels_unknown(3, 3, 3, false));
    // A read message without the field: no support, plainly.
    assert!(!labels_unknown(3, 2, 1, false));
    // Nothing read: nothing to note.
    assert!(!labels_unknown(3, 0, 0, false));
    // Fewer messages than a Takeout export has: never one.
    assert!(!labels_unknown(MIN - 1, MIN - 1, MIN - 1, true));
}
