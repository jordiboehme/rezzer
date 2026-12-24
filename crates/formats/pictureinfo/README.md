# pictureinfo

pictureinfo says what kind of picture some bytes are and what its header states. It decodes no pixels.

What it does:

- `sniff` names the type by the signature in the first bytes: PNG, JPEG, GIF, WebP, AVIF, JPEG XL, BMP, ICO or SVG. The file name and a declared type play no part
- `header` reads width, height, bit depth and colour from the header of a PNG, JPEG, GIF, WebP or BMP. What the header does not say is `None`
- `ftyp_brand` gives the brand of a file in the ISO box format, which AVIF shares with MP4 and QuickTime
- `svg_has_internal_subset` says whether the doctype of an SVG file has an internal subset (`[ ... ]`). Some XML parsers do not read such a file

```rust
use pictureinfo::{Kind, header, sniff};

let gif = b"GIF89a\x20\0\x10\0\0\0\0\x2c\0\0\0\0\x20\0\x10\0\0";
assert_eq!(sniff(gif), Some(Kind::Gif));
let h = header(gif, Kind::Gif).unwrap();
assert_eq!((h.width, h.height), (32, 16));
```

Limits:

- `sniff` checks the signature only. A text that starts with `GIF89a` is a GIF to it. Check more of the file when that matters
- Width and height are the stored ones. An EXIF orientation is not applied
- An SVG root element is looked for in the first 4 KiB
- AVIF, JPEG XL, ICO and SVG give a type and no header
- The bytes are not trusted. A header is read in one pass, without allocating and without a panic

License: MPL-2.0
