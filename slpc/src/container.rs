// Reading a container.
//
// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use toml_edit::DocumentMut;
use zip::ZipArchive;

use crate::error::{EntryKind, Error, Malformed, MemberError, Result, Unsupported};
use crate::{central, flyleaf, name, Limits, FLYLEAF_MEMBER, VERSION, VERSION_KEY};

const FLYLEAF_MEMBER_1_0: &str = "slipcase.metadata.toml";

/// One member of the central directory, as far as this library cares.
///
/// Collected in a single pass at open time because `ZipArchive` lends out one
/// member at a time and re-reading the directory per lookup would be the same
/// work done repeatedly. The rewrite path walks the same list to copy members
/// through in the order they arrived.
pub(crate) struct Entry {
    raw: Vec<u8>,
    pub(crate) kind: EntryKind,
    /// The member's uncompressed length, kept from the same pass that read the
    /// name and the kind. It is eight bytes per member against a lookup that
    /// would otherwise need the archive, and needing the archive is what would
    /// make asking a member's size require `&mut`.
    size: u64,
    /// The CRC-32 the archive records for the member, kept from the same pass
    /// as the name and the size. Here for the reason `size` is: the central
    /// directory has it, and going back to the archive is what would make
    /// asking need `&mut`.
    crc: u32,
    /// Whether general purpose bit 0 is set on the member.
    pub(crate) encrypted: bool,
    /// The compression method's number, when it is one this build carries no
    /// decoder for, and `None` for every method it can decode. Kept for the
    /// same reason as `size`: the answer is in the central directory, and going
    /// back to the archive for it is what would need `&mut`.
    pub(crate) unsupported_method: Option<u16>,
}

impl Entry {
    pub(crate) fn readable(&self) -> std::result::Result<(), Unsupported> {
        if self.encrypted {
            return Err(Unsupported::Encrypted);
        }
        match self.unsupported_method {
            Some(m) => Err(Unsupported::Compression(m)),
            None => Ok(()),
        }
    }
}

/// Collect what the central directory says about every member, in one pass.
///
/// From the central directory alone: no member's local file header is read, so
/// damage to a member's own bytes leaves the listing whole (SPEC 2.1). Nothing
/// here decompresses anything.
fn entries_of<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<Vec<Entry>> {
    let mut entries = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let f = archive.by_index_data(i).map_err(Error::from_zip)?;
        entries.push(Entry {
            raw: f.name_raw().to_owned(),
            kind: EntryKind::from_attributes(
                f.system() == zip::System::Unix,
                f.external_attributes(),
            ),
            size: f.size(),
            crc: f.crc32(),
            encrypted: f.encrypted(),
            unsupported_method: unsupported_method(f.compression()),
        });
    }
    Ok(entries)
}

/// The method's number, when it is one this build carries no decoder for.
///
/// The ZIP crate gates each `CompressionMethod` variant behind one of its own
/// features, so a method the build was not given arrives as `Unsupported`
/// carrying the number the archive stated.
#[allow(deprecated)]
fn unsupported_method(method: zip::CompressionMethod) -> Option<u16> {
    match method {
        zip::CompressionMethod::Unsupported(id) => Some(id),
        _ => None,
    }
}

/// How many members of the central directory carry a given name.
///
/// A name is either absent, borne by one member, or borne by several, and SPEC
/// 2.1 has a different thing to say about each. Which error a caller raises
/// depends on which name it was looking for, so this reports and does not
/// decide.
pub(crate) enum Located {
    One(usize),
    None,
    Several(usize),
}

/// Find the one archive member whose name decodes to `want`.
///
/// Counting happens over the central directory read in `central.rs`, because
/// `ZipArchive` keys its own directory by name and cannot see a duplicate. The
/// index returned is the archive's, found by the name's raw bytes.
///
/// Matching on raw bytes is exact here, and only because the count ran first.
/// Two members can carry one byte string and decode differently only when their
/// flag bits differ over non-ASCII bytes; over ASCII both branches agree, which
/// would make them duplicates and stop this before it began.
pub(crate) fn locate(entries: &[Entry], names: &[central::Recorded], want: &str) -> Located {
    let mut matched = names.iter().filter(|n| n.decodes_to(want));
    let Some(first) = matched.next() else {
        return Located::None;
    };
    let count = 1 + matched.count();
    if count > 1 {
        return Located::Several(count);
    }
    // The archive and the central directory are the same directory, so an entry
    // counted there is an entry here.
    match entries.iter().position(|e| e.raw == first.bytes) {
        Some(i) => Located::One(i),
        None => Located::None,
    }
}

