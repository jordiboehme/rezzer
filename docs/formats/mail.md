# Mail (EML, Apple Mail, mbox and Maildir)

Rezzer reads single mails and whole mailboxes: senders, recipients, dates, the reply graph of a thread and the attachments, which it reads as documents of their own.

Status: works in the development version and comes with 0.2.0, for EML, Apple Mail (EMLX and mailboxes), mbox and Maildir. Outlook MSG, PST and OST come in a later release.

File types: `.eml`, `.emlx` and `.partial.emlx` (Apple Mail), mbox files (with or without the `.mbox` extension) and these mail stores:

- Maildir and Maildir++ folders (`cur/`, `new/` and `tmp/`, subfolders like `.Sent` or `.Archive.2019`)
- Apple Mail folders (`V10/<account>/<name>.mbox/.../Messages/`), with the attachments Apple Mail keeps outside the message
- Google Takeout mbox files, with their Gmail labels
- Thunderbird profiles (mbox files without extension, subfolders in `.sbd` folders)

Rezzer detects the format by content, not by extension. A mail is found by its header block, an Apple Mail message by the byte count line before its header and an mbox file by its `From ` lines. This works for files named `.txt` too. The output says how the format was decided.

Rezzer opens mail read-only and never through a symlink. It never sends, changes or deletes mail.

Built on (versions as checked on 2026-12-16):

