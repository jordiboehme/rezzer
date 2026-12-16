#!/usr/bin/env python3
# Writes the corpus file html/schemaorg-microdata-blogposting.html from the schema.org
# examples file data/sdo-blogpost-examples.txt: the MICRODATA block of example #eg-0476 as
# written, inside a minimal page. The page head (doctype, lang, charset, title) and the body
# element are written here (CC0-1.0); the title repeats the example's own heading. The output
# is the same on every run.
#
# Usage: python3 -I scripts/corpus/schemaorg-example-page.py sdo-blogpost-examples.txt \
#            tests/corpus/html/schemaorg-microdata-blogposting.html
# The input is read as data only; nothing in it is run.
import sys

EXAMPLE = "TYPES: #eg-0476 "
TITLE = "Library Metadata Evolution: The Final Mile"
HEAD = (
    "<!DOCTYPE html>\n"
    '<html lang="en">\n'
    "<head>\n"
    '<meta charset="utf-8">\n'
    f"<title>{TITLE}</title>\n"
    "</head>\n"
    "<body>\n"
)
TAIL = "</body>\n</html>\n"


def microdata_block(text):
    """The lines between `MICRODATA:` and `RDFA:` of the example, blank edges removed."""
    lines = text.split("\n")
    start = next(i for i, line in enumerate(lines) if line.startswith(EXAMPLE))
    begin = next(i for i in range(start, len(lines)) if lines[i].strip() == "MICRODATA:")
    end = next(i for i in range(begin, len(lines)) if lines[i].strip() == "RDFA:")
    block = lines[begin + 1 : end]
    while block and not block[0].strip():
        block.pop(0)
    while block and not block[-1].strip():
        block.pop()
    return "\n".join(block) + "\n"


def main():
    source, target = sys.argv[1], sys.argv[2]
    with open(source, encoding="utf-8") as f:
        block = microdata_block(f.read())
    with open(target, "w", encoding="utf-8", newline="\n") as f:
        f.write(HEAD + block + TAIL)


if __name__ == "__main__":
    main()
