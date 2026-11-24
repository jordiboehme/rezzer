# Boundary search budget: an upstream bug fix

Not sent upstream. Jordi decides whether and how to offer it. This note describes the bug
and the fix.

## The bug

Parsing does work that grows with (multipart parts) x (input length) on crafted input, up to
`max_parts` (10,000 by default) full reads of the input. Two paths in `src/parser/builder.rs`
(line numbers of the published 1.0.1):

- S1. `open_multipart` sets `seek_memo = None` (line 741) and then seeks from the body (line
  743) for the first delimiter line of any open multipart. When the only line delimiter is
  far away (an outer boundary at the end) and the parts of the current multipart are
  delimited in the middle of a line (the fallback of `mid_line_delimiter`), every sibling
  part that declares a multipart with a boundary that does not occur reads ahead to that far
  delimiter, fails to open, and ends at the next mid-line delimiter a few bytes later. The
  `other` branch (lines 752-760) then also runs `mid_line_delimiter` for the new boundary
  over the same range.
- S2. When the seek memo says that no line delimiter follows, `open_multipart` calls
  `boundary_occurs` (lines 777-798), whose memo holds one boundary. Each part that declares
  a new boundary runs a substring search for `--boundary` from its body to the end.

Measured on 1.0.1 (release build, Apple Silicon): time per input byte stays flat when the
input grows and rises in step with the number of such parts (27, 108 and 429 ns per byte
with 1,000, 4,000 and 9,000 parts); 4 times the input with 4 times the parts takes 16 times
as long.

## Why a better memo does not fix it

Every such part declares a boundary that has never been searched for. Whether it occurs in
the range ahead is a new question for each part: a memo can only reuse the answers for
boundaries it has seen. Answering it for many new boundaries over the same range in linear
time needs a multi-pattern text index, which is far more than this parser needs. The work
on hostile input has to be capped instead.

## The fix

A budget for the searches that opening a multipart starts, the only ones whose reads the
parse does not consume:

- `MessageParser::boundary_search_factor(factor)`: the budget is `factor` times the input
  length (by default the depth limit, `max_depth`) plus a fixed floor
  (`MessageParser::boundary_search_floor`, 4 MiB by default), so the bound is linear in the
  input times at most `max_depth`, plus 4 MiB. The floor keeps small messages clear of the
  budget: the most search bytes any input of the package's test corpus or of 300,000
  generated messages used was 10,655, so 4 MiB is a margin of about 390. The extra work it
  allows a hostile input is 4 MiB of scanning, a few milliseconds.
- The bytes read by the three searches (`scan_delimiter`, `Delimiter::mid_line`,
  `dashed_boundary`) are counted. The count is taken around each `open_multipart` call and
  checked before the next one, next to the depth check: once the budget is spent, a
  multipart is not opened but kept as a leaf, like a multipart past the depth limit, and
  flagged with the new `PartFlags::SEARCH_LIMIT`. One call may overshoot by its own
  searches, a few times the input at most.
- The other searches are consumed by the parse: a leaf ends where its search stopped, and
  the seek after a close jumps the parse to the delimiter it found.
- The bound, as measured: the budget is checked before each open, so the open that
  crosses it may read the rest of the input up to twice more (the seek and the mid-line
  search for its boundary), and the consumed searches are not budgeted. All boundary
  search bytes stay within floor + (factor + c) x input length. Measured c (with factor 5,
  floor 4 MiB): at most 1.94 over S1, S2 and sibling `message/rfc822` shapes from 70 KB to
  64 MiB (an independent review measured 0.4 and 1.1 on S1 at 1.2 and 4.6 MB); normal
  messages read at most 3.2 search bytes per input byte in all. c = 4 is the stated
  allowance.
- `mail_parser::work::work_steps()`: a per-thread count of the bytes read by the three
  searches, for tests of the bound.

Until the budget is spent, the parse result is the same as before by construction: no memo
or search was changed. A differential run (`vendor/mail-parser-diff`, see VENDORED.md)
compares the part trees of the published crate and this copy.

# Header block cap: a new option

`MessageParser::max_header_bytes(n)`: a header field that ends more than `n` bytes after the
start of its header block is not parsed and not stored; the block is still walked to its end
(a cheap line scan) and the part is flagged with the new `PartFlags::HEADER_LIMIT`. Without
the option nothing changes. The reason: the Content-Type parser tries an RFC 2047 encoded
word at each ` =?` in a parameter value and may read up to about 2,000 bytes per attempt, so
a hostile parameter value costs about 150 ns per byte, linear but large; the cap bounds the
cost of one block.

`MessageParser::max_total_header_bytes(n)`: the same rule over the whole message. Every
header block draws on one budget of `n` bytes; a field that would take the sum past it is
not parsed and not stored, and its part is flagged `PartFlags::HEADER_LIMIT`. The per-block
cap bounds one block; this bounds their sum, so many blocks each under the per-block cap
cannot add up to seconds of parameter parsing. Without the option nothing changes.
