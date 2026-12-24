# zipguard

zipguard opens a ZIP archive that you do not trust and keeps it inside limits.

- Limits for the number of entries, the size of one entry, the size of all entries together and the compression ratio
- The limits count the bytes that are really unpacked. A size written in the archive header is never believed
- Each entry counts once toward the total, even when you read it again
- Names with `..`, absolute paths or a NUL byte are refused
- An archive that can be read in two ways is refused: two entries with the same name (also when the names differ only in `\` for `/` or in empty or `.` parts, like `a/b.xml` and `a/./b.xml`), a local header that names another file than the central directory, or entries that overlap
- Encrypted entries are reported, never read
- `measure` unpacks an entry into a counter and keeps nothing, to learn its real size

```rust
use zipguard::{Archive, Limits};

# fn demo(bytes: &[u8]) -> Result<(), zipguard::ZipError> {
let mut archive = Archive::open(bytes, Limits::default())?;
if archive.contains("xl/workbook.xml") {
    let xml = archive.read("xl/workbook.xml")?;
    println!("{} bytes", xml.len());
}
# Ok(())
# }
```

The archive stays in memory as a byte slice. Nothing is written to disk and no entry is ever run.

## Archives on disk

`SeekArchive` reads an archive through `Read + Seek`, for example a file. It is for archives that are input of their own, like a ZIP in a folder.

- `entries()` lists facts for every entry from the central directory: name, path parts, directory, symbolic link, encrypted, sizes and CRC-32. Nothing is unpacked for that
- An unsafe name does not fail the archive. The entry says why it is unsafe: `..`, an absolute path or drive letter, or bytes that are not UTF-8 in a name marked as UTF-8
- A NUL byte in a name fails the whole archive
- An entry that the central directory does not list fails the archive
- A name without the UTF-8 mark is read as code page 437, the ZIP default, unless it is valid UTF-8
- A file and a directory with the same path fail the archive, like two files with one name
- A file next to an entry below a folder of the same name, like `a` and `a/b`, fails the archive too
- A reason that names two entries gives their numbers, and says when a name was read as code page 437
- `\` counts as a separator on every platform
- The entry count the archive claims is checked before its directory is read
- The archive must start at the first byte. An archive behind other bytes, like a self-extracting program, does not open
- `copy_to` unpacks one entry into any writer, within caps for the entry size, the compression ratio and what is left of your total budget. On a cap it stops after exactly the allowed bytes
- An archive that can be read in two ways is refused, as with `Archive`

```rust
use std::fs::File;
use zipguard::{Caps, SeekArchive};

# fn demo() -> Result<(), Box<dyn std::error::Error>> {
let mut archive = SeekArchive::open(File::open("input.zip")?, 10_000)?;
let caps = Caps { max_entry_bytes: 1 << 30, max_ratio: 100, remaining_total: 4 << 30 };
for index in 0..archive.entries().len() {
    let entry = &archive.entries()[index];
    if entry.parts.is_err() || entry.encrypted || entry.is_dir || entry.is_symlink {
        continue;
    }
    // A limit or a broken entry stops this entry only.
    if let Err(why) = archive.copy_to(index, &mut std::io::sink(), caps) {
        println!("entry {index} not read: {why}");
    }
}
# Ok(())
# }
```

License: MPL-2.0
