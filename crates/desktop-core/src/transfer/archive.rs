//! The zip of an export with images ([ADR 0101] § 1, § 3): the writer, and a reader for untrusted
//! files.
//!
//! **Why not a zip library.** A library reads every zip that is out there, and has to be lenient:
//! it searches for the end record behind a comment, accepts data before the archive, keeps only the
//! last of two entries with one name, and does not say when a local header disagrees with the
//! central directory. Each of these must refuse the file here, and none can be seen from outside
//! the library. The subset that GTT writes is small, so the reader takes that subset and nothing
//! else. `flate2` (already in the tree for PNG) inflates.
//!
//! **What the reader takes.** The file is the entries, the central directory and the end record,
//! without a gap, an overlap or a byte before, between or after them:
//!
//! - The end record is the last 22 bytes: no archive comment, one disk, no Zip64.
//! - Every name is `gtt-export.json` or `images/<game id>/icon.png` / `hero.png`, once. No name is
//!   ever used as a path.
//! - An entry is a regular file with no encryption, no data descriptor, no extra field and no
//!   comment. The JSON is stored or deflated. An image is stored: the export never deflates one,
//!   and a deflated image could hide thousands of large PNGs in a small file.
//! - The local headers repeat the central directory's values, and the entries lie one after the
//!   other from the first byte of the file. So two entries cannot share data.
//! - The bytes that come out are counted, for each entry and in total. The sizes in the headers
//!   only make a limit smaller.
//!
//! [`Archive::open`] checks all of this and reads every entry once, keeping nothing. A later
//! [`Archive::read`] checks the bytes of its entry again, because the file can change in between.
//!
//! [ADR 0101]: ../../../../docs/decisions/0101-export-with-images-format-version-3.md

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};

use flate2::{Compress, Compression, Crc, Decompress, FlushCompress, FlushDecompress, Status};
use uuid::Uuid;

use super::check::{MAX_FILE_BYTES, MAX_GAMES};
use crate::assets::ImageKind;
use crate::error::{CoreError, CoreResult};
use crate::ids::GameId;

/// The name of the JSON in the zip.
pub(super) const JSON_NAME: &str = "gtt-export.json";
/// The largest zip, written and read: 4 GiB. Every offset in it fits the 32 bits of a plain zip.
pub const MAX_ZIP_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// The largest image in a zip: 20 MiB, as for a file the user picks.
pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// The most entries: the JSON, and two images for each game.
pub(super) const MAX_ENTRIES: usize = 1 + 2 * MAX_GAMES;

const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const END_SIGNATURE: u32 = 0x0605_4b50;
const LOCAL_BYTES: usize = 30;
const CENTRAL_BYTES: usize = 46;
const END_BYTES: usize = 22;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;
/// The flag bits that change nothing here: 1 and 2 (how hard deflate tried) and 11 (the name is
/// UTF-8). Every other bit is refused: encryption, a data descriptor, patch data.
const HARMLESS_FLAGS: u16 = 0b0000_1000_0000_0110;
/// Version 2.0 of the zip format: deflate.
const VERSION_NEEDED: u16 = 20;
/// Made on Unix, so that the mode of an entry counts.
const MADE_BY: u16 = (3 << 8) | VERSION_NEEDED;
/// A regular file that only its owner reads and writes.
const ENTRY_MODE: u32 = 0o100_600;
/// The type bits of a Unix mode, and the type "regular file".
const TYPE_BITS: u32 = 0o170_000;
const REGULAR_FILE: u32 = 0o100_000;
/// The DOS attributes "folder" and "volume label".
const DOS_NO_FILE: u32 = 0x18;
const CHUNK: usize = 64 * 1024;

/// The limits of a zip. Tests make them small.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// The largest zip.
    pub(super) file: u64,
    /// The most bytes that all entries together may hold when they are unpacked.
    pub(super) unpacked: u64,
    pub(super) json: u64,
    pub(super) image: u64,
    pub(super) entries: usize,
}

