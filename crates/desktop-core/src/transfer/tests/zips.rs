//! Hand-made zips against every rule of ADR 0101 § 3. Each test starts from a zip that passes and
//! breaks one thing, and checks the message, so that it is the wanted rule that refuses.

use std::io::{Seek, SeekFrom, Write};

use flate2::Compression;
use flate2::write::DeflateEncoder;

use super::*;
use crate::assets::ImageKind;
use crate::transfer::archive::{Archive, JSON_NAME, LIMITS, Limits, MAX_ENTRIES, ZipWriter};

const JSON: &[u8] = b"{\"format\":\"gtt-export\"}";
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

/// The values of one header of an entry.
#[derive(Clone)]
struct Header {
    signature: u32,
    name: Vec<u8>,
    flags: u16,
    method: u16,
    crc: u32,
    packed: u32,
    size: u32,
    extra: Vec<u8>,
}

/// An entry with its two headers, which a test can make disagree.
#[derive(Clone)]
struct Raw {
    local: Header,
    central: Header,
    data: Vec<u8>,
    comment: Vec<u8>,
    disk: u16,
    attributes: u32,
    /// The offset in the central header, when it is not the true one.
    start: Option<u32>,
}

impl Raw {
    /// Changes both headers.
    fn both(mut self, change: impl Fn(&mut Header)) -> Self {
        change(&mut self.local);
        change(&mut self.central);
        self
    }

    fn with(mut self, change: impl FnOnce(&mut Self)) -> Self {
        change(&mut self);
        self
    }
}

fn raw(name: impl AsRef<[u8]>, method: u16, bytes: &[u8], data: Vec<u8>) -> Raw {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    let local = Header {
        signature: 0x0403_4b50,
        name: name.as_ref().to_vec(),
        flags: 0,
        method,
        crc: crc.sum(),
        packed: data.len() as u32,
        size: bytes.len() as u32,
        extra: Vec::new(),
    };
    Raw {
        central: Header {
            signature: 0x0201_4b50,
            ..local.clone()
        },
        local,
        data,
        comment: Vec::new(),
        disk: 0,
        attributes: 0,
        start: None,
    }
}

fn stored(name: impl AsRef<[u8]>, bytes: &[u8]) -> Raw {
    raw(name, STORED, bytes, bytes.to_vec())
}

fn deflated(name: impl AsRef<[u8]>, bytes: &[u8]) -> Raw {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).expect("deflate");
    raw(name, DEFLATED, bytes, encoder.finish().expect("deflate"))
}

fn json_entry() -> Raw {
    deflated(JSON_NAME, JSON)
}

fn image_name(n: u128) -> String {
    format!("images/{}/icon.png", uid(n))
}

/// The bytes from the flags to the CRC-32 and the sizes, then the two lengths.
fn put_header(out: &mut Vec<u8>, header: &Header) {
    for value in [20, header.flags, header.method, 0x1234, 0x5678] {
        out.extend_from_slice(&u16::to_le_bytes(value));
    }
    for value in [header.crc, header.packed, header.size] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&(header.name.len() as u16).to_le_bytes());
    out.extend_from_slice(&(header.extra.len() as u16).to_le_bytes());
}

fn end_record(count: u16, size: u32, start: u32) -> Vec<u8> {
    let mut end = 0x0605_4b50_u32.to_le_bytes().to_vec();
    end.extend_from_slice(&[0; 4]);
    end.extend_from_slice(&count.to_le_bytes());
    end.extend_from_slice(&count.to_le_bytes());
    end.extend_from_slice(&size.to_le_bytes());
    end.extend_from_slice(&start.to_le_bytes());
    end.extend_from_slice(&[0; 2]);
    end
}