/// A Slipcase container, open for reading.
///
/// Reading needs `Read + Seek`, because a ZIP's central directory is at the end
/// of the file and there is no way to find a member without first finding that.
pub struct Container<R> {
    pub(crate) archive: ZipArchive<R>,
    pub(crate) entries: Vec<Entry>,
    /// Every central directory name, duplicates included, for the counting the
    /// ZIP crate cannot do. Kept so a rewrite can check the flyleaf it is
    /// about to write against the same archive.
    pub(crate) names: Vec<central::Recorded>,
    pub(crate) flyleaf_index: usize,
    doc: DocumentMut,
    bytes: Vec<u8>,
    version: String,
    content_file: String,
    /// `None` when `slipcase_version` is one this build does not implement, in
    /// which case the content file was never located. See [`Container::content`].
    pub(crate) content_index: Option<usize>,
}

impl Container<std::fs::File> {
    /// Open a container from a path.
    ///
    /// Named for [`std::fs::File::open`] rather than for symmetry with the
    /// packing side, because that convention is the one a reader already knows.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        Self::read(std::fs::File::open(path)?)
    }

    /// Open a container from a path, under bounds of the caller's choosing.
    ///
    /// [`Container::open`] with [`Limits::default`].
    pub fn open_with<P: AsRef<Path>>(path: P, limits: Limits) -> Result<Self> {
        Self::read_with(std::fs::File::open(path)?, limits)
    }
}

impl<R: Read + Seek> Container<R> {
    /// Read a container from anything seekable.
    ///
    /// Reads the central directory and the flyleaf member, and nothing else.
    /// The content file is not decompressed and not read, so a container whose
    /// content file uses a compression method this build lacks still opens.
    pub fn read(reader: R) -> Result<Self> {
        Self::read_with(reader, Limits::default())
    }

    /// Read a container, spending no more on the flyleaf member than `limits`
    /// allows.
    ///
    /// SPEC 6: identifying a container means decompressing and parsing that
    /// member, so a reader commits the memory before it knows whether the file
    /// was a container. A member over the bound is
    /// [`Unsupported::FlyleafTooLarge`], which is
    /// [`Undetermined`](crate::Verdict::Undetermined) and not a verdict against
    /// the file.
    pub fn read_with(mut reader: R, limits: Limits) -> Result<Self> {
        // Count names before the archive is built, because `ZipArchive` keys
        // its directory by name and two members sharing one arrive as a single
        // entry. SPEC 2.1 requires exactly one of each named member, which is
        // a question the crate cannot be asked.
        let names = central::names(&mut reader)?;
        let file_len = reader.seek(SeekFrom::End(0))?;
        reader.rewind()?;

        let mut archive = ZipArchive::new(reader).map_err(Error::from_zip)?;

        let entries = entries_of(&mut archive)?;
        let bounds = Bounds { limits, file_len };

        let flyleaf_index = match locate(&entries, &names, FLYLEAF_MEMBER) {
            Located::One(i) => i,
            Located::None => return Err(no_flyleaf(&mut archive, &entries, &names, bounds)),
            Located::Several(n) => return Err(Malformed::DuplicateFlyleafMember(n).into()),
        };

        // Buffering here is deliberate and is not the rule the content file lives
        // under: every caller of this library wants all of this member. What it
        // is not is small, which this said until it was measured — see
        // `read_flyleaf_member`.
        let bytes = read_flyleaf_member(
            &mut archive,
            flyleaf_index,
            entries[flyleaf_index].size,
            bounds,
        )?;

        let (doc, keys) = flyleaf::parse(&bytes)?;
        let crate::flyleaf::Keys {
            version,
            content_file,
        } = keys;

        // Everything past this point is a rule stated by version 1.1 of the
        // specification. A container declaring a version this build does not
        // implement is parsed and reported and no further, because SPEC 3
        // forbids assuming its rules are the ones written here.
        let content_index = if version == VERSION {
            Some(locate_content(&entries, &names, &content_file)?)
        } else {
            None
        };

        Ok(Self {
            archive,
            entries,
            names,
            flyleaf_index,
            doc,
            bytes,
            version,
            content_file,
            content_index,
        })
    }