pub(super) const LIMITS: Limits = Limits {
    file: MAX_ZIP_BYTES,
    unpacked: MAX_ZIP_BYTES,
    json: MAX_FILE_BYTES,
    image: MAX_IMAGE_BYTES,
    entries: MAX_ENTRIES,
};

/// What an entry is: its name, parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum EntryName {
    Json,
    /// An image, with whether it is the hero (the icon comes first).
    Image(GameId, bool),
}

impl EntryName {
    pub(super) fn image(game_id: GameId, kind: ImageKind) -> Self {
        Self::Image(game_id, kind == ImageKind::Hero)
    }

    fn text(self) -> String {
        match self {
            Self::Json => JSON_NAME.to_owned(),
            Self::Image(game_id, hero) => {
                let kind = if hero { "hero" } else { "icon" };
                format!("images/{game_id}/{kind}.png")
            }
        }
    }

    /// The entry of exactly this name: the parsed parts must spell it again.
    fn parse(name: &[u8]) -> Option<Self> {
        let name = std::str::from_utf8(name).ok()?;
        if name == JSON_NAME {
            return Some(Self::Json);
        }
        let (id, file) = name.strip_prefix("images/")?.split_once('/')?;
        let hero = match file {
            "icon.png" => false,
            "hero.png" => true,
            _ => return None,
        };
        let entry = Self::Image(GameId::from_uuid(Uuid::try_parse(id).ok()?), hero);
        (entry.text() == name).then_some(entry)
    }
}

/// The longest name of an entry: `images/<36 characters>/hero.png`.
const MAX_NAME_BYTES: usize = 52;

