# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Writes the generated mail stores of the test corpus.

Usage (from the repository root):

    python3 -I scripts/corpus/make-mail-stores.py <source folder> tests/corpus/mail/generated [<mail-parser folder>]

<source folder> holds `mbox-derived-rfc5322-thread.mbox` (the 2026-10-19 trial folder or
`tests/corpus/mail/`). Its first three messages are the reply thread of RFC 5322 Appendix
A.2; the other messages below are quoted from RFC 5322 Appendix A.1.2, A.1.3, A.3 and A.4
(https://www.rfc-editor.org/rfc/rfc5322.txt), and the example of RFC 5173 section 5.2
(https://www.rfc-editor.org/rfc/rfc5173.txt) is written word for word. The mails of cjk/
and secure/ are synthetic (see below). No other content is used: every address is an
RFC 5322 example name at an RFC 2606 domain (cjk/ adds senderN@example.org), and the fields
and lines added here (Bcc, list fields and footer, Gmail labels, Thunderbird status fields,
From lines in bodies, parts) name only those addresses.

The output folder must not exist yet: the script writes every file new, so a re-run gives the
same bytes. Everything is fixed (names, dates, line ends); nothing depends on the machine,
the clock or the order of a folder listing. The source files are data: they are only read.

Stores written:
- maildir/ and maildir-moved/: Maildir++ (INBOX, .Sent, .Archive.2019). One message is in
  new/ in maildir/ and under the same unique name in cur/ with flags in maildir-moved/.
  One Message-ID is in INBOX (a list copy with a footer) and in .Sent (with Bcc). Info parts
  use `!2,` (the form for file systems that forbid `:`), so the repository checks out
  everywhere. Each tmp/ holds an empty `.keep` file so git keeps the folder.
- apple/V10/<account>/: Apple Mail (INBOX.mbox, Sent Messages.mbox, Archive.mbox/2019.mbox),
  one .partial.emlx with its Attachments/<n>/<part>/ file and one without.
- takeout/: a Google Takeout mbox (Takeout separators, X-Gmail-Labels on every message).
- takeout-one/: an mbox of one message with X-Gmail-Labels (no Takeout: one message is no
  support).
- thunderbird/: a profile's Mail/Local Folders with Inbox (From - separators), Inbox.msf
  (placeholder text, no Mork index) and Inbox.sbd/Projects.
- no-message-id/: one mail without Message-ID as .eml and in an mbox (a >From quoted line).
- crlf/: an mbox with CRLF line ends, >From lines and an undated From line in a body.
- mime/: two mail-parser test messages that have only a Content-Type field (so they are
  detected as text) with the fields of RFC 5322 A.1.1 put before it, without Message-ID: an
  unknown charset and a multipart without its close delimiter. They are read from
  <mail-parser folder>, by default the parent of the output folder (tests/corpus/mail/, where
  the copies of the mail-parser files are). Every input is read before anything is written.
- nested/: the example message of RFC 5173 section 5.2 word for word (a multipart/mixed with
  a nested multipart/alternative and a message/rfc822 part whose From holds only a name).
- cjk/: three synthetic mails whose Subject and sender name are RFC 2047 encoded words in
  ISO-2022-JP, GB18030 and Big5, with a body line in the same charset. The words are plain
  phrases written for this script, the names invented.
- secure/: a multipart/signed mail with an application/pkcs7-signature part (RFC 1847, RFC
  8551 section 3.5.3) and a multipart/encrypted mail with the OpenPGP parts of RFC 3156
  section 4. The signature and the encrypted data are placeholder words, no key material.
"""

import base64
import os
import sys

SPIKE_MBOX = "mbox-derived-rfc5322-thread.mbox"

# RFC 5322 Appendix A.1.2, A.1.3, A.3 and A.4, as in the RFC (LF line ends).
A_1_2 = (
    'From: "Joe Q. Public" <john.q.public@example.com>\n'
    "To: Mary Smith <mary@x.test>, jdoe@example.org, Who? <one@y.test>\n"
    'Cc: <boss@nil.test>, "Giant; \\"Big\\" Box" <sysservices@example.net>\n'
    "Date: Tue, 1 Jul 2003 10:52:37 +0200\n"
    "Message-ID: <5678.21-Nov-1997@example.com>\n"
    "\n"
    "Hi everyone.\n"
)

A_1_3 = (
    "From: Pete <pete@silly.example>\n"
    "To: A Group:Ed Jones <c@a.test>,joe@where.test,John <jdoe@one.test>;\n"
    "Cc: Undisclosed recipients:;\n"
    "Date: Thu, 13 Feb 1969 23:32:54 -0330\n"
    "Message-ID: <testabcd.1234@silly.example>\n"
    "\n"
    "Testing.\n"
)

A_3 = (
    "Resent-From: Mary Smith <mary@example.net>\n"
    "Resent-To: Jane Brown <j-brown@other.example>\n"
    "Resent-Date: Mon, 24 Nov 1997 14:22:01 -0800\n"
    "Resent-Message-ID: <78910@example.net>\n"
    "From: John Doe <jdoe@machine.example>\n"
    "To: Mary Smith <mary@example.net>\n"
    "Subject: Saying Hello\n"
    "Date: Fri, 21 Nov 1997 09:55:06 -0600\n"
    "Message-ID: <1234@local.machine.example>\n"
    "\n"
    "This is a message just to say hello.\n"
    'So, "Hello".\n'
)

A_4 = (
    "Received: from x.y.test\n"
    "   by example.net\n"
    "   via TCP\n"
    "   with ESMTP\n"
    "   id ABC12345\n"
    "   for <mary@example.net>;  21 Nov 1997 10:05:43 -0600\n"
    "Received: from node.example by x.y.test; 21 Nov 1997 10:01:22 -0600\n"
    "From: John Doe <jdoe@node.example>\n"
    "To: Mary Smith <mary@example.net>\n"
    "Subject: Saying Hello\n"
    "Date: Fri, 21 Nov 1997 09:55:06 -0600\n"
    "Message-ID: <1234@local.node.example>\n"
    "\n"
    "This is a message just to say hello.\n"
    'So, "Hello".\n'
)

# The body of RFC 5322 A.1.1, the text of the attachments below.
HELLO = 'This is a message just to say hello.\nSo, "Hello".\n'


def thread(source_dir):
    """The three messages of RFC 5322 A.2 from the trial mbox, without their From_ lines."""
    with open(os.path.join(source_dir, SPIKE_MBOX), "rb") as f:
        text = f.read().decode("ascii")
    messages = []
    current = None
    for line in text.splitlines(keepends=True):
        if line.startswith("From ") and (current is None or current.endswith("\n\n")):
            if current is not None:
                messages.append(current[:-1])
            current = ""
            continue
        current += line
    messages.append(current)
    first = messages[:3]
    ids = ["<1234@local.machine.example>", "<3456@example.net>", "<abcd.1234@local.machine.test>"]
    for message, mid in zip(first, ids):
        if "Message-ID: " + mid + "\n" not in message:
            sys.exit(f"{SPIKE_MBOX}: the RFC 5322 A.2 thread is not where it is expected")
    return first


def header_set(message, name, value, before="Message-ID:"):
    """`message` with the field `name: value` added right before the field `before`."""
    at = message.index("\n" + before) + 1
    return message[:at] + f"{name}: {value}\n" + message[at:]


def without_field(message, name):
    lines = message.split("\n")
    return "\n".join(l for l in lines if not l.startswith(name + ":"))


def crlf(text):
    return text.replace("\n", "\r\n")


def write(root, rel, data):
    path = os.path.join(root, *rel.split("/"))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if isinstance(data, str):
        data = data.encode("utf-8")
    with open(path, "xb") as f:
        f.write(data)


def emlx(message, flags):
    """An Apple Mail .emlx file: the byte count, the message, a property list."""
    body = message.encode("utf-8")
    plist = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" '
        '"http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
        '<plist version="1.0">\n<dict>\n'
        f"\t<key>flags</key>\n\t<integer>{flags}</integer>\n"
        "</dict>\n</plist>\n"
    )
    return f"{len(body)}\n".encode("ascii") + body + plist.encode("utf-8")


def with_attachment(message, name, text, kept_outside):
    """`message` as multipart/mixed: its body as part 1, `text` as attachment `name` (part 2).
    When `kept_outside`, part 2 has no body and an X-Apple-Content-Length, as Apple Mail
    writes a partial message (the length of the body with CRLF line ends)."""
    head, body = message.split("\n\n", 1)
    declared = len(crlf(text).encode("utf-8"))
    part2 = (
        f'Content-Type: text/plain; charset=us-ascii; name="{name}"\n'
        "Content-Transfer-Encoding: 7bit\n"
        f'Content-Disposition: attachment; filename="{name}"\n'
    )
    if kept_outside:
        part2 += f"X-Apple-Content-Length: {declared}\n\n\n"
    else:
        part2 += "\n" + text
    return (
        head
        + "\nMIME-Version: 1.0\n"
        + 'Content-Type: multipart/mixed; boundary="part-boundary"\n\n'
        + "--part-boundary\n"
        + "Content-Type: text/plain; charset=us-ascii\n\n"
        + body
        + "--part-boundary\n"
        + part2
        + "--part-boundary--\n"
    )


def maildir_stores(out, a2):
    hello, reply, reply2 = a2
    footer = (
        "\n-- \nhello mailing list, hello@example.net\n"
        "To leave the list, write to hello-leave@example.net\n"
    )
    inbox_copy = header_set(hello, "List-Id", "Hello list <hello.example.net>")
    inbox_copy = header_set(inbox_copy, "List-Unsubscribe", "<mailto:hello-leave@example.net>")
    inbox_copy += footer
    sent_copy = header_set(hello, "Bcc", "Jane Brown <j-brown@other.example>")
    # Unique names: <Unix time of the Date field>.<unique>.<host>, host maildir.example.
    host = "maildir.example"
    files = {
        f"cur/880127706.M1P1.{host}!2,S": inbox_copy,  # A.2 first message, list copy
        f"cur/880128070.M2P1.{host}!2,RS": reply,  # A.2 second message
        f".Sent/cur/880127706.M3P1.{host}!2,S": sent_copy,  # A.2 first message, with Bcc
        f".Sent/cur/880131600.M4P1.{host}!2,S": reply2,  # A.2 third message
        f".Archive.2019/cur/1057049557.M5P1.{host}!2,S": A_1_2,
        f".Archive.2019/cur/880127706.M6P1.{host}!2,": A_4,
    }
    # A.1.3 arrives as new mail; in the second variant it was seen and moved to cur/ under
    # the same unique name. Its Date is before 1970, so its name has a fixed time.
    unique = f"1000000000.M7P1.{host}"
    for variant, place in (("maildir", f"new/{unique}"), ("maildir-moved", f"cur/{unique}!2,S")):
        for rel, message in files.items():
            write(out, f"{variant}/{rel}", message)
        write(out, f"{variant}/{place}", A_1_3)
        # Git keeps no empty folder: an empty .keep file in each one that has no message.
        for box in ("", ".Sent/", ".Archive.2019/"):
            for sub in ("cur", "new", "tmp"):
                folder = os.path.join(out, variant, *f"{box}{sub}".split("/"))
                if not os.path.isdir(folder) or not os.listdir(folder):
                    write(out, f"{variant}/{box}{sub}/.keep", b"")


def apple_store(out, a2):
    hello, reply, reply2 = a2
    account = "apple/V10/00000000-0000-0000-0000-000000000001"
    data = "00000000-0000-0000-0000-00000000000A/Data"
    write(out, f"{account}/INBOX.mbox/{data}/Messages/1.emlx", emlx(reply, 1))
    partial = with_attachment(A_4, "hello.txt", HELLO, kept_outside=True)
    write(out, f"{account}/INBOX.mbox/{data}/Messages/2.partial.emlx", emlx(partial, 1))
    write(out, f"{account}/INBOX.mbox/{data}/Attachments/2/2/hello.txt", HELLO)
    missing = with_attachment(A_1_2, "everyone.txt", "Hi everyone.\n", kept_outside=True)
    write(out, f"{account}/INBOX.mbox/{data}/Messages/3.partial.emlx", emlx(missing, 1))
    write(out, f"{account}/Sent Messages.mbox/{data}/Messages/4.emlx", emlx(reply2, 1))
    write(out, f"{account}/Archive.mbox/2019.mbox/{data}/Messages/5.emlx", emlx(A_1_3, 1))


def takeout(out, a2):
    labels = ["Sent", "Inbox,Important,Category Personal,Opened", "Sent,Projects"]
    seps = [
        "From 1585043478217393752@xxx Fri Nov 21 15:55:06 +0000 1997",
        "From 1585043478217393753@xxx Fri Nov 21 16:01:10 +0000 1997",
        "From 1585043478217393754@xxx Fri Nov 21 17:00:00 +0000 1997",
    ]
    parts = []
    for sep, label, message in zip(seps, labels, a2):
        labelled = "X-GM-THRID: 1585043478217393752\nX-Gmail-Labels: " + label + "\n" + message
        parts.append(sep + "\n" + labelled + "\n")
    write(out, "takeout/All mail Including Spam and Trash.mbox", "".join(parts))
    one = "X-GM-THRID: 1585043478217393760\nX-Gmail-Labels: Inbox,Opened\n" + A_1_2
    write(
        out,
        "takeout-one/one-labelled.mbox",
        "From 1585043478217393760@xxx Tue Jul 01 08:52:37 +0000 2003\n" + one + "\n",
    )


def thunderbird(out, a2):
    hello, reply, _ = a2
    status = "X-Mozilla-Status: 0001\nX-Mozilla-Status2: 00000000\n"
    inbox = (
        "From - Fri Nov 21 15:55:06 1997\n" + status + hello + "\n"
        "From - Fri Nov 21 16:01:10 1997\n" + status + reply + "\n"
    )
    base = "thunderbird/Mail/Local Folders"
    write(out, f"{base}/Inbox", inbox)
    write(
        out,
        f"{base}/Inbox.msf",
        "placeholder: Thunderbird keeps a Mork index of Inbox here; this file holds no index "
        "(generated by scripts/corpus/make-mail-stores.py)\n",
    )
    projects = "From - Mon Nov 24 22:22:01 1997\n" + status + A_3 + "\n"
    write(out, f"{base}/Inbox.sbd/Projects", projects)


def no_message_id(out):
    message = without_field(A_1_2, "Message-ID").replace(
        "Hi everyone.\n", "Hi everyone.\nFrom Joe Q. Public, with a From at the start of a line.\n"
    )
    write(out, "no-message-id/no-id.eml", message)
    quoted = message.replace("\nFrom Joe", "\n>From Joe")
    write(
        out,
        "no-message-id/no-id.mbox",
        "From john.q.public@example.com Tue Jul  1 08:52:37 2003\n" + quoted + "\n",
    )


def crlf_mbox(out):
    first = A_1_2.replace(
        "Hi everyone.\n", "Hi everyone.\n>From the list: a quoted From line.\n>>From twice.\n"
    )
    second = A_1_3.replace("Testing.\n", "Testing.\nFrom Pete, a line with no date.\n")
    text = (
        "From john.q.public@example.com Tue Jul  1 08:52:37 2003\n" + first + "\n"
        "From pete@silly.example Fri Feb 14 03:02:54 1969\n" + second + "\n"
    )
    write(out, "crlf/crlf-quoted.mbox", crlf(text))


# The fields of RFC 5322 A.1.1 without its Message-ID, put before a MIME message that has
# none of its own.
A_1_1_FIELDS = (
    "From: John Doe <jdoe@machine.example>\n"
    "To: Mary Smith <mary@example.net>\n"
    "Subject: Saying Hello\n"
    "Date: Fri, 21 Nov 1997 09:55:06 -0600\n"
    "MIME-Version: 1.0\n"
)

MIME_SOURCES = {
    "mime/unknown-charset.eml": "eml-mailparser-unknown-charset.eml",
    "mime/missing-close-delimiter.eml": "eml-mailparser-missing-close-delimiter.eml",
}


def mime_inputs(folder):
    """The bodies of MIME_SOURCES, read and checked before anything is written."""
    bodies = {}
    for rel, name in MIME_SOURCES.items():
        with open(os.path.join(folder, name), "rb") as f:
            body = f.read()
        if not body.startswith(b"Content-Type: "):
            sys.exit(f"{name}: does not start with its Content-Type field")
        bodies[rel] = body
    return bodies


def mime(out, bodies):
    for rel, body in bodies.items():
        write(out, rel, A_1_1_FIELDS.encode("ascii") + body)


# The example of RFC 5173 section 5.2, word for word: the RFC indents it and marks lines with
# '&', '$', '%' and '!' to show which lines its tests look at; those marks and the indent are
# not part of the message (the RFC says so below the example).
RFC_5173 = (
    "From: Whomever\n"
    "To: Someone\n"
    "Date: Whenever\n"
    "Subject: whatever\n"
    "Content-Type: multipart/mixed; boundary=outer\n"
    "\n"
    "This is a multi-part message in MIME format.\n"
    "\n"
    "--outer\n"
    "Content-Type: multipart/alternative; boundary=inner\n"
    "\n"
    "This is a nested multi-part message in MIME format.\n"
    "\n"
    "--inner\n"
    'Content-Type: text/plain; charset="us-ascii"\n'
    "\n"
    "Hello\n"
    "\n"
    "--inner\n"
    'Content-Type: text/html; charset="us-ascii"\n'
    "\n"
    "<html><body>Hello</body></html>\n"
    "\n"
    "--inner--\n"
    "\n"
    "This is the end of the inner MIME multipart.\n"
    "\n"
    "--outer\n"
    "Content-Type: message/rfc822\n"
    "\n"
    "From: Someone Else\n"
    "Subject: hello request\n"
    "\n"
    "Please say Hello\n"
    "\n"
    "--outer--\n"
    "\n"
    "This is the end of the outer MIME multipart.\n"
)


def nested(out):
    write(out, "nested/rfc5173-nested-rfc822.eml", RFC_5173)


def encoded_word(text, charset, codec):
    """`text` as one RFC 2047 encoded word in `charset` (B encoding)."""
    data = base64.b64encode(text.encode(codec)).decode("ascii")
    return f"=?{charset}?B?{data}?="


# Synthetic mails with RFC 2047 encoded words in East Asian charsets (no public file with a
# fitting licence has them). The words are plain everyday phrases written for this script;
# names are invented; addresses are RFC 2606 names. (charset label, Python codec, subject,
# sender name, body line)
CJK = [
    ("ISO-2022-JP", "iso2022_jp", "\u4f1a\u8b70\u306e\u8cc7\u6599", "\u5c71\u7530 \u82b1\u5b50",
     "\u660e\u65e5\u306e\u4f1a\u8b70\u306e\u8cc7\u6599\u3067\u3059\u3002"),
    ("GB18030", "gb18030", "\u5b63\u5ea6\u62a5\u544a", "\u738b \u5c0f\u660e",
     "\u8fd9\u662f\u5b63\u5ea6\u62a5\u544a\u3002"),
    ("Big5", "big5", "\u6703\u8b70\u901a\u77e5", "\u9673 \u5927\u6587",
     "\u9019\u662f\u6703\u8b70\u901a\u77e5\u3002"),
]


def cjk(out):
    for n, (charset, codec, subject, name, line) in enumerate(CJK, start=1):
        label = charset.lower()
        body = (line + "\n").encode(codec)
        transfer = "7bit" if codec == "iso2022_jp" else "base64"
        if transfer == "base64":
            body = base64.encodebytes(body)
        head = (
            f"From: {encoded_word(name, charset, codec)} <sender{n}@example.org>\n"
            "To: Mary Smith <mary@example.net>\n"
            f"Subject: {encoded_word(subject, charset, codec)}\n"
            f"Date: Mon, 0{n} Dec 2025 09:00:00 +0000\n"
            f"Message-ID: <cjk-{label}@example.org>\n"
            "MIME-Version: 1.0\n"
            f"Content-Type: text/plain; charset={charset}\n"
            f"Content-Transfer-Encoding: {transfer}\n"
            "\n"
        )
        write(out, f"cjk/{label}-encoded-words.eml", head.encode("ascii") + body)


# The shapes of a signed and an encrypted mail: RFC 1847 multipart/signed with an S/MIME
# signature part (RFC 8551 section 3.5.3) and multipart/encrypted with the OpenPGP parts of
# RFC 3156 section 4. The signature and the encrypted data are placeholder words, plainly no
# key, signature or cipher text; only the MIME structure is real.
SIGNED = (
    "From: Mary Smith <mary@example.net>\n"
    "To: John Doe <jdoe@machine.example>\n"
    "Subject: Signed notes\n"
    "Date: Tue, 02 Dec 2025 10:00:00 +0000\n"
    "Message-ID: <smime-signed@example.net>\n"
    "MIME-Version: 1.0\n"
    'Content-Type: multipart/signed; protocol="application/pkcs7-signature";\n'
    '  micalg=sha-256; boundary="signed-boundary"\n'
    "\n"
    "This is a signed message in MIME format.\n"
    "\n"
    "--signed-boundary\n"
    "Content-Type: text/plain; charset=us-ascii\n"
    "\n"
    "The notes are signed.\n"
    "\n"
    "--signed-boundary\n"
    'Content-Type: application/pkcs7-signature; name="smime.p7s"\n'
    "Content-Transfer-Encoding: base64\n"
    'Content-Disposition: attachment; filename="smime.p7s"\n'
    "\n"
    + base64.encodebytes(b"placeholder: no signature, only the shape of a signed mail\n").decode("ascii")
    + "\n"
    "--signed-boundary--\n"
)

ENCRYPTED = (
    "From: John Doe <jdoe@machine.example>\n"
    "To: Mary Smith <mary@example.net>\n"
    "Subject: Encrypted notes\n"
    "Date: Tue, 02 Dec 2025 11:00:00 +0000\n"
    "Message-ID: <pgp-encrypted@machine.example>\n"
    "MIME-Version: 1.0\n"
    'Content-Type: multipart/encrypted; protocol="application/pgp-encrypted";\n'
    '  boundary="encrypted-boundary"\n'
    "\n"
    "--encrypted-boundary\n"
    "Content-Type: application/pgp-encrypted\n"
    "\n"
    "Version: 1\n"
    "\n"
    "--encrypted-boundary\n"
    "Content-Type: application/octet-stream\n"
    "\n"
    "placeholder: no encrypted data, only the shape of an encrypted mail\n"
    "\n"
    "--encrypted-boundary--\n"
)


def secure(out):
    write(out, "secure/smime-signed.eml", SIGNED)
    write(out, "secure/pgp-encrypted.eml", ENCRYPTED)


def main():
    if len(sys.argv) not in (3, 4):
        sys.exit("usage: make-mail-stores.py <source folder> <output folder> [<mail-parser folder>]")
    source, out = sys.argv[1], sys.argv[2]
    parser_dir = sys.argv[3] if len(sys.argv) == 4 else os.path.dirname(os.path.abspath(out))
    if os.path.exists(out):
        sys.exit(f"{out}: exists; remove it first, every file is written new")
    a2 = thread(source)
    bodies = mime_inputs(parser_dir)
    maildir_stores(out, a2)
    apple_store(out, a2)
    takeout(out, a2)
    thunderbird(out, a2)
    no_message_id(out)
    crlf_mbox(out)
    mime(out, bodies)
    nested(out)
    cjk(out)
    secure(out)


if __name__ == "__main__":
    main()
