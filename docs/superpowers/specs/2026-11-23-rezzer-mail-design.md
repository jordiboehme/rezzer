# Rezzer mail: messages, threads, folders and attachments

Date: 2026-11-23. Status: draft from the brainstorm with Jordi on 2026-11-23, after the builder check, for Jordi's review.

Inputs: docs/formats/mail.md (the plan of 2026-10-19), docs/spike-2026-10-19/web-text.md section 3.7 (the mail-parser trial), the scale design (/Users/jordi/git/rezzer/docs/superpowers/specs/2026-10-20-rezzer-scale-design.md, agreed 2026-10-20, not built yet), the OKF import design (2026-10-22-rezzer-okf-import-design.md), AGENTS.md, and the engrams jordi/projects/rezzer/rezzer-0-1-0-released-and-0-2-0-scope and rezzer-output-must-fit-an-agent.

## 1. Intent

Jordi wants an agent to learn from mail the way it learns from documents. Rezzer reads a mail store and writes knowledge an agent can work with: each mail understood (people, date, subject, body, attachments read as documents), threads followed through their references, mails filed together in one folder found together, and the mails of the inbox connected with the replies in the sent folder.

Rezzer is meant to be one step of a data pipeline: new files are handed to it as they arrive, it converts them, and the pipeline ingests the result into a knowledge base (Jordi, 2026-11-23). Mail keeps arriving. Jordi's words: "ideally the transformations and relationships are idempotent, so an incremental ingestion of new emails will create relationships/references to pre-existing transformed files automatically, without having access to them." A run over new mails only must link them to mails converted in earlier runs, without reading those again.

## 2. Goals, non-goals, anti-goals

Goals:
- Formats, all detected by content: single messages (`.eml`, RFC 5322 with MIME), Apple Mail messages (`.emlx`, including the partial `.emlx` whose large attachments are stored next to it), mbox files (one file per mailbox: Thunderbird, Google Takeout, Unix mail), Maildir folders (`cur`, `new`, `tmp`) and Apple Mail mailbox folders (`<name>.mbox/` with `Messages/*.emlx`)
- A mail store (a folder that holds several mailboxes: Inbox, Sent, project folders) read as one source, so a reply in Sent and its original in Inbox meet in one run
- Each mail one OKF document; each attachment read by Rezzer's own readers as its own document, linked to its mail
- Threads from Message-ID, In-Reply-To and References
- Links that are stable across runs: a mail's document name comes only from its Message-ID, so any later run can link to it without seeing it
- The HTML part of a mail read by the HTML reader (in 0.2.0, see section 9)

Non-goals:
- Outlook formats (MSG, PST, OST) and Lotus Notes (NSF): later release
- Live accounts (IMAP, JMAP, Exchange): Rezzer reads files only
- Sending, changing or deleting mail; the source is opened read-only
- Search, filters, queries: Crystalline or the RAG system does that (scale design, non-goals)
- Decrypting S/MIME or PGP mail

Anti-goals (a failure even if it technically works):
- A link that points to the wrong mail, or two documents for one mail
- A re-run of the same input that changes a document without a change in the mail
- An old document that has to be rewritten because a new mail arrived
- Tens of thousands of tags (one per thread or mail) in the frontmatter vocabulary
- A mail whose text is silently lost (an encrypted body, an unknown charset, an unreadable part): every gap is a named loss
- Text Rezzer made up: mail-parser builds an HTML body from the text part when a mail has none; Rezzer shows only parts that are really in the mail

## 3. Sources and how they are read

| Source | Detected by | Unit |
|---|---|---|
| `.eml` file | RFC 5322 header block, MIME | one mail |
| `.emlx` file | byte count line, RFC 5322 message, Apple plist after it | one mail |
| `.partial.emlx` | as `.emlx`, the missing attachment bodies in the `Attachments/<id>/<part>/` folder next to it | one mail |
| mbox file | `From ` separator lines with a date, RFC 5322 messages between them | one mailbox |
| Maildir folder | `cur/` and `new/` with RFC 5322 files (`tmp/` is ignored) | one mailbox |
| Apple Mail mailbox | a `<name>.mbox/` folder with `Info.plist` and `Messages/` below it | one mailbox |
| Mail store | a folder holding mailboxes (Maildir++ `.Folder` names, Apple Mail `V10/<account>/`, a Thunderbird profile `Mail/<server>/`, a Takeout folder of mbox files) | the store |