/// The zip of `entries`, one after the other, with `gap` before each entry but the first and before
/// the central directory.
fn zip_with_gap(entries: &[Raw], gap: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            out.extend_from_slice(gap);
        }
        let start = entry.start.unwrap_or(out.len() as u32);
        out.extend_from_slice(&entry.local.signature.to_le_bytes());
        put_header(&mut out, &entry.local);
        out.extend_from_slice(&entry.local.name);
        out.extend_from_slice(&entry.local.extra);
        out.extend_from_slice(&entry.data);

        directory.extend_from_slice(&entry.central.signature.to_le_bytes());
        directory.extend_from_slice(&[20, 3]);
        put_header(&mut directory, &entry.central);
        directory.extend_from_slice(&(entry.comment.len() as u16).to_le_bytes());
        directory.extend_from_slice(&entry.disk.to_le_bytes());
        directory.extend_from_slice(&[0; 2]);
        directory.extend_from_slice(&entry.attributes.to_le_bytes());
        directory.extend_from_slice(&start.to_le_bytes());
        directory.extend_from_slice(&entry.central.name);
        directory.extend_from_slice(&entry.central.extra);
        directory.extend_from_slice(&entry.comment);
    }
    out.extend_from_slice(gap);
    let start = out.len() as u32;
    out.extend_from_slice(&directory);
    out.extend(end_record(
        entries.len() as u16,
        directory.len() as u32,
        start,
    ));
    out
}

fn zip(entries: &[Raw]) -> Vec<u8> {
    zip_with_gap(entries, &[])
}

fn file_of(bytes: &[u8]) -> std::fs::File {
    let mut file = tempfile::tempfile().expect("file");
    file.write_all(bytes).expect("write");
    file
}

fn open_with(bytes: &[u8], limits: Limits) -> CoreResult<(Archive, Vec<u8>)> {
    Archive::open(file_of(bytes), limits)
}

#[track_caller]
fn assert_refused(bytes: &[u8], reason: &str) {
    let error = open_with(bytes, LIMITS).expect_err("refused");
    assert_eq!(error.code(), "transfer.invalid_file", "{error}");
    assert!(error.to_string().contains(reason), "{error}");
    assert_eq!(field_of(&error).as_deref(), Some("zip"));
}

#[test]
fn a_plain_zip_passes() {
    let picture = vec![7_u8; 100_000];
    for entries in [
        vec![json_entry()],
        vec![stored(JSON_NAME, JSON)],
        vec![
            json_entry(),
            stored(image_name(1), &picture),
            stored(format!("images/{}/hero.png", uid(1)), &picture),
        ],
        // The JSON last, as the export writes it, and an empty image.
        vec![stored(image_name(2), b""), json_entry()],
        // Attributes and flags that change nothing.
        vec![
            json_entry()
                .both(|h| h.flags = 0x0806)
                .with(|e| e.attributes = (0o100_644 << 16) | 0x20),
        ],
    ] {
        let (archive, json) = open_with(&zip(&entries), LIMITS).expect("passes");
        assert_eq!(json, JSON);
        assert_eq!(archive.images().count(), entries.len() - 1);
        for (game_id, kind) in archive.images().collect::<Vec<_>>() {
            let bytes = archive.read(game_id, kind).expect("image");
            assert!(bytes == picture || bytes.is_empty());
        }
    }
}

#[test]
fn what_the_writer_writes_passes() {
    let time = jiff::civil::date(2026, 12, 22).at(14, 30, 5, 0);
    let mut writer = ZipWriter::new(Vec::new(), LIMITS, time);
    writer
        .image(game_id(1), ImageKind::Icon, b"an icon")
        .expect("icon");
    writer
        .image(game_id(1), ImageKind::Hero, b"a hero")
        .expect("hero");
    // Text that needs more than one buffer in both directions.
    let text: Vec<u8> = (0..300_000_u32)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    writer.json(&text).expect("json");
    let bytes = writer.finish().expect("finish");
    let (archive, json) = open_with(&bytes, LIMITS).expect("passes");
    assert!(json == text);
    assert_eq!(
        archive.read(game_id(1), ImageKind::Hero).expect("hero"),
        b"a hero"
    );
    assert!(archive.read(game_id(2), ImageKind::Icon).is_err());
    // 14:30:04 on 2026-12-22, as every zip program shows it.
    assert_eq!(&bytes[10..14], [0xC2, 0x73, 0x96, 0x5D]);
}

