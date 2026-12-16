#!/usr/bin/env python3
# Writes the corpus file html/python-pep-758.mhtml from the corpus page
# html/python-pep-758.html: an MHTML archive in the form Chrome saves (RFC 2557), with the
# page as a quoted-printable root part, a small style sheet part the page links and a small
# icon part the page names only as its shortcut icon, which Rezzer does not read. The style sheet and the icon are written here (CC0-1.0); the
# real ones were not fetched. The output is the same on every run: a fixed boundary, a fixed
# date, no time stamps.
#
# Usage: python3 -I scripts/corpus/mhtml-from-page.py tests/corpus/html/python-pep-758.html \
#            tests/corpus/html/python-pep-758.mhtml
# The input is read as data only; nothing in it is run.
import re
import struct
import sys
import zlib

BOUNDARY = "----MultipartBoundary--rezzerCorpusPep758----"
PAGE = "https://peps.python.org/pep-0758/"
STYLE = "https://peps.python.org/_static/style.css"
ICON = "https://peps.python.org/_static/py.png"
DATE = "Wed, 16 Dec 2026 10:00:00 +0100"
CSS = b"/* A stand-in for the page's style sheet, written for the Rezzer corpus. */\n" \
      b"body { margin: 0 auto; max-width: 50em; }\n"


def qp(data):
    """Quoted-printable (RFC 2045 6.7) with CRLF line ends and soft breaks at 76."""
    out = []
    for line in data.replace(b"\r\n", b"\n").split(b"\n"):
        enc = []
        for i, b in enumerate(line):
            last = i == len(line) - 1
            if (33 <= b <= 126 and b != 61) or (b in (9, 32) and not last):
                enc.append(chr(b))
            else:
                enc.append("=%02X" % b)
        text, cur = [], ""
        for piece in enc:
            if len(cur) + len(piece) > 75:
                text.append(cur + "=")
                cur = ""
            cur += piece
        text.append(cur)
        out.append("\r\n".join(text))
    return "\r\n".join(out)


def b64(data):
    import base64
    s = base64.b64encode(data).decode("ascii")
    return "\r\n".join(s[i:i + 76] for i in range(0, len(s), 76))


def png(w, h):
    """A plain PNG of w by h in one colour (RGB), compressed at level 9."""
    def chunk(kind, body):
        c = struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
        return struct.pack(">I", len(body)) + kind + body + c
    rows = b"".join(b"\x00" + b"\x30\x69\x98" * w for _ in range(h))
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def subject(html):
    m = re.search(rb"<title>(.*?)</title>", html, re.S)
    title = m.group(1).decode("utf-8") if m else "page"
    title = " ".join(title.split())
    words = []
    for ch in title.encode("utf-8"):
        if ch == 32:
            words.append("_")
        elif 48 <= ch <= 57 or 65 <= ch <= 90 or 97 <= ch <= 122:
            words.append(chr(ch))
        else:
            words.append("=%02X" % ch)
    encoded = "".join(words)
    # Encoded words of at most 75 characters (RFC 2047 2), folded on separate lines.
    parts, cur = [], ""
    for piece in re.findall(r"=[0-9A-F]{2}|.", encoded):
        if len(cur) + len(piece) > 60:
            parts.append(cur)
            cur = ""
        cur += piece
    parts.append(cur)
    return "\r\n ".join("=?utf-8?Q?%s?=" % p for p in parts)


def main(src, dst):
    with open(src, "rb") as f:
        html = f.read()
    head = [
        "From: <Saved by Blink>",
        "Snapshot-Content-Location: " + PAGE,
        "Subject: " + subject(html),
        "Date: " + DATE,
        "MIME-Version: 1.0",
        "Content-Type: multipart/related;",
        '\ttype="text/html";',
        '\tboundary="%s"' % BOUNDARY,
        "",
        "",
    ]
    parts = [
        (["Content-Type: text/html", "Content-ID: <frame-2B6E0A1C@mhtml.blink>",
          "Content-Transfer-Encoding: quoted-printable", "Content-Location: " + PAGE],
         qp(html)),
        (["Content-Type: text/css", "Content-Transfer-Encoding: quoted-printable",
          "Content-Location: " + STYLE], qp(CSS)),
        (["Content-Type: image/png", "Content-Transfer-Encoding: base64",
          "Content-Location: " + ICON], b64(png(16, 16))),
    ]
    out = "\r\n".join(head)
    for headers, body in parts:
        out += "--%s\r\n%s\r\n\r\n%s\r\n\r\n" % (BOUNDARY, "\r\n".join(headers), body)
    out += "--%s--\r\n" % BOUNDARY
    with open(dst, "wb") as f:
        f.write(out.encode("ascii"))


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: mhtml-from-page.py <page.html> <out.mhtml>")
    main(sys.argv[1], sys.argv[2])