fn invalid(reason: &str) -> CoreError {
    CoreError::TransferInvalid {
        message: format!("The zip cannot be imported: {reason}"),
        details: Some(serde_json::json!({ "array": null, "index": null, "field": "zip" })),
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The values that both headers of an entry must have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Facts {
    flags: u16,
    method: u16,
    crc: u32,
    packed: u32,
    size: u32,
}

impl Facts {
    /// From the bytes that start at the flags: the same layout in both headers.
    fn parse(bytes: &[u8]) -> Self {
        Self {
            flags: u16_at(bytes, 0),
            method: u16_at(bytes, 2),
            // Bytes 4 to 7 are the time: nothing depends on it.
            crc: u32_at(bytes, 8),
            packed: u32_at(bytes, 12),
            size: u32_at(bytes, 16),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    facts: Facts,
    /// Where the local header starts.
    start: u64,
}

/// A checked zip, with the one open handle that everything is read through.
#[derive(Debug)]
pub(super) struct Archive {
    file: File,
    entries: BTreeMap<EntryName, Entry>,
}

impl Archive {
    /// Checks the zip in `file` by every rule of the module docs. Returns it with the bytes of its
    /// JSON. Blocking: it reads the whole file.
    ///
    /// # Errors
    ///
    /// `transfer.invalid_file`, `transfer.too_large`, or `internal.io`.
    pub(super) fn open(file: File, limits: Limits) -> CoreResult<(Self, Vec<u8>)> {
        let length = file.metadata()?.len();
        if length > limits.file {
            return Err(CoreError::TransferTooLarge {
                max_mib: limits.file / (1024 * 1024),
            });
        }
        let mut archive = Self {
            file,
            entries: BTreeMap::new(),
        };
        let directory_start = archive.read_directory(length, limits)?;
        archive.check_layout(directory_start)?;

        let mut json = Vec::new();
        let mut left = limits.unpacked;
        for (name, entry) in &archive.entries {
            let keep = (*name == EntryName::Json).then_some(&mut json);
            // The declared size is within the entry's own limit; here the total counts too.
            if u64::from(entry.facts.size) > left {
                return Err(invalid("it unpacks to too much data"));
            }
            left -= archive.unpack(*name, entry, keep)?;
        }
        Ok((archive, json))
    }

    /// Reads the end record and the central directory. Returns where the directory starts.
    fn read_directory(&mut self, length: u64, limits: Limits) -> CoreResult<u64> {
        let Some(end_start) = length.checked_sub(END_BYTES as u64) else {
            return Err(invalid("it is not complete"));
        };
        let mut end = [0; END_BYTES];
        self.read_at(end_start, &mut end)?;
        if u32_at(&end, 0) != END_SIGNATURE || u16_at(&end, 20) != 0 {
            return Err(invalid(
                "it does not end as a zip of GTT does. It is not complete, or another program \
                 wrote it",
            ));
        }
        let count = u16_at(&end, 10);
        if u16_at(&end, 4) != 0 || u16_at(&end, 6) != 0 || u16_at(&end, 8) != count {
            return Err(invalid("it is one part of a split zip"));
        }
        // Before any entry is kept. This also refuses 0xFFFF, which stands for Zip64.
        let count = usize::from(count);
        if count > limits.entries {
            return Err(invalid("it has too many entries"));
        }
        let size = u64::from(u32_at(&end, 12));
        let start = u64::from(u32_at(&end, 16));
        if start + size != end_start {
            return Err(invalid("its list of entries is not where it must be"));
        }
        if size > (count * (CENTRAL_BYTES + MAX_NAME_BYTES)) as u64 {
            return Err(invalid("its list of entries is too long"));
        }
        let mut directory = vec![0; usize::try_from(size).unwrap_or(0)];
        self.read_at(start, &mut directory)?;
        let mut rest = directory.as_slice();
        for _ in 0..count {
            rest = self.add_entry(rest, limits)?;
        }
        if !rest.is_empty() {
            return Err(invalid("its list of entries has data after the last entry"));
        }
        if !self.entries.contains_key(&EntryName::Json) {
            return Err(invalid("it has no gtt-export.json"));
        }
        Ok(start)
    }

    /// Checks the first header of `directory` and keeps its entry. Returns the headers after it.
    fn add_entry<'a>(&mut self, directory: &'a [u8], limits: Limits) -> CoreResult<&'a [u8]> {
        let damaged = || invalid("its list of entries is damaged");
        let (header, rest) = directory
            .split_at_checked(CENTRAL_BYTES)
            .ok_or_else(damaged)?;
        if u32_at(header, 0) != CENTRAL_SIGNATURE {
            return Err(damaged());
        }
        let (name, rest) = rest
            .split_at_checked(usize::from(u16_at(header, 28)))
            .ok_or_else(damaged)?;
        let name = EntryName::parse(name)
            .ok_or_else(|| invalid("it has an entry that is not part of an export"))?;
        let facts = Facts::parse(&header[8..]);
        if facts.flags & !HARMLESS_FLAGS != 0 {
            return Err(invalid(
                "it has an entry that is encrypted or of an unknown kind",
            ));
        }
        // The extra field, the comment and the number of the disk.
        if u16_at(header, 30) != 0 || u16_at(header, 32) != 0 || u16_at(header, 34) != 0 {
            return Err(invalid("it has an entry with extra data"));
        }
        let attributes = u32_at(header, 38);
        let mode_type = (attributes >> 16) & TYPE_BITS;
        if attributes & DOS_NO_FILE != 0 || (mode_type != 0 && mode_type != REGULAR_FILE) {
            return Err(invalid("it has a link or a folder"));
        }
        match facts.method {
            STORED if facts.packed == facts.size => {}
            STORED => return Err(invalid("an entry has a wrong size")),
            DEFLATED if name == EntryName::Json => {}
            DEFLATED => return Err(invalid("it has a compressed image")),
            _ => {
                return Err(invalid(
                    "an entry is packed in a way that GTT does not read",
                ));
            }
        }
        let size = u64::from(facts.size);
        match name {
            EntryName::Json if size > limits.json => {
                return Err(CoreError::TransferTooLarge {
                    max_mib: limits.json / (1024 * 1024),
                });
            }
            EntryName::Image(..) if size > limits.image => {
                return Err(invalid("an image is larger than 20 MiB"));
            }
            _ => {}
        }
        let entry = Entry {
            facts,
            start: u64::from(u32_at(header, 42)),
        };
        if self.entries.insert(name, entry).is_some() {
            return Err(invalid("it has two entries with one name"));
        }
        Ok(rest)
    }

    /// Checks that the entries fill the file from its first byte to `end` without a gap or an
    /// overlap, and that every local header says what the central directory says.
    fn check_layout(&self, end: u64) -> CoreResult<()> {
        let mut by_start: Vec<_> = self.entries.iter().collect();
        by_start.sort_by_key(|(_, entry)| entry.start);
        let mut next = 0;
        for (name, entry) in by_start {
            if entry.start != next {
                return Err(invalid("its entries overlap, or have data between them"));
            }
            next = data_start(*name, entry) + u64::from(entry.facts.packed);
            if next > end {
                return Err(invalid("an entry has a wrong size"));
            }
            self.check_local_header(*name, entry)?;
        }
        if next == end {
            Ok(())
        } else {
            Err(invalid("it has data between its entries and their list"))
        }
    }

    fn check_local_header(&self, name: EntryName, entry: &Entry) -> CoreResult<()> {
        let text = name.text();
        let mut header = vec![0; LOCAL_BYTES + text.len()];
        self.read_at(entry.start, &mut header)?;
        let agrees = u32_at(&header, 0) == LOCAL_SIGNATURE
            && Facts::parse(&header[6..]) == entry.facts
            && usize::from(u16_at(&header, 26)) == text.len()
            // No extra field.
            && u16_at(&header, 28) == 0
            && header[LOCAL_BYTES..] == *text.as_bytes();
        if agrees {
            Ok(())
        } else {
            Err(invalid("an entry does not agree with the list of entries"))
        }
    }

    /// The images that the zip holds.
    pub(super) fn images(&self) -> impl Iterator<Item = (GameId, ImageKind)> + '_ {
        self.entries.keys().filter_map(|name| match name {
            EntryName::Json => None,
            EntryName::Image(game_id, true) => Some((*game_id, ImageKind::Hero)),
            EntryName::Image(game_id, false) => Some((*game_id, ImageKind::Icon)),
        })
    }

    /// The bytes of an image, read now and checked again: its local header, its size and its
    /// checksum. Blocking.
    ///
    /// # Errors
    ///
    /// `transfer.invalid_file` when the file changed since [`open`](Self::open), or `internal.io`.
    pub(super) fn read(&self, game_id: GameId, kind: ImageKind) -> CoreResult<Vec<u8>> {
        let name = EntryName::image(game_id, kind);
        let entry = self
            .entries
            .get(&name)
            .ok_or_else(|| invalid("it does not have this image"))?;
        self.check_local_header(name, entry)?;
        let mut bytes = Vec::new();
        self.unpack(name, entry, Some(&mut bytes))?;
        Ok(bytes)
    }

    fn read_at(&self, start: u64, bytes: &mut [u8]) -> CoreResult<()> {
        let mut file = &self.file;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(bytes).map_err(cut_short)
    }

    /// Unpacks an entry, into `keep` when there is one, and checks its size and its checksum.
    /// Stops at the first byte past the declared size, which is within the limit of the entry's
    /// kind. Returns how many bytes came out.
    fn unpack(
        &self,
        name: EntryName,
        entry: &Entry,
        mut keep: Option<&mut Vec<u8>>,
    ) -> CoreResult<u64> {
        let size = u64::from(entry.facts.size);
        let mut file = &self.file;
        file.seek(SeekFrom::Start(data_start(name, entry)))?;
        let packed = file.take(u64::from(entry.facts.packed));
        let mut crc = Crc::new();
        let mut count = 0_u64;
        let mut take = |bytes: &[u8]| {
            count += bytes.len() as u64;
            if count > size {
                return Err(invalid("an entry is larger than it says"));
            }
            crc.update(bytes);
            if let Some(keep) = keep.as_deref_mut() {
                keep.extend_from_slice(bytes);
            }
            Ok(())
        };
        if entry.facts.method == DEFLATED {
            inflate(packed, &mut take)?;
        } else {
            copy_chunks(packed, &mut take)?;
        }
        if count != size {
            return Err(invalid("an entry is smaller than it says"));
        }
        if crc.sum() != entry.facts.crc {
            return Err(invalid("an entry is damaged"));
        }
        Ok(count)
    }
}

fn data_start(name: EntryName, entry: &Entry) -> u64 {
    entry.start + (LOCAL_BYTES + name.text().len()) as u64
}

/// The file ends too early only when it changed while it was read.
fn cut_short(error: io::Error) -> CoreError {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        invalid("it is not complete")
    } else {
        error.into()
    }
}