    /// The `slipcase_version` as written.
    ///
    /// This and [`Container::content_name`] describe the container as it was
    /// read. Editing the document through [`Container::flyleaf_mut`] does not
    /// change them; the edited document is validated when it is written back.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The value of `content.file`.
    pub fn content_name(&self) -> &str {
        &self.content_file
    }

    /// The whole TOML document, unknown keys intact.
    pub fn flyleaf(&self) -> &DocumentMut {
        &self.doc
    }

    /// The whole TOML document, to be changed in place.
    pub fn flyleaf_mut(&mut self) -> &mut DocumentMut {
        &mut self.doc
    }

    /// The flyleaf member as stored, byte for byte.
    ///
    /// For a caller who wants a different parser, a schema validator, or a
    /// hash. Nothing else here promises to reproduce these bytes: TOML defines
    /// no canonical serialization, so re-serializing the document is not the
    /// same operation.
    pub fn flyleaf_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Whether `slipcase_version` is one this build implements.
    pub(crate) fn version_is_recognised(&self) -> bool {
        self.content_index.is_some()
    }

    /// The content file's length, uncompressed.
    ///
    /// Read from the central directory, which already carries it, so this
    /// decompresses nothing and costs no more than asking. For a caller sizing
    /// a progress bar, deciding whether a content file fits somewhere, or reporting
    /// what is in a container without extracting it.
    ///
    /// Fails the way [`Container::content`] does for a container declaring a
    /// version this build does not implement, since in that case the content file
    /// was never located.
    ///
    /// Borrows shared rather than mutably, unlike [`Container::content`], so it
    /// composes with [`Container::content_name`] in one expression — which is
    /// how anything reporting what is in a container asks the question:
    ///
    /// ```no_run
    /// # fn main() -> slpc::Result<()> {
    /// let c = slpc::Container::open("report.pdf.slpc")?;
    /// println!("{} is {} bytes", c.content_name(), c.content_size()?);
    /// # Ok(())
    /// # }
    /// ```
    pub fn content_size(&self) -> Result<u64> {
        let i = self
            .content_index
            .ok_or_else(|| Unsupported::Version(self.version.clone()))?;
        Ok(self.entries[i].size)
    }

    /// The CRC-32 the archive records for the content file.
    ///
    /// Read from the central directory alongside the size, so this decompresses
    /// nothing and costs no more than asking.
    ///
    /// **A ZIP field and not a Slipcase one.** SPEC 5 defines no checksum or
    /// fixity key, and this is not one arriving by another road. It is the
    /// value a ZIP writer computes over a member as it stores it and a ZIP
    /// reader verifies on the way back out, and it is recorded in every
    /// container because it is recorded in every archive. What it answers is
    /// whether a file is the one that came out of this container. What it does
    /// not answer is whether the container is the one somebody sent, and a
    /// caller wanting that needs something this crate does not offer and the
    /// specification does not define.
    ///
    /// For a caller holding a content file it extracted earlier and asking whether
    /// it has been edited since:
    ///
    /// ```no_run
    /// # fn main() -> slpc::Result<()> {
    /// let c = slpc::Container::open("report.pdf.slpc")?;
    /// let extracted = std::fs::read("report.pdf")?;
    /// if crc32fast::hash(&extracted) != c.content_crc()? {
    ///     println!("the copy on disk is not the one in the container");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Unsupported::Version`] where the container declares a version this
    /// build does not implement, since its content file was never located. Same
    /// refusal, and for the same reason, as [`Container::content_size`].
    pub fn content_crc(&self) -> Result<u32> {
        let i = self
            .content_index
            .ok_or_else(|| Unsupported::Version(self.version.clone()))?;
        Ok(self.entries[i].crc)
    }