#[test]
fn only_the_exact_names_of_an_export_pass() {
    let id = uid(1);
    let simple = Uuid::from_u128(1).simple().to_string();
    let letters = "01890a5d-ac96-774b-bcce-b302099a8057";
    let mut names: Vec<Vec<u8>> = [
        // Path tricks.
        "../gtt-export.json".to_owned(),
        "./gtt-export.json".to_owned(),
        format!("images/{id}/../{id}/icon.png"),
        format!("images/../images/{id}/icon.png"),
        format!("../images/{id}/icon.png"),
        "images/../../icon.png".to_owned(),
        format!("images//{id}/icon.png"),
        format!("images/{id}//icon.png"),
        "images//icon.png".to_owned(),
        // Absolute, a drive, a share, a stream.
        "/gtt-export.json".to_owned(),
        format!("/images/{id}/icon.png"),
        "C:\\gtt-export.json".to_owned(),
        "C:gtt-export.json".to_owned(),
        format!("\\\\host\\images\\{id}\\icon.png"),
        "gtt-export.json:x".to_owned(),
        // Backslashes.
        format!("images\\{id}\\icon.png"),
        format!("images/{id}\\icon.png"),
        // Other cases.
        "GTT-export.json".to_owned(),
        "gtt-export.JSON".to_owned(),
        format!("Images/{id}/icon.png"),
        format!("images/{id}/Icon.png"),
        format!("images/{id}/icon.PNG"),
        format!("images/{}/icon.png", letters.to_uppercase()),
        // Other spellings of an ID.
        format!("images/{simple}/icon.png"),
        format!("images/{{{id}}}/icon.png"),
        format!("images/urn:uuid:{id}/icon.png"),
        "images/1/icon.png".to_owned(),
        // A NUL, spaces and dots that some systems drop.
        "gtt-export.json\0".to_owned(),
        format!("images/{id}/icon.png\0.exe"),
        "gtt-export.json ".to_owned(),
        "gtt-export.json.".to_owned(),
        // Folders, and files that are not part of an export.
        "images/".to_owned(),
        format!("images/{id}/"),
        format!("images/{id}/icon.png/"),
        format!("images/{id}/cover.png"),
        format!("images/{id}/icon.svg"),
        "readme.txt".to_owned(),
        String::new(),
    ]
    .map(String::into_bytes)
    .to_vec();
    names.push(b"images/\xff\xfe/icon.png".to_vec());
    names.push("images/\u{ff11}/icon.png".into());
    for name in names {
        // Among entries with shorter names, so that the length of the list does not refuse it.
        let mut entries = vec![json_entry(); 4];
        entries.insert(1, stored(&name, b"x"));
        assert_refused(&zip(&entries), "not part of an export");
    }
    // A name of 60 KB makes the list longer than any export's.
    let long = zip(&[json_entry(), stored("a".repeat(60_000), b"x")]);
    assert_refused(&long, "list of entries is too long");
}

#[test]
fn a_name_twice_is_refused() {
    assert_refused(&zip(&[json_entry(), json_entry()]), "one name");
    let image = stored(image_name(1), b"x");
    assert_refused(&zip(&[json_entry(), image.clone(), image]), "one name");
}

#[test]
fn links_folders_and_devices_are_refused() {
    for attributes in [
        0o120_777_u32 << 16,
        0o040_755 << 16,
        0o020_644 << 16,
        0o010_644 << 16,
        0o140_644 << 16,
        // The DOS attributes "folder" and "volume label".
        0x10,
        0x08,
    ] {
        let image = stored(image_name(1), b"/etc/passwd").with(|e| e.attributes = attributes);
        assert_refused(&zip(&[json_entry(), image]), "a link or a folder");
    }
}