- [mail-parser](https://crates.io/crates/mail-parser) 1.0.1 for the MIME parts of one message. Rezzer uses a copy with a few changes: limits on the work and on the size of the header block, so that a hostile mail cannot make Rezzer slow. Within these limits the parts are the same as with the published crate
- Rezzer's own readers for the mailbox layouts, the keys, the threads and the attachments
- Rezzer's HTML reader for HTML bodies (see [HTML](html.md))

## What Rezzer reads

### Structure

- The body of each message. A mail with a text and an HTML version shows one version: the HTML version, because it keeps tables and lists. When there are several HTML versions, the last one is shown. When the HTML version is cut by a limit and a complete text version exists, the text version is shown and the output names the cut HTML version. The other versions are listed with the parts as `text version` or `html version`. An enriched text version (`text/enriched`, `text/richtext`) or Apple's version for the watch (`text/watch-html`) beside a shown body is listed as a `text version` too, never as an attachment, and it is never shown in place of a cut HTML version. A calendar invite (`text/calendar`) in the same place is no version: it is read as an attachment. A mail with only an HTML body shows its HTML. A text part and an HTML part side by side (not versions of each other) are both shown, in their order
- An HTML body is read by the HTML reader: its main content, tables, links and the pictures the mail carries. Nothing is fetched from the web
- Quoted lines of a text body are kept as quotes. An HTML `blockquote` is kept as a quote too. When the mail program marked it as quoted mail (`type="cite"`), the outermost such quote names the mail it answers, as a quote in a text body does. A quote inside it quotes an older mail and names nothing. Any other `blockquote` is a quotation and names no mail
- An Outlook reply header (`From:`, then `Sent:` or `Date:`, `To:` and `Subject:`, also in German, French, Spanish, Italian and Dutch) marks the rest of the body as quoted history, in a text body and in an HTML body. The quote names the mail it answers
- Pictures an HTML body shows by `cid:` are shown where they stand, written as files and listed as pictures that need vision. They are not listed again with the parts and are no attachments. An HTML body finds only the parts of its own mail, never a part of a forwarded mail. A web address in `Content-Location` is the base of the HTML links. Any other address (for example a `file:` path on the sender's computer) is used only to find parts and is not shown. Without a web address, a relative link (for example `other.html`) points to nothing: its text is kept without the link, and the output counts such links. Links to a place in the same mail, web links and `mailto:` links stay links
- A picture that a text body names by `[cid:...]` is written as a file and listed as a picture that needs vision. It is shown after the text, and the output says that it is not at its place in the text. This also works when the text version itself is not shown. After 256 such references the output says that later ones get no note
- The tree of parts, also forwarded mails. A forwarded mail becomes a mail document of its own
- Attachments. Each one goes back through Rezzer's own readers and becomes its own document
- Pictures sent as attachments. A picture is shown in the mail where it stands, written as a file and listed as a picture that needs vision, so the calling agent can look at it. It is not a document of its own. A picture sent as `application/octet-stream` is found by its bytes

### Metadata

- From, Sender, To, Cc, Bcc, Reply-To, Date, Subject, also in encoded words (for example ISO-2022-JP, GB18030 and Big5)
- Message-ID, In-Reply-To and References
- The folders a mail was found in and the Gmail labels of a Takeout export. An mbox file counts as a Takeout export only when every mail in it was read and has labels. When some mails could not be read, the others say that their labels were not used
- Sent or received
- The language: the mail's own `Content-Language`, else the `lang` of its HTML body

### Hidden logic

- The reply graph of a thread, built from Message-ID, In-Reply-To and References
- One mail found twice (the copy in Sent and the copy in the inbox, a mailing list copy with a footer) is one document. It lists every folder and says how many copies there were and if they differ
- One attachment sent many times (or under other names) is one document. Its names are listed

## How it shows up in the output

`rezzer read mail.eml` prints one mail. With `-o <dir>` Rezzer writes it to `<dir>/mail/<key>.md` and its attachments to `<dir>/attachment/<key>.md`.

`rezzer convert <store> -o <dir>` reads a folder, a ZIP archive or an mbox file. `rezzer read <mbox file> -o <dir>` writes all mails of an mbox file too, but without the overviews and the run state. An mbox file is read only from its path into an output folder: `rezzer convert`, `rezzer read -o` or the MCP tool `rez` with `path` and `output_dir`. Given as one file (`rez` with `data`), it is not read, and the output says where it is read. `rezzer inspect` says the same. The output folder holds:

- `mail/<key>.md`: one document per mail
- `attachment/<key>.md`: one document per attachment that is not a picture
- `<source>/_overview.md`: counts of mails, threads, copies and attachments, the time range and the top senders and recipients. Each mailbox folder below it has an `_overview.md` of its own
- `<source>/_threads/<thread>.md`: one overview per thread, with its mails in date order, the participants and a Mermaid reply graph
- `<source>/_not-read.md`: files Rezzer did not read, with the reason (for example a Thunderbird `.msf` index)

In the overviews a subject, an address or a name is cut at 120 characters and ends with `...`, so a very long subject cannot make an overview large. The mail itself keeps the whole subject.

The summary of a run and the overviews count each mail once, by its key. A mail whose read failed after its header block was read counts too: its document in `mail/` is written with what Rezzer could read.

The key of a mail comes from its Message-ID, written in any form (case of the domain, a comment, a line break inside). A mail without Message-ID gets a key from its content, the same from an `.eml` and from an mbox. The key of an attachment comes from its bytes. So a link `[[mail/<key>]]` points to the same mail in every run and in every output folder.

Each mail has these keys in the frontmatter, when the mail has the field:

| Key | What |
|---|---|
| `mail_id` | The Message-ID |
| `mail_key` | The key of the mail |
| `mail_thread` | The key of the thread. All mails of a thread share it |
| `mail_id_from` | `content` when the mail has no Message-ID |
| `mail_date` | The date in RFC 3339 (`mail_date_written` when the date can't be read) |
| `mail_from`, `mail_to`, `mail_cc`, `mail_bcc`, `mail_reply_to` | The addresses as written |
| `mail_account` | The account folder of an Apple Mail store |
| `mail_folders` | The folders the mail was found in |
| `mail_labels` | Gmail labels that can't be a tag, for example in Japanese (a tag holds only ASCII letters, digits and `-`) |
| `mail_in_reply_to`, `mail_references` | The Message-IDs it replies to and refers to |
| `mail_attachments` | Name, type, size and link of each attachment |
| `mail_copies`, `mail_copies_differ` | How many copies were found and if they differ |

Tags: `mail`, the format (`eml`, `emlx`, `mbox` or `maildir`), `sent` or `received`, `folder-<name>` and `label-<name>`. `sent` comes from a Sent folder (also `Sent Items`, `Gesendet`, `Envoyés` and other names) or a Gmail `Sent` label. A mail is `sent` when any of its copies lies in a Sent folder, also when the copy that is read lies elsewhere (Gmail over IMAP keeps every sent mail in `[Gmail]/All Mail` and `[Gmail]/Sent Mail`). A mail of someone else that you filed into a Sent folder is then `sent` as well. To stop that, give your own addresses (`--account-address` or `account_addresses`): with them, a copy in a Sent folder makes a mail `sent` only when its From is one of your addresses. This holds also when the only copy of the mail is in a Sent folder: a mail of someone else there is then `received`. Without your addresses, Rezzer takes the From addresses of the mails in Sent folders as your own; with them, it takes only yours. `received` is set when the From address is not one of your own addresses and the mail comes from a known mailbox (or you gave your own addresses). Give your own addresses with `--account-address` or with `account_addresses` in the `[mail]` section of the config file. The MCP tool `rez` takes `account_addresses`.

Replies, references, attachments and forwards are wikilinks in a `Relations` section.

## Example

Real output of `rezzer convert -o out mbox-derived-rfc5322-thread.mbox` from the test corpus. The mbox holds the three mails of the thread of RFC 5322 Appendix A.2 and a fourth mail in a thread of its own. This is the reply, `out/mail/63c1c5cac3b6357c9d08e272.md`:

```markdown
---
type: source
title: "Re: Saying Hello"
description: "Mail from mary@example.net to 1 recipient, 1997-11-21T10:01:10-06:00"
resource: "mbox-derived-rfc5322-thread#mid:3456@example.net"
tags: ["rezzer", "mail", "mbox", "received", "folder-mbox-derived-rfc5322-thread"]
generated: { by: rezzer/0.2.0, at: 2026-12-16T00:00:00Z }
status: stable
source_sha256: "d91d2a59c9f73ceea26dae52a3769536bcedd5066c37386160e76e74cb0ec824"
source_size: 344
format: eml
detected_by: "mail header block with From, Date, Subject"
reader: "mail/0.2.0"
completeness: complete
losses: 0
mail_id: "3456@example.net"
mail_key: "63c1c5cac3b6357c9d08e272"
mail_thread: "c150ef54168c395f695b6b94"
mail_date: "1997-11-21T10:01:10-06:00"
mail_from: ["Mary Smith <mary@example.net>"]
mail_to: ["John Doe <jdoe@machine.example>"]
mail_reply_to: ["Mary Smith: Personal Account <smith@home.example>"]
mail_folders: ["mbox-derived-rfc5322-thread"]
mail_in_reply_to: ["1234@local.machine.example"]
mail_references: ["1234@local.machine.example"]
---

# Re: Saying Hello

| Field | Value |
| --- | --- |
| From | Mary Smith &lt;mary@example.net> |
| To | John Doe &lt;jdoe@machine.example> |
| Date | 1997-11-21T10:01:10-06:00 |
| Subject | Re: Saying Hello |

This is a reply to your hello.

## Relations

- replies_to [[mail/c150ef54168c395f695b6b94]]
- references [[mail/c150ef54168c395f695b6b94]]
```

The thread overview of the same run, `out/mbox-derived-rfc5322-thread.mbox/_threads/c150ef54168c395f695b6b94.md`, without its frontmatter:

````markdown
# Thread Saying Hello

Counted in run mbox-derived-rfc5322-thread.mbox.

All mails of this thread: frontmatter `mail_thread: c150ef54168c395f695b6b94`

## Mails

| Date | Mail | From | Replies to |
| --- | --- | --- | --- |
| 1997-11-21T09:55:06-06:00 | [[mail/c150ef54168c395f695b6b94]] Saying Hello | jdoe@machine.example |  |
| 1997-11-21T10:01:10-06:00 | [[mail/63c1c5cac3b6357c9d08e272]] Re: Saying Hello | mary@example.net | [[mail/c150ef54168c395f695b6b94]] |
| 1997-11-21T11:00:00-06:00 | [[mail/19e28c2d3a4e5e723273ddf9]] Re: Saying Hello | jdoe@machine.example | [[mail/63c1c5cac3b6357c9d08e272]] |

## Participants

| Address |
| --- |
| jdoe@machine.example |
| mary@example.net |
| smith@home.example |

## Time range

| First date | Last date |
| --- | --- |
| 1997-11-21T09:55:06-06:00 | 1997-11-21T11:00:00-06:00 |

## Reply graph

```mermaid
flowchart BT
  m0["Saying Hello | jdoe@machine.example"]
  m1["Re: Saying Hello | mary@example.net"]
  m1 -->|in-reply-to| m0
  m2["Re: Saying Hello | jdoe@machine.example"]
  m2 -->|in-reply-to| m1
```
````

The time in `generated` was set to midnight for the example.

## Three ways to run

- **One mail at a time (pipeline):** a pipeline hands Rezzer each new mail file with `rezzer read <file> -o <dir>` (or `rez` with `output_dir`) and imports the result. No state is kept between calls. The folder comes from the place of the file in a known layout (the Maildir folder above `cur/` or `new/`, the Apple Mail `<name>.mbox`). Rules that need more than one mail can't apply here: the later copy of a mail replaces the earlier one, and your own addresses come only from the setting.
- **Re-run:** the same store again into the same output folder. Rezzer reads only new and changed mails. A Maildir mail whose flags change or that moves from `new/` to `cur/` is not read again. A mail that is gone from the store is moved to `<source>/.rezzer/removed/`.
- **Incremental:** a later run over only the new mails into its own output folder. A reply links to the mail it answers by key, without access to the first output. Import both folders into the same knowledge base and the links resolve.

Give pipeline output its own output folder. A store run into the same folder can move a file that the pipeline wrote, because no run journal names that file.

## Known limitations

- Outlook MSG, PST and OST files are not read yet
- Encrypted mail (S/MIME and PGP) is not decrypted. The output says that the body is encrypted. A signature part is listed with the parts, but Rezzer does not check it
- In an HTML body, an Outlook reply header is found only when its `From:` line starts a paragraph of the page's top level and the header ends at the end of a paragraph. A header inside a table or a quote, or one with more text after it in the same paragraph, is not found: the history after it stays plain text, as written. Rezzer never marks normal text as a quote on weaker evidence
- When a mail has more than one HTML part, the page facts (title, meta data, structured data, picture notes, the link list and more) of the first one are kept, and the counts of all parts are added. The output names the facts of a later part that are not kept
- Threads come only from Message-ID, In-Reply-To and References. Mails are never joined into a thread by subject: a wrong link is worse than a missing one
- `attachment_names` lists the names an attachment has in the mails of one run. Two runs into their own output folders each list only their own names
- Rezzer shows only the parts that are really in the mail. It never makes up a text or HTML body
- Attachments in a format Rezzer can't read yet get a short document that says so. Pictures are written as files for the calling agent to look at
- Flags (seen, flagged, answered) are not written: they change after the read
- Gaps are named in the output with the mail and the reason: a part in an unknown charset (read with replacement characters), a broken MIME structure, an Apple Mail attachment whose file is missing, a list cut by a limit, a forward nested deeper than 3 levels

## How it is tested

The corpus has 8 EML files and 1 mbox file from the CPython test suite, from mail-parser's test corpus and from the RFC 2046 and RFC 5322 examples (3 of the EML files have only a `Content-Type` field and are read as text). On top of that come 12 mail stores, generated by a script from the RFC 5322 and RFC 5173 examples, with addresses at example domains only: two Maildir++ stores, an Apple Mail store, a Google Takeout export, an mbox with one labelled mail, a Thunderbird profile, a mail without Message-ID as `.eml` and in an mbox, an mbox with CRLF line ends and `From ` lines in bodies, broken MIME, a nested forward, encoded words in Japanese and Chinese charsets and the shapes of a signed and an encrypted mail. See [MANIFEST.md](../../tests/corpus/MANIFEST.md).

Extreme cases the test suite holds (the figures are the bounds the tests check):

- 10,000 References: the first 1,000 are kept, the rest is named as not written
- 100,000 addresses in To or a header block of 300 KiB: the header block is cut at 256 KiB and the fields after that are named as not read. The body is still read when no `Content-` field lies after the cut
- Forwards nested 50 deep: the mails down to 3 levels are written, the next forward is named as not read
- 1,000 attachments with the same bytes: one attachment document, every part listed
- An mbox of 64 MiB without a second `From ` line: one mail, split in one pass over the file and read whole
- The same mails in a different order or with more workers: the output is the same, byte for byte

The mail reader and the mailbox parsers are also fuzzed.
