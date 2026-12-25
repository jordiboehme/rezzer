// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Picture types and headers, on pictures built byte by byte here.

use pictureinfo::{
    Colour, Header, Kind, ftyp_brand, header, sniff, svg_has_internal_subset, work_steps,
};

/// A PNG up to the end of its first chunk.
fn png(width: u32, height: u32, depth: u8, colour: u8) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend(width.to_be_bytes());
    v.extend(height.to_be_bytes());
    v.extend([depth, colour, 0, 0, 0]);
    v.extend([0; 4]);
    v
}

/// A JPEG segment: marker, length, body.
fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![0xff, marker];
    v.extend((body.len() as u16 + 2).to_be_bytes());
    v.extend(body);
    v
}

/// A JPEG frame header.
fn sof(marker: u8, precision: u8, width: u16, height: u16, components: u8) -> Vec<u8> {
    let mut body = vec![precision];
    body.extend(height.to_be_bytes());
    body.extend(width.to_be_bytes());
    body.push(components);
    for id in 1..=components {
        body.extend([id, 0x11, 0]);
    }
    segment(marker, &body)
}

/// A JPEG of these segments.
fn jpeg(segments: &[Vec<u8>]) -> Vec<u8> {
    [vec![0xff, 0xd8], segments.concat()].concat()
}

/// A GIF with a colour table of two entries, a graphic control extension and a first frame.
fn gif(screen: (u16, u16), frame: (u16, u16)) -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend(screen.0.to_le_bytes());
    v.extend(screen.1.to_le_bytes());
    v.extend([0x80, 0, 0]);
    v.extend([0, 0, 0, 255, 255, 255]);
    v.extend([0x21, 0xf9, 4, 0, 0, 0, 0, 0]);
    v.extend([0x2c, 0, 0, 0, 0]);
    v.extend(frame.0.to_le_bytes());
    v.extend(frame.1.to_le_bytes());
    v
}

/// A WebP with one chunk.
fn webp(chunk: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = b"RIFF".to_vec();
    v.extend((12 + body.len() as u32).to_le_bytes());
    v.extend(b"WEBP");
    v.extend(chunk);
    v.extend((body.len() as u32).to_le_bytes());
    v.extend(body);
    v
}

fn webp_lossy(width: u16, height: u16) -> Vec<u8> {
    let mut b = vec![0x10, 0x02, 0x00, 0x9d, 0x01, 0x2a];
    b.extend(width.to_le_bytes());
    b.extend(height.to_le_bytes());
    webp(b"VP8 ", &b)
}

fn webp_lossless(width: u32, height: u32) -> Vec<u8> {
    let mut b = vec![0x2f];
    b.extend(((width - 1) | ((height - 1) << 14)).to_le_bytes());
    webp(b"VP8L", &b)
}

fn webp_extended(width: u32, height: u32) -> Vec<u8> {
    let mut b = vec![0; 4];
    b.extend(&(width - 1).to_le_bytes()[..3]);
    b.extend(&(height - 1).to_le_bytes()[..3]);
    webp(b"VP8X", &b)
}

fn bmp_file_header() -> Vec<u8> {
    let mut v = b"BM".to_vec();
    v.extend(70u32.to_le_bytes());
    v.extend([0; 4]);
    v.extend(54u32.to_le_bytes());
    v
}