#[test]
fn encrypted_and_streamed_entries_and_other_methods_are_refused() {
    // Encrypted, a data descriptor, patch data, strong encryption, a hidden directory.
    for bit in [0, 3, 5, 6, 13] {
        let entry = json_entry().both(|h| h.flags = 1 << bit);
        assert_refused(&zip(&[entry]), "encrypted or of an unknown kind");
    }
    for method in [1, 6, 9, 12, 14, 93, 98, 99, u16::MAX] {
        let entry = json_entry().both(|h| h.method = method);
        assert_refused(&zip(&[entry]), "does not read");
    }
}

#[test]
fn extra_fields_comments_and_split_zips_are_refused() {
    // A Unicode path field: another reader would take another name from it.
    let extra = vec![0x75, 0x70, 5, 0, 1, 0, 0, 0, 0];
    for entry in [
        json_entry().with(|e| e.central.extra.clone_from(&extra)),
        json_entry().with(|e| e.comment = b"hello".to_vec()),
        json_entry().with(|e| e.disk = 1),
    ] {
        assert_refused(&zip(&[entry]), "extra data");
    }
    // In the local header only.
    let entry = json_entry().with(|e| e.local.extra = extra);
    assert_refused(&zip(&[entry]), "does not agree");

    let good = zip(&[json_entry()]);
    let end = good.len() - 22;
    for (at, reason) in [
        // The number of this disk, of the directory's disk, and of the entries on this disk.
        (4, "split zip"),
        (6, "split zip"),
        (8, "split zip"),
        (20, "does not end as a zip"),
    ] {
        let mut bytes = good.clone();
        bytes[end + at] = bytes[end + at].wrapping_add(1);
        assert_refused(&bytes, reason);
    }
}

#[test]
fn a_local_header_that_disagrees_is_refused() {
    type Change = fn(&mut Header);
    let changes: [Change; 7] = [
        |h| h.name = b"gtt-export.jsoN".to_vec(),
        |h| h.crc ^= 1,
        |h| h.size += 1,
        |h| h.packed -= 1,
        |h| h.method = STORED,
        |h| h.flags = 0x0800,
        |h| h.signature ^= 1,
    ];
    for change in changes {
        let entry = json_entry().with(|e| change(&mut e.local));
        assert_refused(&zip(&[entry]), "does not agree");
    }
}

#[test]
fn entries_that_overlap_or_leave_a_gap_are_refused() {
    let image = |n| stored(image_name(n), &[7; 200]);
    // Two entries that share one local header, and one that starts inside another.
    for start in [0, 10] {
        let second = image(2).with(|e| e.start = Some(start));
        assert_refused(&zip(&[image(1), second, json_entry()]), "overlap");
    }
    // A header that is the data of the entry before: the way a bomb uses its data many times.
    let inner = zip(&[json_entry()]);
    let inner = &inner[..inner.len() - 22 - 46 - JSON_NAME.len()];
    let outer = stored(image_name(1), inner);
    let start = 30 + image_name(1).len();
    let mut shared = json_entry().with(|e| e.start = Some(start as u32));
    let mut bytes = zip(&[outer.clone(), shared.clone()]);
    assert_refused(&bytes, "overlap");
    // The same without the real copy of the second entry.
    let copy = 30 + JSON_NAME.len() + shared.data.len();
    let at = start + inner.len();
    bytes.drain(at..at + copy);
    let end = bytes.len() - 6;
    bytes[end..end + 4].copy_from_slice(&(at as u32).to_le_bytes());
    assert_refused(&bytes, "overlap");

    assert_refused(&zip_with_gap(&[json_entry()], b"hidden"), "data between");
    assert_refused(
        &zip_with_gap(&[json_entry(), image(1)], b"hidden"),
        "data between",
    );
    // An offset past the end, and a size that reaches into the directory.
    shared.start = Some(u32::MAX);
    assert_refused(&zip(&[shared]), "overlap");
    let long = stored(JSON_NAME, JSON).both(|h| {
        h.size += 40;
        h.packed += 40;
    });
    assert_refused(&zip(&[long]), "wrong size");
}