fn copy_chunks(
    mut from: impl Read,
    take: &mut impl FnMut(&[u8]) -> CoreResult<()>,
) -> CoreResult<()> {
    let mut chunk = vec![0; CHUNK];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(count) => take(&chunk[..count])?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// Inflates `packed`. The deflate stream must end exactly where `packed` ends.
fn inflate(packed: impl Read, take: &mut impl FnMut(&[u8]) -> CoreResult<()>) -> CoreResult<()> {
    use std::io::BufRead;

    let damaged = || invalid("an entry is damaged");
    let mut packed = BufReader::with_capacity(CHUNK, packed);
    let mut inflater = Decompress::new(false);
    let mut chunk = vec![0; CHUNK];
    loop {
        let input = packed.fill_buf()?;
        let (read_before, written_before) = (inflater.total_in(), inflater.total_out());
        let status = inflater
            .decompress(input, &mut chunk, FlushDecompress::None)
            .map_err(|_| damaged())?;
        let read = usize::try_from(inflater.total_in() - read_before).unwrap_or(0);
        let written = usize::try_from(inflater.total_out() - written_before).unwrap_or(0);
        packed.consume(read);
        take(&chunk[..written])?;
        if status == Status::StreamEnd {
            return if packed.fill_buf()?.is_empty() {
                Ok(())
            } else {
                Err(damaged())
            };
        }
        // No progress, with room for the output: the stream wants input that is not there.
        if read == 0 && written == 0 {
            return Err(damaged());
        }
    }
}

/// `bytes` as a raw deflate stream.
fn deflate(bytes: &[u8]) -> CoreResult<Vec<u8>> {
    let mut deflater = Compress::new(Compression::default(), false);
    let mut out = Vec::with_capacity(bytes.len() / 4 + CHUNK);
    loop {
        let done = usize::try_from(deflater.total_in()).unwrap_or(usize::MAX);
        let status = deflater
            .compress_vec(
                bytes.get(done..).unwrap_or_default(),
                &mut out,
                FlushCompress::Finish,
            )
            .map_err(|e| CoreError::Internal {
                detail: e.to_string(),
            })?;
        if status == Status::StreamEnd {
            return Ok(out);
        }
        out.reserve(CHUNK);
    }
}

/// Writes the zip of an export, entry by entry, front to back.
#[derive(Debug)]
pub(super) struct ZipWriter<W> {
    out: W,
    limits: Limits,
    /// The DOS time and date of every entry.
    time: (u16, u16),
    written: u64,
    unpacked: u64,
    entries: usize,
    directory: Vec<u8>,
}

impl<W: Write> ZipWriter<W> {
    pub(super) fn new(out: W, limits: Limits, time: jiff::civil::DateTime) -> Self {
        Self {
            out,
            limits,
            time: dos_time(time),
            written: 0,
            unpacked: 0,
            entries: 0,
            directory: Vec::new(),
        }
    }

    /// Adds an image as it is: a PNG does not get smaller.
    pub(super) fn image(&mut self, game_id: GameId, kind: ImageKind, png: &[u8]) -> CoreResult<()> {
        self.add(EntryName::image(game_id, kind), STORED, png, png)
    }

    /// Adds the JSON, deflated.
    pub(super) fn json(&mut self, text: &[u8]) -> CoreResult<()> {
        self.add(EntryName::Json, DEFLATED, text, &deflate(text)?)
    }

    fn add(&mut self, name: EntryName, method: u16, bytes: &[u8], packed: &[u8]) -> CoreResult<()> {
        let too_large = || CoreError::TransferExportTooLarge {
            reason: "the images are too large together: a zip can hold 4 GiB",
        };
        let name = name.text();
        self.entries += 1;
        self.unpacked += bytes.len() as u64;
        // With the central directory and the end record, so that the finished file fits too.
        let finished = self.written
            + (LOCAL_BYTES + CENTRAL_BYTES + 2 * name.len() + packed.len()) as u64
            + (self.directory.len() + END_BYTES) as u64;
        if finished > self.limits.file || self.unpacked > self.limits.unpacked {
            return Err(too_large());
        }
        if self.entries > self.limits.entries {
            return Err(CoreError::TransferExportTooLarge {
                reason: "there are too many images",
            });
        }
        let mut crc = Crc::new();
        crc.update(bytes);
        // The checks above keep every number within 32 bits.
        let narrow = |n: u64| u32::try_from(n).map_err(|_| too_large());
        let start = narrow(self.written)?;

        // From the version to the length of the extra field: the same in both headers.
        let mut shared = Vec::with_capacity(26);
        for value in [VERSION_NEEDED, 0, method, self.time.0, self.time.1] {
            shared.extend_from_slice(&value.to_le_bytes());
        }
        for value in [
            crc.sum(),
            narrow(packed.len() as u64)?,
            narrow(bytes.len() as u64)?,
        ] {
            shared.extend_from_slice(&value.to_le_bytes());
        }
        shared.extend_from_slice(&u16::try_from(name.len()).unwrap_or(0).to_le_bytes());
        shared.extend_from_slice(&0_u16.to_le_bytes());

        let mut header = LOCAL_SIGNATURE.to_le_bytes().to_vec();
        header.extend_from_slice(&shared);
        header.extend_from_slice(name.as_bytes());
        self.put(&header)?;
        self.put(packed)?;

        self.directory
            .extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
        self.directory.extend_from_slice(&MADE_BY.to_le_bytes());
        self.directory.extend_from_slice(&shared);
        // No comment, the first disk, no internal attributes.
        self.directory.extend_from_slice(&[0; 6]);
        self.directory
            .extend_from_slice(&(ENTRY_MODE << 16).to_le_bytes());
        self.directory.extend_from_slice(&start.to_le_bytes());
        self.directory.extend_from_slice(name.as_bytes());
        Ok(())
    }

    fn put(&mut self, bytes: &[u8]) -> CoreResult<()> {
        self.out.write_all(bytes)?;
        self.written += bytes.len() as u64;
        Ok(())
    }

    /// Writes the central directory and the end record, and gives the output back.
    pub(super) fn finish(mut self) -> CoreResult<W> {
        let count = u16::try_from(self.entries).unwrap_or(u16::MAX);
        let start = u32::try_from(self.written).unwrap_or(u32::MAX);
        let directory = std::mem::take(&mut self.directory);
        self.put(&directory)?;
        let mut end = END_SIGNATURE.to_le_bytes().to_vec();
        end.extend_from_slice(&[0; 4]);
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(
            &u32::try_from(directory.len())
                .unwrap_or(u32::MAX)
                .to_le_bytes(),
        );
        end.extend_from_slice(&start.to_le_bytes());
        end.extend_from_slice(&[0; 2]);
        self.put(&end)?;
        Ok(self.out)
    }
}

/// The DOS time and date of a local time, to two seconds, from 1980 to 2107.
fn dos_time(time: jiff::civil::DateTime) -> (u16, u16) {
    if !(1980..=2107).contains(&time.year()) {
        // 1980-01-01: the first day the format has.
        return (0, (1 << 5) | 1);
    }
    let part = |value: i8| u16::from(value.unsigned_abs());
    (
        (part(time.hour()) << 11) | (part(time.minute()) << 5) | (part(time.second()) / 2),
        ((time.year().unsigned_abs() - 1980) << 9) | (part(time.month()) << 5) | part(time.day()),
    )
}