fn bmp(width: i32, height: i32, bits: u16) -> Vec<u8> {
    let mut v = bmp_file_header();
    v.extend(40u32.to_le_bytes());
    v.extend(width.to_le_bytes());
    v.extend(height.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(bits.to_le_bytes());
    v.extend(0u32.to_le_bytes());
    v
}

fn bmp_core(width: u16, height: u16, bits: u16) -> Vec<u8> {
    let mut v = bmp_file_header();
    v.extend(12u32.to_le_bytes());
    v.extend(width.to_le_bytes());
    v.extend(height.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(bits.to_le_bytes());
    v
}

/// An ISO box-format file of this brand whose first box is `size` bytes.
fn ftyp(size: u32, brand: &[u8; 4]) -> Vec<u8> {
    let mut v = size.to_be_bytes().to_vec();
    v.extend(b"ftyp");
    v.extend(brand);
    v.extend([0; 8]);
    v
}

const ICO: &[u8] = &[0, 0, 1, 0, 1, 0, 16, 16];

fn dims(b: &[u8], kind: Kind) -> Option<(u64, u64)> {
    header(b, kind).map(|h| (h.width, h.height))
}

/// The steps reading this header takes, which gives no size; `None` in a build that does not
/// count them.
fn steps(b: &[u8], kind: Kind) -> Option<u64> {
    let before = work_steps();
    assert_eq!(header(b, kind), None);
    Some(work_steps()? - before?)
}

#[test]
fn sniffs_each_kind() {
    let cases: [(Vec<u8>, Kind, &str); 14] = [
        (png(4, 4, 8, 2), Kind::Png, "image/png"),
        (jpeg(&[sof(0xc0, 8, 4, 4, 3)]), Kind::Jpeg, "image/jpeg"),
        (gif((4, 4), (4, 4)), Kind::Gif, "image/gif"),
        (b"GIF87a".to_vec(), Kind::Gif, "image/gif"),
        (webp_lossy(4, 4), Kind::WebP, "image/webp"),
        (ftyp(20, b"avif"), Kind::Avif, "image/avif"),
        (ftyp(20, b"avis"), Kind::Avif, "image/avif"),
        (vec![0xff, 0x0a, 0], Kind::JpegXl, "image/jxl"),
        (
            b"\0\0\0\x0cJXL \r\n\x87\n".to_vec(),
            Kind::JpegXl,
            "image/jxl",
        ),
        (bmp(4, 4, 24), Kind::Bmp, "image/bmp"),
        (ICO.to_vec(), Kind::Ico, "image/x-icon"),
        (b"<svg/>".to_vec(), Kind::Svg, "image/svg+xml"),
        (
            b"\xef\xbb\xbf <?xml version=\"1.0\"?><!-- a > b --><!DOCTYPE svg>\n<svg width=\"4\">"
                .to_vec(),
            Kind::Svg,
            "image/svg+xml",
        ),
        (b"<svg".to_vec(), Kind::Svg, "image/svg+xml"),
    ];
    for (bytes, kind, mime) in cases {
        assert_eq!(sniff(&bytes), Some(kind), "{bytes:?}");
        assert_eq!(kind.mime(), mime);
        assert_eq!(kind.raster(), kind != Kind::Svg);
        // The kind that is named is the only one that signs these bytes.
        for other in Kind::ALL {
            assert_eq!(other.signs(&bytes), other == kind, "{other:?} {bytes:?}");
        }
    }
}

#[test]
fn other_bytes_are_no_picture() {
    let cases: [&[u8]; 17] = [
        b"",
        b"hello",
        b"\x89PNG\r\n\x1a",
        &[0xff, 0xd8],
        b"GIF88a",
        b"RIFF\0\0\0\0WAVE",
        // "BM" with something in the reserved fields: a text.
        b"BMW and others",
        // An icon directory of no picture, and a cursor (type 2).
        &[0, 0, 1, 0, 0, 0],
        &[0, 0, 2, 0, 1, 0],
        // Another element, and an SVG root only inside another one.
        b"<svgx/>",
        b"<html><svg/></html>",
        b"<!-- never closed <svg/>",
        // Video in the box format of AVIF.
        &ftyp(20, b"isom"),
        // A box of 256 bytes starts as an icon file does (0, 0, 1, 0).
        &ftyp(256, b"isom"),
        // TIFF in both byte orders.
        b"II*\0\x08\0\0\0",
        b"MM\0*\0\0\0\x08",
        b"%PDF-1.7",
    ];
    for bytes in cases {
        assert_eq!(sniff(bytes), None, "{bytes:?}");
    }
}

#[test]
fn the_ftyp_box_size_moves_both_ways() {
    for (size, ok) in [
        (12, false),
        (16, true),
        (18, false),
        (4096, true),
        (4100, false),
        // Text: `<!--` read as a size.
        (u32::from_be_bytes(*b"<!--"), false),
    ] {
        let b = ftyp(size, b"avif");
        assert_eq!(ftyp_brand(&b), ok.then_some(&b"avif"[..]), "{size}");
        assert_eq!(sniff(&b), ok.then_some(Kind::Avif), "{size}");
    }
}

#[test]
fn the_svg_probe_moves_both_ways() {
    // The name of the root element ends one byte before the end of the probe, at its end and
    // one byte behind it. At its end the one byte after the name is looked at in the file, so
    // a root is neither lost nor guessed.
    let with = |spaces: usize, root: &[u8]| [&vec![b' '; spaces], root].concat();
    for (spaces, found) in [(4096 - 5, true), (4096 - 4, true), (4096 - 3, false)] {
        for root in [
            &b"<svg>"[..],
            b"<svg/>",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            b"<svg\n>",
            // The file itself ends there.
            b"<svg",
        ] {
            let want = found.then_some(Kind::Svg);
            assert_eq!(sniff(&with(spaces, root)), want, "{spaces} {root:?}");
        }
        for other in [&b"<svgx>"[..], b"<svg:svg>", b"<svg-x/>"] {
            assert_eq!(sniff(&with(spaces, other)), None, "{spaces} {other:?}");
        }
    }
    // The same edge behind a comment, and with a byte order mark, which counts as probed.
    let comment = |n: usize| [b"<!--", &vec![b'c'; n - 7][..], b"-->"].concat();
    let root = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>";
    let after = |lead: Vec<u8>| sniff(&[&lead[..], root].concat());
    assert_eq!(after(comment(4092)), Some(Kind::Svg));
    assert_eq!(after(comment(4093)), None);
    let bom = |n: usize| [b"\xef\xbb\xbf", &comment(n)[..]].concat();
    assert_eq!(after(bom(4089)), Some(Kind::Svg));
    assert_eq!(after(bom(4090)), None);
}

#[test]
fn an_internal_subset_is_told_from_other_brackets() {
    let cases: [(&[u8], bool); 11] = [
        (b"<!DOCTYPE svg [<!ENTITY a \"b\">]><svg/>", true),
        (
            b"\xef\xbb\xbf<?xml version=\"1.0\"?><!DOCTYPE svg[]><svg/>",
            true,
        ),
        (b"<!DOCTYPE svg SYSTEM \"a\" [ ]><!-- c --><svg/>", true),
        (b"<svg/>", false),
        (b"<!DOCTYPE svg><svg/>", false),
        (b"<!DOCTYPE svg SYSTEM \"a[b]\"><svg/>", false),
        (b"<!-- [ ] --><!DOCTYPE svg><?x [ ] ?><svg/>", false),
        (b"<!DOCTYPE svg ]><svg/>", false),
        (b"<!DOCTYPE svg><svg><!DOCTYPE svg [ ]></svg>", false),
        // No SVG file.
        (b"<!DOCTYPE html [ ]><html/>", false),
        (b"<!DOCTYPE svg [ <svg/>", false),
    ];
    for (b, want) in cases {
        let text = String::from_utf8_lossy(b);
        assert_eq!(svg_has_internal_subset(b), want, "{text}");
    }
}

#[test]
fn an_svg_doctype_is_skipped_with_its_internal_subset() {
    let svg: [&[u8]; 9] = [
        // The form drawing programs write.
        b"<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/svg11.dtd\" [\n\
          \t<!ENTITY ns_svg \"http://www.w3.org/2000/svg\">\n]>\n<svg xmlns=\"&ns_svg;\"/>",
        b"<!DOCTYPE svg []><svg/>",
        // Quotes that hold what would end the subset, the doctype or the search.
        b"<!DOCTYPE svg [<!ENTITY a \"]>\"><!ENTITY b ']'><!ENTITY c \"'\">]><svg/>",
        b"<!DOCTYPE svg SYSTEM 'a>b[c'><svg/>",
        b"<!DOCTYPE svg [<!ENTITY a \"<svg>\">]><svg/>",
        // Comments and instructions, with quotes that are none.
        b"<!DOCTYPE svg [<!-- it's ]> --><!ENTITY a \"b\">]><svg/>",
        b"<!DOCTYPE svg [<?x it's ]> ?>] ><svg/>",
        // Outside the subset a closing bracket is only a character.
        b"<!DOCTYPE svg ]><svg/>",
        b"<!DOCTYPE svg [ ]><!-- c --><?x y?><svg/>",
    ];
    for b in svg {
        assert_eq!(sniff(b), Some(Kind::Svg), "{}", String::from_utf8_lossy(b));
    }
    let other: [&[u8]; 8] = [
        // Never closed: the subset, a quote, a comment, an instruction, the doctype.
        b"<!DOCTYPE svg [<!ENTITY a \"b\"><svg/>",
        b"<!DOCTYPE svg [<!ENTITY a \"b>]><svg/>",
        b"<!DOCTYPE svg SYSTEM \"a><svg/>",
        b"<!DOCTYPE svg [<!-- ]><svg/>",
        b"<!DOCTYPE svg [<? ]><svg/>",
        b"<!DOCTYPE svg ",
        // The only root there is stands in a quote or is another element.
        b"<!DOCTYPE html [<!ENTITY a \"]><svg/>\">]><html/>",
        b"<!DOCTYPE svg [<!ENTITY a \"b\">]><g/>",
    ];
    for b in other {
        assert_eq!(sniff(b), None, "{}", String::from_utf8_lossy(b));
    }
    // The subset counts against the bytes looked at.
    let with = |n: usize| [b"<!DOCTYPE svg [", &*vec![b' '; n], b"]><svg/>"].concat();
    assert_eq!(sniff(&with(4000)), Some(Kind::Svg));
    assert_eq!(sniff(&with(4096)), None);
}

#[test]
fn png_header_gives_depth_and_colour() {
    assert_eq!(
        header(&png(290, 290, 1, 0), Kind::Png),
        Some(Header {
            width: 290,
            height: 290,
            bit_depth: Some(1),
            colour: Some(Colour::Gray)
        })
    );
    for (depth, code, colour) in [
        (8, 2, Colour::Rgb),
        (4, 3, Colour::Indexed),
        (16, 4, Colour::GrayAlpha),
        (8, 6, Colour::Rgba),
    ] {
        let h = header(&png(5, 7, depth, code), Kind::Png).unwrap();
        assert_eq!((h.width, h.height), (5, 7));
        assert_eq!((h.bit_depth, h.colour), (Some(depth), Some(colour)));
    }
}

#[test]
fn png_passes_on_only_the_pairs_png_allows() {
    // Colour type and its bit depths (ISO/IEC 15948, table 11.1).
    let allowed: [(u8, Colour, &[u8]); 5] = [
        (0, Colour::Gray, &[1, 2, 4, 8, 16]),
        (2, Colour::Rgb, &[8, 16]),
        (3, Colour::Indexed, &[1, 2, 4, 8]),
        (4, Colour::GrayAlpha, &[8, 16]),
        (6, Colour::Rgba, &[8, 16]),
    ];
    for code in 0..=8 {
        for depth in 0..=17 {
            let h = header(&png(5, 7, depth, code), Kind::Png).unwrap();
            // The size stands whatever comes after it.
            assert_eq!((h.width, h.height), (5, 7));
            let want = allowed
                .iter()
                .find(|(c, _, depths)| *c == code && depths.contains(&depth));
            let want = (want.map(|_| depth), want.map(|(_, colour, _)| *colour));
            assert_eq!((h.bit_depth, h.colour), want, "type {code} depth {depth}");
        }
    }
    // Cut between the two: a depth without its colour type is half a pair.
    let h = header(&png(5, 7, 8, 2)[..25], Kind::Png).unwrap();
    assert_eq!((h.bit_depth, h.colour), (None, None));
}

#[test]
fn a_png_whose_first_chunk_is_another_one_gives_none() {
    // Apple's own variant puts a CgBI chunk first.
    let mut b = png(30, 20, 8, 6);
    b[12..16].copy_from_slice(b"CgBI");
    assert_eq!(sniff(&b), Some(Kind::Png));
    assert_eq!(header(&b, Kind::Png), None);
}

#[test]
fn jpeg_sof_after_app_segments() {
    let b = jpeg(&[
        segment(0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"),
        segment(0xe1, &[0xc0; 298]),
        sof(0xc2, 8, 1200, 800, 3),
    ]);
    assert_eq!(
        header(&b, Kind::Jpeg),
        Some(Header {
            width: 1200,
            height: 800,
            bit_depth: Some(8),
            colour: Some(Colour::Rgb)
        })
    );
}

#[test]
fn jpeg_reads_every_frame_marker_and_no_other() {
    for marker in 0xc0..=0xcf {
        let b = jpeg(&[sof(marker, 8, 30, 20, 1)]);
        let frame = !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        assert_eq!(
            dims(&b, Kind::Jpeg),
            frame.then_some((30, 20)),
            "{marker:x}"
        );
    }
    // The three others are skipped by their length.
    for marker in [0xc4, 0xc8, 0xcc] {
        let b = jpeg(&[sof(marker, 8, 1, 1, 1), sof(0xc0, 12, 30, 20, 4)]);
        let h = header(&b, Kind::Jpeg).unwrap();
        assert_eq!((h.width, h.height), (30, 20));
        assert_eq!((h.bit_depth, h.colour), (Some(12), Some(Colour::Cmyk)));
    }
    // Two components have no name here.
    let h = header(&jpeg(&[sof(0xc0, 8, 30, 20, 2)]), Kind::Jpeg).unwrap();
    assert_eq!(h.colour, None);
}

#[test]
fn a_jpeg_frame_header_needs_its_own_length() {
    // 8 bytes and 3 for each component (ITU T.81, B.2.2).
    let with_len = |len: u16, components: u8| {
        let mut b = jpeg(&[sof(0xc0, 8, 30, 20, components)]);
        b[4..6].copy_from_slice(&len.to_be_bytes());
        b
    };
    for components in 1..=4 {
        let right = 8 + 3 * u16::from(components);
        for len in [0, 2, 7, 8, right - 1, right, right + 1, right + 3] {
            assert_eq!(
                dims(&with_len(len, components), Kind::Jpeg),
                (len == right).then_some((30, 20)),
                "{components} components, length {len}"
            );
        }
    }
    // No component at all.
    assert_eq!(header(&with_len(8, 0), Kind::Jpeg), None);
    // Cut before the count of components: the length has to hold at least the fixed fields.
    assert_eq!(dims(&with_len(8, 3)[..11], Kind::Jpeg), Some((30, 20)));
    assert_eq!(header(&with_len(7, 3)[..11], Kind::Jpeg), None);
    // An empty segment under a frame marker, then a real frame: the size is not read from
    // the bytes of the next marker.
    let b = jpeg(&[vec![0xff, 0xc0, 0, 2], sof(0xc0, 8, 30, 20, 3)]);
    assert_eq!(header(&b, Kind::Jpeg), None);
}

#[test]
fn jpeg_precision_moves_both_ways() {
    for (precision, want) in [(1, None), (2, Some(2)), (16, Some(16)), (17, None)] {
        let h = header(&jpeg(&[sof(0xc3, precision, 30, 20, 1)]), Kind::Jpeg).unwrap();
        assert_eq!((h.width, h.height, h.bit_depth), (30, 20, want));
    }
}

#[test]
fn a_hierarchical_jpeg_gives_no_size() {
    // DHP states the full size; the first frame is a smaller version of the picture.
    let b = jpeg(&[sof(0xde, 8, 60, 40, 3), sof(0xc0, 8, 30, 20, 3)]);
    assert_eq!(header(&b, Kind::Jpeg), None);
}

#[test]
fn jpeg_stops_at_a_marker_that_ends_the_headers() {
    // Each followed by an empty length, so a walk that took it for a segment would reach the
    // frame behind it.
    for marker in 0xd0..=0xda {
        let b = jpeg(&[vec![0xff, marker, 0, 2], sof(0xc0, 8, 30, 20, 3)]);
        assert_eq!(header(&b, Kind::Jpeg), None, "{marker:x}");
    }
    let b = jpeg(&[vec![0xff, 0xdb, 0, 2], sof(0xc0, 8, 30, 20, 3)]);
    assert_eq!(dims(&b, Kind::Jpeg), Some((30, 20)));
}

#[test]
fn jpeg_fill_bytes_and_tem_are_skipped() {
    let b = jpeg(&[vec![0xff; 3], vec![0xff, 0x01], sof(0xc0, 8, 30, 20, 1)]);
    assert_eq!(dims(&b, Kind::Jpeg), Some((30, 20)));
}

/// Bytes where a marker is due are skipped up to the next one, as libjpeg does. A stuffed zero
/// (`FF 00`) is no marker either.
#[test]
fn jpeg_bytes_between_segments_are_skipped() {
    let frame = sof(0xc0, 8, 30, 20, 3);
    let app = segment(0xe0, b"JFIF\0");
    for (what, junk) in [
        ("two bytes", vec![0, 0]),
        ("a stuffed zero", vec![0xff, 0x00]),
        ("a stuffed zero and more", vec![0xff, 0x00, 0, 2]),
        ("fill bytes behind them", vec![7, 0xff, 0xff]),
        ("fill bytes and a zero", vec![0xff, 0xff, 0x00, 9]),
    ] {
        let b = jpeg(&[app.clone(), junk.clone(), frame.clone()]);
        assert_eq!(dims(&b, Kind::Jpeg), Some((30, 20)), "{what}");
        // At the start only behind an FF, which the type of the file asks for.
        if junk[0] == 0xff {
            let b = jpeg(&[junk, frame.clone()]);
            assert_eq!(dims(&b, Kind::Jpeg), Some((30, 20)), "{what}, first");
        }
    }
    // What stops the walk still does behind such bytes.
    let b = jpeg(&[app.clone(), vec![0, 0, 0xff, 0xda, 0, 2], frame.clone()]);
    assert_eq!(header(&b, Kind::Jpeg), None);
    assert_eq!(header(&jpeg(&[app, vec![0; 9]]), Kind::Jpeg), None);
}

/// The walk that finds the header, for a reader that needs more than the size.
#[test]
fn jpeg_segments_are_listed_up_to_the_scan() {
    let b = jpeg(&[
        segment(0xe0, b"JFIF\0"),
        vec![1, 2, 0xff, 0x00, 0xff],
        vec![0xff, 0x01],
        sof(0xc0, 8, 30, 20, 1),
        segment(0xda, &[1, 1, 0, 0, 63, 0]),
        segment(0xdb, &[0]),
    ]);
    let found: Vec<(u8, &[u8])> = pictureinfo::jpeg_segments(&b)
        .map(|s| (s.marker, &b[s.start..s.start + s.length]))
        .collect();
    let markers: Vec<u8> = found.iter().map(|f| f.0).collect();
    assert_eq!(markers, [0xe0, 0xc0, 0xda], "a scan is the last one");
    assert_eq!(found[0].1, b"JFIF\0");
    // A restart, a second start and the end stop it, and so does a length under 2.
    for stop in [0xd0, 0xd7, 0xd8, 0xd9] {
        let b = jpeg(&[vec![0xff, stop, 0, 2], sof(0xc0, 8, 30, 20, 1)]);
        assert_eq!(pictureinfo::jpeg_segments(&b).count(), 0, "{stop:x}");
    }
    let b = jpeg(&[vec![0xff, 0xe0, 0, 1], sof(0xc0, 8, 30, 20, 1)]);
    assert_eq!(pictureinfo::jpeg_segments(&b).count(), 0);
    assert_eq!(pictureinfo::jpeg_segments(b"\xff").count(), 0);
}

#[test]
fn jpeg_without_sof_gives_none() {
    let frame = sof(0xc0, 8, 30, 20, 3);
    for (what, b) in [
        ("nothing after a segment", jpeg(&[segment(0xe0, b"JFIF\0")])),
        (
            "a length under 2",
            jpeg(&[vec![0xff, 0xe0, 0, 1], frame.clone()]),
        ),
        (
            "a length past the end",
            jpeg(&[vec![0xff, 0xe0, 0xff, 0xff], frame]),
        ),
        // The height stands in a DNL segment behind the scan.
        ("no height yet", jpeg(&[sof(0xc0, 8, 30, 0, 3)])),
    ] {
        assert_eq!(sniff(&b), Some(Kind::Jpeg), "{what}");
        assert_eq!(header(&b, Kind::Jpeg), None, "{what}");
    }
}

#[test]
fn truncated_header_gives_no_size() {
    // Per picture, how many bytes hold its size.
    for (what, b, kind, end) in [
        ("png", png(30, 20, 8, 2), Kind::Png, 24),
        ("jpeg", jpeg(&[sof(0xc0, 8, 30, 20, 3)]), Kind::Jpeg, 2 + 9),
        ("gif", gif((30, 20), (30, 20)), Kind::Gif, 13 + 6 + 8 + 9),
        ("webp lossy", webp_lossy(30, 20), Kind::WebP, 30),
        ("webp lossless", webp_lossless(30, 20), Kind::WebP, 25),
        ("webp extended", webp_extended(30, 20), Kind::WebP, 30),
        ("bmp", bmp(30, 20, 24), Kind::Bmp, 26),
        ("bmp core", bmp_core(30, 20, 24), Kind::Bmp, 22),
    ] {
        assert_eq!(dims(&b[..end], kind), Some((30, 20)), "{what}");
        for cut in 0..end {
            assert_eq!(header(&b[..cut], kind), None, "{what} cut at {cut}");
        }
    }
}

#[test]
fn a_header_is_read_only_for_its_own_kind() {
    let b = png(30, 20, 8, 2);
    for kind in Kind::ALL {
        assert_eq!(header(&b, kind).is_some(), kind == Kind::Png, "{kind:?}");
    }
    // Kinds whose header is not read.
    for (b, kind) in [
        (ftyp(20, b"avif"), Kind::Avif),
        (vec![0xff, 0x0a, 0, 0, 0, 0], Kind::JpegXl),
        (ICO.to_vec(), Kind::Ico),
        (b"<svg width=\"30\" height=\"20\"/>".to_vec(), Kind::Svg),
    ] {
        assert_eq!(sniff(&b), Some(kind));
        assert_eq!(header(&b, kind), None);
    }
}

#[test]
fn a_size_of_zero_is_given_as_written() {
    assert_eq!(dims(&png(0, 50, 8, 2), Kind::Png), Some((0, 50)));
    assert_eq!(dims(&gif((50, 0), (50, 0)), Kind::Gif), Some((50, 0)));
}

#[test]
fn gif_first_frame_widens_the_screen() {
    for (screen, frame, want) in [
        ((1, 1), (200, 100), (200, 100)),
        ((200, 100), (1, 1), (200, 100)),
        ((200, 1), (1, 100), (200, 100)),
    ] {
        let h = header(&gif(screen, frame), Kind::Gif).unwrap();
        assert_eq!((h.width, h.height), want);
        assert_eq!((h.bit_depth, h.colour), (None, Some(Colour::Indexed)));
    }
    // Without a colour table the first frame stands right behind the screen.
    let mut b = gif((1, 1), (200, 100));
    b[10] = 0;
    b.drain(13..13 + 6);
    let h = header(&b, Kind::Gif).unwrap();
    assert_eq!((h.width, h.height), (200, 100));
    // No frame before the trailer: the screen alone is no evidence.
    let mut b = gif((30, 20), (30, 20));
    b.truncate(13 + 6 + 8);
    b.push(0x3b);
    assert_eq!(header(&b, Kind::Gif), None);
}

#[test]
fn a_gif_colour_table_is_skipped_by_its_size() {
    // 8 entries of 3 bytes, each byte an image descriptor to a walk that lands in it.
    let mut b = gif((1, 1), (30, 20));
    b[10] = 0x82;
    b.splice(13..19, vec![0x2c; 24]);
    assert_eq!(dims(&b, Kind::Gif), Some((30, 20)));
}

#[test]
fn webp_needs_its_start_code_and_signature() {
    for i in 23..26 {
        let mut b = webp_lossy(30, 20);
        b[i] ^= 1;
        assert_eq!(header(&b, Kind::WebP), None, "start code byte {i}");
    }
    let mut b = webp_lossless(30, 20);
    b[20] = 0x2e;
    assert_eq!(header(&b, Kind::WebP), None);
}

#[test]
fn webp_sizes_leave_out_the_bits_beside_them() {
    // Lossy: two bits of upscaling above each 14-bit size.
    let b = webp_lossy(30 | 0x4000, 20 | 0xc000);
    assert_eq!(dims(&b, Kind::WebP), Some((30, 20)));
    // Lossless: the alpha bit and three version bits above the height.
    let mut b = webp_lossless(30, 20);
    b[24] |= 0xf0;
    assert_eq!(dims(&b, Kind::WebP), Some((30, 20)));
}

#[test]
fn bmp_top_down_height_is_positive() {
    assert_eq!(
        header(&bmp(30, -20, 24), Kind::Bmp),
        Some(Header {
            width: 30,
            height: 20,
            bit_depth: Some(8),
            colour: Some(Colour::Rgb)
        })
    );
    // The lowest value has no positive form in 32 bits.
    assert_eq!(dims(&bmp(30, i32::MIN, 24), Kind::Bmp), Some((30, 1 << 31)));
}

#[test]
fn bmp_bit_count_gives_depth_and_colour() {
    const INDEXED: Option<Colour> = Some(Colour::Indexed);
    const RGB: Option<Colour> = Some(Colour::Rgb);
    // Bit count, then what the info header and the core header say with it.
    for (bits, info, core) in [
        (1, (Some(1), INDEXED), (Some(1), INDEXED)),
        // The core header knows 1, 4, 8 and 24 bits only.
        (2, (Some(2), INDEXED), (None, None)),
        (4, (Some(4), INDEXED), (Some(4), INDEXED)),
        (8, (Some(8), INDEXED), (Some(8), INDEXED)),
        (16, (Some(5), RGB), (None, None)),
        (24, (Some(8), RGB), (Some(8), RGB)),
        (32, (Some(8), RGB), (None, None)),
        // 0: the pixels are a JPEG or PNG of their own.
        (0, (None, None), (None, None)),
    ] {
        for (b, want) in [(bmp(30, 20, bits), info), (bmp_core(30, 20, bits), core)] {
            let h = header(&b, Kind::Bmp).unwrap();
            assert_eq!((h.width, h.height), (30, 20), "{bits}");
            assert_eq!((h.bit_depth, h.colour), want, "{bits}");
        }
    }
    // A header size between the two forms is not read.
    let mut b = bmp(30, 20, 24);
    b[14] = 39;
    assert_eq!(header(&b, Kind::Bmp), None);
}

#[test]
fn bmp_compression_decides_what_the_bit_count_means() {
    let with = |bits: u16, compression: u8| {
        let mut b = bmp(30, 20, bits);
        b[30] = compression;
        b
    };
    // Plain pixels at every bit count, and run lengths of 8-bit and 4-bit palette indexes.
    let known =
        |bits, compression| compression == 0 || matches!((bits, compression), (8, 1) | (4, 2));
    for bits in [1, 2, 4, 8, 16, 24, 32] {
        // 3 and 6: masks give the bits of each channel, an alpha channel among them.
        for compression in 0..=6 {
            let h = header(&with(bits, compression), Kind::Bmp).unwrap();
            assert_eq!((h.width, h.height), (30, 20));
            let want = known(bits, compression);
            assert_eq!(h.bit_depth.is_some(), want, "{bits} bits, {compression}");
            assert_eq!(h.colour.is_some(), want, "{bits} bits, {compression}");
        }
        // Cut inside the compression field: the size stands, the rest is not known.
        let h = header(&with(bits, 0)[..33], Kind::Bmp).unwrap();
        assert_eq!((h.width, h.height), (30, 20));
        assert_eq!((h.bit_depth, h.colour), (None, None), "{bits} bits, cut");
    }
}

#[test]
fn marker_walk_is_bounded() {
    // The smallest segments there are: 4 bytes each.
    let apps = jpeg(&[[0xff, 0xe0, 0, 2].repeat(100_000)]);
    if let Some(n) = steps(&apps, Kind::Jpeg) {
        assert!(n >= 100_000, "{n} steps");
        assert!(n <= apps.len() as u64 / 2 + 16, "{n} steps");
    }
    // Fill bytes are the slowest walk: one step a byte.
    let fill = jpeg(&[vec![0xff; 100_000]]);
    if let Some(n) = steps(&fill, Kind::Jpeg) {
        assert!(n <= fill.len() as u64 + 16, "{n} steps");
    }
    // Bytes that are no marker: one step each too.
    for junk in [vec![7; 100_000], [0xff, 0x00].repeat(50_000)] {
        if let Some(n) = steps(&jpeg(&[segment(0xe0, b""), junk]), Kind::Jpeg) {
            assert!((50_000..=100_016).contains(&n), "{n} steps");
        }
    }
    // GIF: extensions of one empty block each.
    let mut blocks = gif((1, 1), (1, 1))[..13 + 6].to_vec();
    blocks.extend([0x21, 0xfe, 0].repeat(100_000));
    if let Some(n) = steps(&blocks, Kind::Gif) {
        assert!(n <= blocks.len() as u64 + 16, "{n} steps");
    }
}