#[test]
fn data_before_or_after_the_zip_is_refused() {
    let good = zip(&[json_entry()]);
    // A script before the zip, which lenient readers skip: the offsets do not count it, or do.
    let mut prefixed = b"PK#!/bin/sh\n".to_vec();
    prefixed.extend_from_slice(&good);
    assert_refused(&prefixed, "not where it must be");
    let end = prefixed.len() - 6;
    let start = (prefixed.len() - 22 - 46 - JSON_NAME.len()) as u32;
    prefixed[end..end + 4].copy_from_slice(&start.to_le_bytes());
    assert_refused(&prefixed, "does not agree");
    let entry = start as usize + 42;
    prefixed[entry] = 12;
    assert_refused(&prefixed, "overlap, or have data between");
    let mut followed = good.clone();
    followed.push(0);
    assert_refused(&followed, "does not end as a zip");
    // A comment with a second end record in it: two readers would find two zips.
    let mut commented = good.clone();
    let length = commented.len();
    commented[length - 2] = 22;
    commented.extend(end_record(0, 0, 0));
    assert_refused(&commented, "not where it must be");
}

#[test]
fn a_zip_that_is_cut_short_is_refused_at_every_length() {
    let good = zip(&[stored(image_name(1), b"picture"), json_entry()]);
    for length in 2..good.len() {
        let error = open_with(&good[..length], LIMITS).expect_err("cut");
        assert_eq!(error.code(), "transfer.invalid_file", "{length}");
    }
}

#[test]
fn a_damaged_zip_never_panics_and_never_gives_other_data() {
    let good = zip(&[stored(image_name(1), b"picture"), json_entry()]);
    for at in 0..good.len() {
        for mask in [0x01, 0x80, 0xFF] {
            let mut bytes = good.clone();
            bytes[at] ^= mask;
            // A few bytes mean nothing here (the time, the version, who made it).
            if let Ok((archive, json)) = open_with(&bytes, LIMITS) {
                assert_eq!(json, JSON, "byte {at}");
                for (game_id, kind) in archive.images().collect::<Vec<_>>() {
                    assert_eq!(archive.read(game_id, kind).expect("image"), b"picture");
                }
            }
        }
    }
}

#[test]
fn the_number_of_entries_is_checked_before_they_are_read() {
    let end = |count: u16, size: u32| {
        let mut bytes = vec![0; size as usize];
        bytes.extend(end_record(count, size, 0));
        bytes
    };
    let max = MAX_ENTRIES as u16;
    assert_eq!(max, 10_001);
    // 0xFFFF stands for Zip64.
    for count in [max + 1, u16::MAX] {
        assert_refused(&end(count, 46 * 100), "too many entries");
    }
    // A list that is longer than its entries can be, and one that is shorter.
    assert_refused(&end(1, 99), "too long");
    assert_refused(&end(max, 46), "damaged");
    assert_refused(&end(0, 0), "has no gtt-export.json");
    // One entry that is not counted.
    let mut bytes = zip(&[json_entry(), stored(image_name(1), b"")]);
    let count = bytes.len() - 14;
    for at in [0, 2] {
        bytes[count + at] = 1;
    }
    assert_refused(&bytes, "list of entries");
}

#[test]
fn the_most_entries_pass() {
    // Every image of the largest library, with little in it.
    let mut entries: Vec<Raw> = (1..=5_000)
        .flat_map(|n| {
            [
                stored(image_name(n), b"icon"),
                stored(format!("images/{}/hero.png", uid(n)), b"hero"),
            ]
        })
        .collect();
    entries.push(json_entry());
    let (archive, _) = open_with(&zip(&entries), LIMITS).expect("passes");
    assert_eq!(archive.images().count(), 10_000);
}