    /// The permission bits the archive records for the content file, where it
    /// records any.
    ///
    /// `Ok(None)` where the container says nothing, which is the common case:
    /// an archive written on a system with no notion of a Unix mode records no
    /// high bits, and a reader has no business inventing some. The ZIP crate's
    /// own `unix_mode` does invent them — `S_IFREG | 0o664` for a DOS archive,
    /// `0o444` where the read-only bit is set — so this reads the external
    /// attributes off the central directory instead and answers only when the
    /// high sixteen bits carry something.
    ///
    /// The file-type bits are masked off; [`EntryKind`] is where those are
    /// answered, and SPEC 3 already limits a content file to a regular file entry.
    /// What comes back is the permission bits alone, `0o7777` at the widest.
    ///
    /// **This is for saying, not for applying.** SPEC 3 requires that an
    /// extracted content file get the permissions a newly created file would
    /// ordinarily receive, and forbids applying what the archive recorded: a
    /// conformant container may record setuid, and honouring it would put a
    /// setuid file on disk. [`Destination`](crate::Destination) is where the
    /// writing side of that lives, and it never consults this. What this is
    /// for is telling somebody what they are holding — that a content file was
    /// executable where it came from, and that the copy they are about to get
    /// will not be.
    ///
    /// ```no_run
    /// # fn main() -> slpc::Result<()> {
    /// let c = slpc::Container::open("build.sh.slpc")?;
    /// if c.content_mode()?.is_some_and(|m| m & 0o111 != 0) {
    ///     println!("the content file is an executable file");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Unsupported::Version`] where the container declares a version this
    /// build does not implement, since its content file was never located. Same
    /// refusal, and for the same reason, as [`Container::content_size`].
    pub fn content_mode(&self) -> Result<Option<u32>> {
        let i = self
            .content_index
            .ok_or_else(|| Unsupported::Version(self.version.clone()))?;
        // Matched on the raw name rather than by index. The two vectors are the
        // same directory, but the ZIP crate keys its own by name and collapses
        // duplicates, so the indices agree only in the absence of one — and
        // uniqueness having been established is exactly what a content file index
        // means, so the match is unambiguous here and would not be anywhere
        // that ran earlier.
        let raw = &self.entries[i].raw;
        let attributes = self
            .names
            .iter()
            .find(|n| n.bytes == *raw)
            .map_or(0, |n| n.external_attributes);
        let mode = attributes >> 16;
        Ok((mode != 0).then_some(mode & 0o7777))
    }

    /// Whether this build can decode the content file, and what stops it when it
    /// cannot.
    ///
    /// Read off the central directory entry collected when the container was
    /// opened, so this decompresses nothing, reads nothing further, and
    /// borrows shared. It is for a program that has to commit to extraction
    /// before performing it: a button offering to open the content file, a menu
    /// item, a plan stating what it is about to do. The alternative is to
    /// attempt the extraction and read the answer off the failure.
    ///
    /// The three refusals are [`Container::content`]'s own, in the order it
    /// meets them. A container declaring a version this build does not
    /// implement never had its content file located, so that answer comes first. An
    /// encrypted member is next, because a member can be encrypted and
    /// compressed at once and the archive is asked about encryption first. A
    /// compression method this build carries no decoder for is last.
    ///
    /// None of the three makes the container non-conformant. SPEC 2.5 puts
    /// compression and encryption outside the conformance question, so this is
    /// a capability query and not a verdict: [`validate`](crate::validate)
    /// answers that one, and it reports such a container conformant.
    ///
    /// **`Ok` is not a promise that extraction will succeed.** It says this
    /// build knows how to decode the member. The bytes can still be truncated,
    /// fail their checksum, or fail to read, and [`Container::content`] and the
    /// stream it returns report that if it happens.
    ///
    /// ```no_run
    /// # fn main() -> slpc::Result<()> {
    /// let c = slpc::Container::open("report.pdf.slpc")?;
    /// if let Err(why) = c.check_content_readable() {
    ///     println!("{} cannot be opened here: {why}", c.content_name());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn check_content_readable(&self) -> std::result::Result<(), Unsupported> {
        let i = self
            .content_index
            .ok_or_else(|| Unsupported::Version(self.version.clone()))?;
        self.entries[i].readable()
    }

    /// The content file, as a stream.
    ///
    /// Never buffered whole. A content file is a file of arbitrary size, and a
    /// library that handed back a `Vec<u8>` would be deciding for its caller
    /// that the file fits in memory.
    pub fn content(&mut self) -> Result<impl Read + '_> {
        let i = self
            .content_index
            .ok_or_else(|| Unsupported::Version(self.version.clone()))?;
        self.entries[i].readable()?;
        self.archive.by_index(i).map_err(Error::from_zip)
    }

    /// A member, found by name, as a stream.
    ///
    /// For additional members, whose meaning belongs to whatever wrote them: a
    /// profile's member under its own prefix, an attachment, a log. The name is
    /// matched against every central directory entry as SPEC 2.1 decodes and
    /// compares names, so a name two members share is refused rather than
    /// resolved to whichever comes first. Streamed and never buffered, for the
    /// reason [`Container::content`] is.
    ///
    /// # Errors
    ///
    /// [`MemberError::Missing`], [`MemberError::Ambiguous`], or
    /// [`MemberError::NotARegularFile`] where the name does not identify one
    /// regular file entry. [`Unsupported`] where the container declares a
    /// version this build does not implement, or the member is encrypted or
    /// compressed with a method this build lacks.
    pub fn member(&mut self, name: &str) -> Result<impl Read + '_> {
        if !self.version_is_recognised() {
            return Err(Unsupported::Version(self.version.clone()).into());
        }
        let i = match locate(&self.entries, &self.names, name) {
            Located::One(i) => i,
            Located::None => return Err(MemberError::Missing(name.to_owned()).into()),
            Located::Several(count) => {
                return Err(MemberError::Ambiguous {
                    name: name.to_owned(),
                    count,
                }
                .into())
            }
        };
        if self.entries[i].kind != EntryKind::Regular {
            return Err(MemberError::NotARegularFile {
                name: name.to_owned(),
                kind: self.entries[i].kind,
            }
            .into());
        }
        self.entries[i].readable()?;
        self.archive.by_index(i).map_err(Error::from_zip)
    }

    /// Every additional member's name, decoded as SPEC 2.1 says, in the
    /// order the central directory records them.
    ///
    /// The flyleaf and the content file are left out. A name two members
    /// share is listed once per member, so a caller can refuse it the way
    /// [`Container::member`] does. A directory entry is listed by its name,
    /// which ends in `/`. A name that does not decode is left out: it equals
    /// nothing a caller could ask for.
    #[must_use]
    pub fn member_names(&self) -> Vec<String> {
        self.names
            .iter()
            .filter_map(central::Recorded::decoded)
            .filter(|n| n != FLYLEAF_MEMBER && *n != self.content_file)
            .collect()
    }
}