- One mail file given alone (CLI or `rez`) is read as today's File, no job. With an output folder it is written in the same layout as a store run (`mail/<key>.md`, `attachment/<hash>.md`), so later runs link to it. Without an output folder (MCP inline) the mail comes back as one document with each readable attachment as a section after the mail, paged as today (Rezzer's call).
- A mailbox or a store is a Container or Collection of the scale design: a job into `output_dir`, with the journal, resume and re-run.
- Parsing of a single message: mail-parser (Stalwart), the version current at plan time (0.11.9 was tested on 2026-10-19; Apache-2.0 OR MIT, fuzzed, 41 charsets, about 0.2 MB). Mailbox walking (mbox splitting with mail-parser's iterator, Maildir, emlx and the store layouts) is Rezzer's own code. mail-parser's `body_html` is not used; Rezzer reads the list of parts.

## 4. Identity and addresses

The rule that makes incremental runs work: every name and link is derived from the mail itself, never from a counter, a path or another mail.

- Mail key: a short hash of the normalized Message-ID (angle brackets removed, domain part lower-cased). A mail without a Message-ID gets a key from the hash of its Date, From, To, Subject and the first part's bytes, marked `mail_id_from: "content"`; replies cannot point to it, and the output says so.
- Mail address: `mail/<mail key>`, the same in every run and every folder. This replaces the address `Inbox/2019/<thread key>/<mail key>` of the scale design section 4 for mail, because a reply cannot know the folder of the mail it answers.
- Thread key: the mail key of the first Message-ID in References; if there is none, of In-Reply-To; if there is none either, the mail's own key. It is computed from the mail alone, so mails of one thread get the same key in different runs (the same thread can still split when a client drops References; subject-based joining is not done, see 12).
- Attachment key: the SHA-256 of the decoded attachment bytes. Address: `attachment/<hash prefix>` only, no file name in it (Rezzer's call: the same bytes under two names are one document; each mail's link carries the name that mail gave it, the attachment's frontmatter lists the names of the run in sorted order). The same file attached to ten mails is one document, linked from all ten.
- The same mail met twice (a copy in two folders, a Takeout "All Mail" duplicate) is one document. Its frontmatter lists every folder it was met in during the run.
- One Message-ID with different contents (a sent copy with Bcc next to the received copy, a mailing list copy with a footer, a resent mail) is one document (Rezzer's call). A fixed rule picks the copy, the same in every walk order: the copy outside a Sent mailbox, then the earliest delivery (first Received header), then the smallest content hash. A note in the document says how many copies were met and that they differ.
- Where the files go: mail and attachment documents are written at `<output>/mail/<key>.md` and `<output>/attachment/<hash>.md`, directly under the output folder, never under the scale design's `<output>/<source name>/` (that folder holds the run's own files: overview, journal, not-read list, mailbox levels). The pipeline imports `<output>` itself, so the permalink of every mail is exactly `mail/<key>` whatever the source name and in every run; that is what makes `[[mail/<key>]]` resolve across runs. The plan verifies this with a real import of two runs (an old mail and a later reply in separate output folders) into a scratch Crystalline domain before the mail reader is built.
- Keys are file system and wikilink safe (no `/`, `#`, `|`, `]`), since a key is both the file name and the permalink.
- Nothing that changes without a change of the mail goes into the document (Rezzer's call): `resource` is the mailbox path plus the Message-ID, not the file name (Maildir flag letters, `new/` versus `cur/`, Apple Mail file numbers) and not an mbox byte position. The document depends only on the mail and the folder it was read in; a mail moved to another folder and read again shows its new folder, as Jordi decided.
- The output follows the Crystalline importer's rules for idempotent import: one path per mail, never a second file with the same permalink; Rezzer writes `type`, `tags` and its own `generated` block as today, so a re-import of an unchanged file adds nothing; the output folder must not be named `mail` or `attachment` (the importer strips a leading permalink segment equal to the source folder's name), and Rezzer refuses such an output folder name with a message.

## 5. A mail's document

Frontmatter (OKF keys first, then Rezzer's keys, as for every Rezzer output; values from the mail are quoted and escaped):

- `type: source`, `title` (the subject, or the start of the body when there is no subject), `description`, `resource` (the store-relative path of the mail file, or `<mbox file>#<position>`), `tags`
- `tags`: only small sets that work at scale: `rezzer`, `mail`, the format (`eml`, `emlx`, `mbox`, `maildir`), `sent` or `received`, `folder-<name>`, `label-<name>`. No thread, sender or mail tags
- `mail_id` (the Message-ID as written), `mail_key`, `mail_thread` (the thread key), `mail_id_from` only when it is `content`
- `mail_date` (from the Date header, RFC 3339, with its own offset), `mail_from`, `mail_to`, `mail_cc` (addresses with display names; Bcc only when the file has it, as in a sent copy), `mail_reply_to` when present
- `mail_folders`: the folders the mail was in when Rezzer read it
- `mail_in_reply_to`, `mail_references`: as Message-IDs, plus as links (below)
- `mail_attachments`: names, types, sizes and links

Relations: typed relations under `## Relations`, written as wikilinks by permalink, for example `- replies_to [[mail/<key>]]`, `- references [[mail/<key>]]`, `- has_attachment [[attachment/<hash>]]`. Checked against the Crystalline importer (0.34.1, 2026-11-23): a wikilink resolves by permalink anywhere in the domain, independent of the folder of the linking file and of the import root; a target that is not there yet is kept as unresolved and bound as soon as an engram is written at that address, so a later import resolves it. Links in the body text use the same wikilinks (`[[mail/<key>|Subject]]`). Relative Markdown links are not used between mails (they would bind by path only).
- in reply to: the mail named by In-Reply-To
- references: each mail named by References
- attachment: each attachment document

Only links the mail itself states are written. The reverse direction (replied by, thread members) is never written into an older document: Crystalline shows incoming links, and the `mail_thread` key finds all mails of a thread with a frontmatter filter.

Body:
- quoted history is kept and marked as quoted (Jordi: cutting fails for inline answers): lines quoted with `>`, an HTML `blockquote` (`type="cite"`), and the quoted block under a reply header ("On <date>, <name> wrote:", "Am ... schrieb ...:", an Outlook "From: ... Sent: ..." block) become quote blocks, in their place, so inline answers stay between the quotes they answer. A quote block names the mail it quotes when In-Reply-To gives it (`[[mail/<key>]]`), without seeing that mail. The model gets a quote block kind if it has none; the reply header detection uses a short list of languages and never guesses: a block that only might be a quote stays plain text
- the text part, or the HTML part read by the HTML reader when that is the only body (multipart/alternative: the HTML part when it is there, since it keeps tables and lists; the text part otherwise)
- inline pictures (`cid:` references) as pictures of the document (needs-vision list, as for PDF pictures)
- nested messages (forwarded as `message/rfc822`) as mails of their own, linked from the outer mail
- other parts (calendar invites, vCards, signatures, delivery reports) listed with type and size; a part Rezzer has a reader for is read like an attachment

## 5a. Attachments that bring their own files

An attachment is read by its own Rezzer reader, and that read can produce more than one file: a PDF attachment has its pictures (written as assets) and can hold attachments of its own (embedded files), an archive attachment holds many files, a forwarded mail holds its own parts.
- The attachment's document is `attachment/<hash>.md`; its pictures go to `attachment/<hash>.assets/`, as for any Rezzer document with `-o` (OKF import design 8a.5)
- Files embedded in an attachment are content addressed like any attachment (`attachment/<hash of their bytes>`), flat, and linked from the document that holds them with `has_attachment` (a PDF's embedded file, a file inside a ZIP attachment), so the same file is one document at any depth
- Nesting is bounded by the scale design's depth limit; what is past it is a named loss in the document that holds it
- Every file one mail produces is in that mail's journal entry (scale design section 8), so resume and re-run treat the mail with everything below it as one unit

## 6. Folders, sent and received

- The account's own addresses come from the Sent mailbox (every From address of its mails), with a setting to give them (Rezzer's call); no account files of mail apps are read.
- `sent` or `received` comes from the mailbox's role: Apple Mail and Maildir++ mark the Sent mailbox; otherwise the mailbox name decides, with a short list of localized names (Sent, Sent Items, Sent Messages, Gesendet, Gesendete Objekte, Envoyés, Enviados, Inviati, Verzonden). A mailbox with no clear role gives `received` only when the From address is none of the account's addresses; else no tag.
- Folder tag names: lowercase, hyphens, umlauts and accents spelled out (`Gesendete Objekte` becomes `folder-gesendete-objekte`), the path of nested folders joined by hyphens.
- Gmail labels come from `X-Gmail-Labels` in a Takeout mbox; system labels (Inbox, Sent, Important, Opened, Unread, Category ...) are mapped or left out by a fixed list.
- Flags (seen, flagged, answered) are not written: they change after the read.

## 6a. Three ways to run

The pipeline case comes first (Jordi, 2026-11-23); the other two are supported too:
- Pipeline: a pipeline hands Rezzer each new mail file (an `.eml`, an `.emlx`, a new Maildir file) or a small batch, with an output folder, and ingests the result. Each file is converted on its own, with no state kept between calls; the output and its links are the same whatever was converted before. The folder is taken from the file's place in a known layout (the Maildir folder above `cur/` or `new/`, the Apple Mail `<name>.mbox`); when the layout does not show it, there is no folder tag. Rules that need several mails (the choice between copies of one Message-ID, the account's addresses from the Sent mailbox) cannot apply: the later copy replaces the earlier one on import, and the account's addresses come from the setting only.
- Re-run: the same mailbox or store again into the same output folder, as in the scale design (journal, only changed and new units converted, removed ones listed).
- Incremental: a later run over only the new mails into its own output folder; both folders are imported into the same knowledge base. Links resolve on import by permalink (section 5). Such a run has no `_removed/` step for mails it did not see.

Mailboxes stay navigation levels of a run (scale design levels): their overview and `list` point into `mail/`, children ordered by date (Rezzer's call). `mail/` itself is not a navigation level.

## 7. Overviews

The scale design's overviews hold for a run: counted facts, never prose, capped lists.
- Store and mailbox overviews: counts of mails and threads, time range, top senders and recipients (at most 20 each), attachment counts by type, losses
- Thread overviews: written only for threads seen in the run, in the run's own overview folder (not at a shared `thread/<key>` path, so overviews of two incremental runs never collide on import), with the mails of this run in date order, participants and a Mermaid reply graph (the example of docs/formats/mail.md); an overview always names the run it counts. The thread as a whole is found by the `mail_thread` key
- No overview claims completeness beyond what its run saw

## 8. Losses and limits

Named, with the mail and the reason: an encrypted body (S/MIME, PGP), a part in an unknown charset (read with replacement characters and marked), a broken MIME structure, a part over the per-unit limit, an `.emlx` whose partial attachment is missing, a corrupt mbox section (the walk goes on at the next `From ` line). The scale design's budgets, depth limit for nested messages and per-unit limits apply.

## 9. Dependencies on other 0.2.0 work

- Folder input (the scale design's job runner, journal, collection layout, overviews and navigation) must exist before mailboxes and stores can be read. A single `.eml` or `.emlx` works without it.
- The HTML reader (spec 2026-10-28, /Users/jordi/git/rezzer-html) reads HTML bodies. Until it exists, an HTML-only mail is a named loss.
- The dependency update comes first, so mail-parser and the HTML crates are taken at their current versions.

## 10. Test material

Public files with a redistributable licence only, each in the corpus MANIFEST: the five files of the 2026-10-19 trial (CPython test suite, RFC 2046 and RFC 5322 examples), mail-parser's own test corpus (Apache-2.0 OR MIT), public mailing list archives with a stated licence, and generated stores (Maildir, Apple Mail layout, Takeout mbox) built by a script from those messages. Jordi's own mail is never in the repo; a private check follows the private documents rule.

## 11. Approaches considered

- A. mail-parser for single messages, Rezzer's own mailbox walkers, naming and links (chosen by Jordi, 2026-11-23): fuzzed, broad charset support, exposes the part tree and all headers; the one known quirk (made-up HTML body) is avoided by reading the part list
- B. A clean-room MIME parser of Rezzer's own: full control, but decades of broken mail would have to be relearned for no gain in what is extracted
- C. mailparse: smaller, fewer charsets, no mbox, a rawer part tree

## 12. Left to the builder

- Hash function and length of mail keys (collision-safe for a few million mails per store)
- The exact normalization of Message-IDs
- How the store layouts are recognized and in which order mailboxes are walked
- The localized Sent names list and the Gmail system label list
- Whether a thread is also joined by subject when References are missing (default: no, it can join unrelated mails; a wrong link is worse than a missing one)

## 13. Decided with Jordi (2026-11-23)

1. Formats: EML, emlx, mbox, Maildir, Apple Mail mailboxes and stores; not Outlook (MSG, PST, OST)
2. Approach A: mail-parser for single messages, Rezzer's own walkers, naming and links
3. Order in 0.2.0: dependency update (Rust stays on 1.99), folder input (the scale design's core), the HTML reader, then mail; the open PDF tasks alongside
4. Tags only for small sets; thread and Message-ID as frontmatter keys
5. The folder recorded is the folder the mail was in when Rezzer read it
6. Incremental conversion must link new mails to earlier converted ones without access to them; Rezzer is a step in a data pipeline that gets new files handed to it
7. Quoted history is kept and marked as a quote, never cut ("some people answer inline"); see section 5
8. Attachments can produce several files of their own (a PDF with pictures and embedded files); see section 5a