#[test]
fn a_zip_without_the_json_is_refused() {
    assert_refused(
        &zip(&[stored(image_name(1), b"x")]),
        "has no gtt-export.json",
    );
}

#[test]
fn an_entry_that_unpacks_to_too_much_is_refused() {
    let limits = Limits {
        json: 1024 * 1024,
        image: 100_000,
        ..LIMITS
    };
    // By its own word.
    let zeros = vec![0; 100_001];
    let bomb = zip(&[json_entry(), stored(image_name(1), &zeros)]);
    let error = open_with(&bomb, limits).expect_err("too large");
    assert!(error.to_string().contains("larger than 20 MiB"), "{error}");
    let fits = zip(&[json_entry(), stored(image_name(1), &zeros[1..])]);
    open_with(&fits, limits).expect("at the limit");
    let json = zip(&[deflated(JSON_NAME, &vec![b' '; 1024 * 1024 + 1])]);
    assert!(json.len() < 2000, "a small file");
    let error = open_with(&json, limits).expect_err("too large");
    assert_eq!(error.code(), "transfer.too_large");

    // It lies: the bytes that come out count, and stop at the declared size.
    let lies = json_entry().both(|h| h.size = 10);
    assert_refused(&zip(&[lies]), "larger than it says");
    let lies = stored(image_name(1), &zeros).both(|h| h.size = 10);
    assert_refused(&zip(&[lies, json_entry()]), "wrong size");
    let more = json_entry().both(|h| h.size += 1);
    assert_refused(&zip(&[more]), "smaller than it says");
    let stored = stored(JSON_NAME, JSON).both(|h| h.size += 1);
    assert_refused(&zip(&[stored]), "wrong size");
}

#[test]
fn the_real_limits_are_the_documented_ones() {
    assert_eq!(LIMITS.file, 4 << 30);
    assert_eq!(LIMITS.unpacked, 4 << 30);
    assert_eq!(LIMITS.json, 32 << 20);
    assert_eq!(LIMITS.image, 20 << 20);
    // Refused from the header alone.
    let large = stored(image_name(1), b"x").both(|h| {
        h.size = (20 << 20) + 1;
        h.packed = h.size;
    });
    assert_refused(&zip(&[json_entry(), large]), "larger than 20 MiB");
}

/// The export only stores images. Deflate packs a PNG of one color again, so a small file could hold
/// thousands of images that each take long to decode.
#[test]
fn a_deflated_image_is_refused() {
    for (name, picture) in [
        (image_name(1), vec![0; 100_000]),
        (format!("images/{}/hero.png", uid(1)), b"small".to_vec()),
        (image_name(2), Vec::new()),
    ] {
        let entries = [deflated(name, &picture), json_entry()];
        assert_refused(&zip(&entries), "compressed image");
    }
}

#[test]
fn entries_that_are_too_large_together_are_refused() {
    let limits = Limits {
        unpacked: 1_000_000,
        ..LIMITS
    };
    let zeros = vec![0; 100_000];
    let mut entries = vec![json_entry()];
    entries.extend((1..=9).map(|n| stored(image_name(n), &zeros)));
    open_with(&zip(&entries), limits).expect("900 KB");
    entries.push(stored(image_name(10), &zeros));
    let error = open_with(&zip(&entries), limits).expect_err("too large");
    assert!(error.to_string().contains("too much data"), "{error}");
}

#[test]
fn a_file_over_the_limit_is_refused_before_it_is_read() {
    let good = zip(&[json_entry()]);
    let limits = Limits {
        file: good.len() as u64,
        ..LIMITS
    };
    open_with(&good, limits).expect("at the limit");
    let error = open_with(
        &good,
        Limits {
            file: limits.file - 1,
            ..limits
        },
    )
    .expect_err("over");
    assert_eq!(error.code(), "transfer.too_large");
    // The real limit, with a sparse file.
    let mut file = file_of(b"PK");
    file.set_len(LIMITS.file + 1).expect("sparse");
    file.rewind().expect("rewind");
    let error = check::read_source(file).expect_err("over 4 GiB");
    assert_eq!(error.code(), "transfer.too_large");
    assert!(error.to_string().contains("4096 MiB"));
}