/// The flyleaf document of a byte stream, asking no conformance question.
///
/// Reads the member SPEC 2.1 names and parses it, requiring of that member what
/// SPEC 2.2 requires: one of it, valid TOML, UTF-8. It looks for neither
/// required key and never locates a content file.
///
/// This exists because a container can be non-conformant somewhere else
/// entirely and still carry a flyleaf document worth reading: `content.file`
/// naming no member, naming several, or naming something SPEC 2.3 forbids all
/// leave a document that parsed cleanly, and [`Container::read`] returns an
/// error over the content file before a caller can reach it. A program showing a
/// person what is in a file wants to show them that document.
///
/// It is not a verdict and must not be used as one: a document coming back
/// says nothing about whether the container conforms. Ask
/// [`validate`](crate::validate) for that, which is the only function here that
/// answers the question SPEC 3 constrains.
pub fn flyleaf_of<R: Read + Seek>(reader: R) -> Result<DocumentMut> {
    flyleaf_of_with(reader, Limits::default())
}

/// The flyleaf document alone, under bounds of the caller's choosing.
///
/// [`flyleaf_of`] with [`Limits::default`]. It reaches the same member by the
/// same route and is exposed to the same thing, so a caller that bounds one
/// and not the other has bounded nothing.
pub fn flyleaf_of_with<R: Read + Seek>(mut reader: R, limits: Limits) -> Result<DocumentMut> {
    let names = central::names(&mut reader)?;
    let file_len = reader.seek(SeekFrom::End(0))?;
    reader.rewind()?;

    let mut archive = ZipArchive::new(reader).map_err(Error::from_zip)?;
    let entries = entries_of(&mut archive)?;
    let bounds = Bounds { limits, file_len };

    let i = match locate(&entries, &names, FLYLEAF_MEMBER) {
        Located::One(i) => i,
        Located::None => return Err(no_flyleaf(&mut archive, &entries, &names, bounds)),
        Located::Several(n) => return Err(Malformed::DuplicateFlyleafMember(n).into()),
    };

    let bytes = read_flyleaf_member(&mut archive, i, entries[i].size, bounds)?;
    flyleaf::document(&bytes)
}

fn no_flyleaf<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    entries: &[Entry],
    names: &[central::Recorded],
    bounds: Bounds,
) -> Error {
    let Located::One(i) = locate(entries, names, FLYLEAF_MEMBER_1_0) else {
        return Malformed::NoFlyleafMember.into();
    };
    let bytes = match read_flyleaf_member(archive, i, entries[i].size, bounds) {
        Ok(bytes) => bytes,
        Err(e) => return e,
    };
    let declares_1_0 = flyleaf::document(&bytes).is_ok_and(|doc| {
        flyleaf::lookup(&doc, VERSION_KEY).and_then(toml_edit::Item::as_str) == Some("1.0")
    });
    if declares_1_0 {
        Unsupported::Version("1.0".to_owned()).into()
    } else {
        Malformed::NoFlyleafMember.into()
    }
}