#[test]
fn damaged_data_is_refused() {
    let entry = json_entry().both(|h| h.crc ^= 1);
    assert_refused(&zip(&[entry]), "damaged");
    let entry = stored(JSON_NAME, JSON).with(|e| e.data[0] ^= 1);
    assert_refused(&zip(&[entry]), "damaged");
    // Data after the end of the deflate stream, and a stream without its end.
    let longer = json_entry()
        .with(|e| e.data.push(0))
        .both(|h| h.packed += 1);
    assert_refused(&zip(&[longer]), "damaged");
    let shorter = json_entry()
        .with(|e| {
            e.data.pop();
        })
        .both(|h| h.packed -= 1);
    assert_refused(&zip(&[shorter]), "damaged");
    let empty = json_entry().with(|e| e.data.clear()).both(|h| h.packed = 0);
    assert_refused(&zip(&[empty]), "damaged");
    // Not a deflate stream at all.
    let noise = json_entry().with(|e| e.data.fill(0xFF));
    assert_refused(&zip(&[noise]), "damaged");
}

#[test]
fn an_image_that_changes_after_the_check_is_refused() {
    let picture = vec![7; 1000];
    let entry = stored(image_name(1), &picture);
    let bytes = zip(&[json_entry(), entry]);
    let at = bytes
        .windows(4)
        .position(|w| w == [7; 4])
        .expect("the picture") as u64;
    let (id, kind) = (game_id(1), ImageKind::Icon);
    for (seek, new, reason) in [
        // The data, the size in the local header, and the name.
        (at + 10, &[8_u8][..], "damaged"),
        (at - 52 - 30 + 22 + 1, &[0xFF], "does not agree"),
        (at - 3, b"gif", "does not agree"),
    ] {
        let file = file_of(&bytes);
        let mut writer = file.try_clone().expect("clone");
        let (archive, _) = Archive::open(file, LIMITS).expect("passes");
        assert_eq!(archive.read(id, kind).expect("before"), picture);
        writer.seek(SeekFrom::Start(seek)).expect("seek");
        writer.write_all(new).expect("write");
        let error = archive.read(id, kind).expect_err("changed");
        assert!(error.to_string().contains(reason), "{error}");
        writer.set_len(at + 5).expect("cut");
        assert!(archive.read(id, kind).is_err(), "cut short");
    }
}

#[test]
fn the_writer_refuses_what_the_reader_would() {
    let time = jiff::civil::date(1970, 1, 1).at(0, 0, 0, 0);
    let write = |limits: Limits| {
        let mut writer = ZipWriter::new(Vec::new(), limits, time);
        writer.image(game_id(1), ImageKind::Icon, &[7; 1000])?;
        writer.json(JSON)?;
        writer.finish()
    };
    let whole = write(LIMITS).expect("written").len() as u64;
    let exact = Limits {
        file: whole,
        unpacked: 1000 + JSON.len() as u64,
        entries: 2,
        ..LIMITS
    };
    let bytes = write(exact).expect("at every limit");
    open_with(&bytes, exact).expect("the reader agrees");
    for limits in [
        Limits {
            file: exact.file - 1,
            ..exact
        },
        Limits {
            unpacked: exact.unpacked - 1,
            ..exact
        },
        Limits {
            entries: 1,
            ..exact
        },
    ] {
        let error = write(limits).expect_err("over a limit");
        assert_eq!(error.code(), "transfer.export_too_large");
        assert!(open_with(&bytes, limits).is_err(), "the reader agrees");
    }
}