/// Decompress the flyleaf member, stopping at the bound SPEC 6 requires.
///
/// The recorded size is read first because it refuses the ordinary hostile case
/// without inflating a byte. It is not the guarantee, since the file's author
/// wrote it: the bound is applied to the bytes as they arrive. A member that
/// inflates past its recorded size is stopped by the ZIP crate first, as an
/// `InvalidData` read error, and the `take` is this library's own bound
/// whatever the crate checks.
///
/// `limit + 1` so that reaching the bound is a refusal rather than a silent
/// truncation: a document cut off at the limit would parse to something the
/// container does not say.
/// What reading the flyleaf member is held to: the caller's limits, and the
/// length of the file its bytes must lie within.
#[derive(Clone, Copy)]
struct Bounds {
    limits: Limits,
    file_len: u64,
}

fn read_flyleaf_member<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    index: usize,
    declared: u64,
    bounds: Bounds,
) -> Result<Vec<u8>> {
    let limit = bounds.limits.flyleaf_bytes;
    let unreadable = |why: &str| {
        Error::Unsupported(Unsupported::Archive(format!(
            "the flyleaf member cannot be read: {why}"
        )))
    };
    let too_large = || Unsupported::FlyleafTooLarge { limit, declared };
    if declared > limit {
        return Err(too_large().into());
    }

    let recorded = archive.by_index_data(index).map_err(Error::from_zip)?;
    if recorded.compression() == zip::CompressionMethod::Stored
        && recorded.compressed_size() != recorded.size()
    {
        return Err(unreadable("it is stored and records two different sizes"));
    }

    let mut bytes = Vec::new();
    let mut member = archive.by_index(index).map_err(|e| match e {
        zip::result::ZipError::InvalidArchive(why) => unreadable(&why),
        zip::result::ZipError::Io(e) => unreadable_flyleaf(e),
        other => Error::from_zip(other),
    })?;
    let ends = member
        .data_start()
        .and_then(|start| start.checked_add(member.compressed_size()));
    if ends.is_none_or(|end| end > bounds.file_len) {
        return Err(unreadable(
            "its local header or data runs past the end of the file",
        ));
    }
    let recorded_crc = member.crc32();
    if let Err(e) = member.by_ref().take(limit + 1).read_to_end(&mut bytes) {
        let whole = bytes.len() as u64 == declared && crc32fast::hash(&bytes) == recorded_crc;
        if !whole {
            return Err(unreadable_flyleaf(e));
        }
    }
    if bytes.len() as u64 > limit {
        return Err(too_large().into());
    }
    if bytes.len() as u64 != declared {
        return Err(unreadable("it inflates to a different size than the one recorded"));
    }
    Ok(bytes)
}

/// A read of the flyleaf member that failed on the member's own bytes is SPEC
/// 2.2's unreadable flyleaf, so the container is undetermined. The ZIP crate
/// and its decompressor report a bad checksum, a corrupt or short stream and an
/// unknown method as these four kinds; any other kind is the reader's failure
/// and stays one.
fn unreadable_flyleaf(e: std::io::Error) -> Error {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::InvalidData | K::InvalidInput | K::UnexpectedEof | K::Unsupported => Error::Unsupported(
            Unsupported::Archive(format!("the flyleaf member cannot be read: {e}")),
        ),
        _ => Error::Io(e),
    }
}

/// Find the member `content.file` names, and check it may be a content file.
pub(crate) fn locate_content(
    entries: &[Entry],
    names: &[central::Recorded],
    content_file: &str,
) -> Result<usize> {
    name::check_content_name(content_file)?;

    let i = match locate(entries, names, content_file) {
        Located::One(i) => i,
        Located::None => return Err(Malformed::NoContentMember(content_file.to_owned()).into()),
        Located::Several(count) => {
            return Err(Malformed::DuplicateContentMember {
                name: content_file.to_owned(),
                count,
            }
            .into())
        }
    };

    // SPEC 2.3 requires a regular file entry, so every other type an archive
    // can record is excluded rather than just symbolic links.
    if entries[i].kind != EntryKind::Regular {
        return Err(Error::Malformed(Malformed::ContentNotARegularFile {
            name: content_file.to_owned(),
            kind: entries[i].kind,
        }));
    }
    Ok(i)
}
