// What can go wrong, in the four families DESIGN.md 4.5 describes.
//
// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

use std::fmt;

/// Why `content.file` is not a name a content file may have.
///
/// Every variant is one bullet of SPEC 2.3. They are separate so a message can
/// say which rule was broken rather than restating the whole list.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NameError {
    /// The name is empty.
    Empty,
    /// The name is `.` or `..`.
    Relative,
    /// The name contains a path separator.
    Separator(char),
    /// The name contains a colon, which some platforms read as rooting a path.
    Colon,
    /// The name contains a character in U+0000 to U+001F, or U+007F.
    ControlCharacter(char),
    /// The name is the flyleaf member's.
    ReservedForFlyleaf,
    /// The name is not UTF-8, so no TOML string can hold it.
    NotUtf8,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("content.file is empty (SPEC 2.3)"),
            Self::Relative => f.write_str("content.file is `.` or `..` (SPEC 2.3)"),
            Self::Separator(c) => write!(f, "content.file contains {c:?}, so it is a path rather than a filename (SPEC 2.3)"),
            Self::Colon => f.write_str("content.file contains ':', which is read as rooting a path on some platforms (SPEC 2.3)"),
            Self::ControlCharacter(c) => write!(f, "content.file contains U+{:04X}, a control character (SPEC 2.3)", *c as u32),
            Self::ReservedForFlyleaf => write!(f, "content.file is {:?}, which names the flyleaf member (SPEC 2.3)", crate::FLYLEAF_MEMBER),
            Self::NotUtf8 => f.write_str("the name is not UTF-8, and content.file is a TOML string (SPEC 2.2)"),
        }
    }
}

/// Why a name is not one an additional member may be written under (SPEC 3).
///
/// Each variant is one clause of the rule SPEC 3 sets for writing a member
/// other than the content file and the flyleaf.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemberNameError {
    /// A segment between `/` separators is empty, including a leading or
    /// trailing `/`.
    EmptySegment,
    /// A segment is `.` or `..`.
    RelativeSegment,
    /// The name contains `\`.
    Backslash,
    /// The name contains a colon, which some platforms read as rooting a path.
    Colon,
    /// The name contains a character in U+0000 to U+001F, or U+007F.
    ControlCharacter(char),
    /// The name is flagged UTF-8 and its bytes are not, so it has no decoding
    /// under SPEC 2.1.
    Undecodable,
}

impl fmt::Display for MemberNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySegment => {
                f.write_str("it has an empty segment between separators (SPEC 3)")
            }
            Self::RelativeSegment => f.write_str("it has a segment that is `.` or `..` (SPEC 3)"),
            Self::Backslash => f.write_str("it contains '\\' (SPEC 3)"),
            Self::Colon => f.write_str(
                "it contains ':', which is read as rooting a path on some platforms (SPEC 3)",
            ),
            Self::ControlCharacter(c) => write!(
                f,
                "it contains U+{:04X}, a control character (SPEC 3)",
                *c as u32
            ),
            Self::Undecodable => {
                f.write_str("it is flagged UTF-8 and is not, so it has no decoding (SPEC 2.1)")
            }
        }
    }
}

/// Why a request naming an additional member cannot be carried out.
///
/// The container itself is not at fault: SPEC 2.1 allows additional members
/// under any names, duplicates included. What fails is the request.
#[derive(Debug)]
#[non_exhaustive]
pub enum MemberError {
    /// No member carries the name.
    Missing(String),
    /// More than one member carries the name, so which one was meant would
    /// depend on the order they sit in (SPEC 3).
    Ambiguous {
        /// The name they share.
        name: String,
        /// How many members carry it.
        count: usize,
    },
    /// The member is not a regular file entry.
    NotARegularFile {
        /// The member asked for.
        name: String,
        /// What the archive says the entry is.
        kind: EntryKind,
    },
    /// The name is the flyleaf member's or the content file's, which are
    /// written through [`Repack::flyleaf`](crate::Repack::flyleaf) and
    /// [`Repack::content`](crate::Repack::content).
    Reserved(String),
    /// The name is not one a member may be written under.
    Name {
        /// The name asked for.
        name: String,
        /// Which rule it breaks.
        cause: MemberNameError,
    },
    /// One request sets or removes the same member twice.
    RequestedTwice(String),
    /// Extraction would write a file at a path another member needs to be a
    /// directory (SPEC 3).
    DirectoryClash {
        /// The member that would be written as a file.
        file: String,
        /// The member whose name passes through it.
        under: String,
    },
}

impl fmt::Display for MemberError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(n) => write!(f, "the container has no member named {n:?}"),
            Self::Ambiguous { name, count } => write!(
                f,
                "{count} members are named {name:?}, so which one is meant cannot be told (SPEC 3)"
            ),
            Self::NotARegularFile { name, kind } => {
                write!(f, "the member {name:?} is {kind} rather than a regular file entry")
            }
            Self::Reserved(n) => write!(
                f,
                "{n:?} is the flyleaf or the content file, which are not written as additional members"
            ),
            Self::Name { name, cause } => {
                write!(f, "{name:?} cannot be a member's name: {cause}")
            }
            Self::RequestedTwice(n) => write!(f, "the member {n:?} is named twice in one request"),
            Self::DirectoryClash { file, under } => write!(
                f,
                "{file:?} would be written as a file, and {under:?} needs it to be a directory (SPEC 3)"
            ),
        }
    }
}

/// Why a byte stream is not a conformant container, or why the container asked
/// for could not be written.
///
/// Each variant names the rule it breaks. A caller that wants to explain itself
/// can print the variant and cite the clause it carries.
///
/// The write-side variants sit here rather than in a family of their own
/// because they say the same thing from the other direction: the container that
/// would come out is not one this library would accept back.
#[derive(Debug)]
#[non_exhaustive]
pub enum Malformed {
    /// Not a ZIP archive, or one whose central directory will not parse.
    NotAnArchive(String),
    /// No member named `slipcase.flyleaf.toml` (SPEC 2.1).
    NoFlyleafMember,
    /// The flyleaf member is not UTF-8 (SPEC 2.2).
    FlyleafNotUtf8,
    /// The flyleaf member is not a valid TOML document (SPEC 2.2).
    FlyleafNotToml(String),
    /// A required key is absent (SPEC 2.2).
    MissingKey(&'static str),
    /// A required key is present but is not a string (SPEC 2.2).
    KeyNotAString(&'static str),
    /// `content.file` is not a name a content file may have (SPEC 2.3).
    ContentName(NameError),
    /// `content.file` names no member of the archive (SPEC 2.1).
    NoContentMember(String),
    /// The content member is not a regular file entry (SPEC 2.3).
    ///
    /// Directory entries, symbolic links, and every other entry type a ZIP
    /// implementation can record are excluded. An entry carrying no type
    /// information at all is taken to be a regular file, since there is nothing
    /// to say otherwise and ordinary archives are full of them.
    ContentNotARegularFile {
        /// The member named by `content.file`.
        name: String,
        /// What the archive says the entry is.
        kind: EntryKind,
    },
    /// More than one member is named `slipcase.flyleaf.toml` (SPEC 2.1).
    DuplicateFlyleafMember(usize),
    /// More than one member's name equals `content.file` (SPEC 2.1).
    ///
    /// Which one is the content file would depend on the order members sit in, and
    /// SPEC 3 forbids depending on that.
    DuplicateContentMember {
        /// The name they share.
        name: String,
        /// How many members carry it.
        count: usize,
    },
    /// The archive already holds a member under the name a content file is being
    /// written as (SPEC 2.1).
    ///
    /// Reached only by repacking, where the content file arrives with a name and the
    /// container already has one. Writing it anyway would leave two members
    /// carrying that name, and which of them was the content file would depend on
    /// the order they sit in.
    ContentNameTaken(String),
    /// A file on disk is called something `content.file` cannot express (SPEC 2.3).
    ///
    /// The content file is rejected rather than renamed. A container that cannot
    /// name its own content file is worse than a refusal to write one.
    ContentPathName {
        /// The path that was handed in.
        path: std::path::PathBuf,
        /// Which rule its filename breaks.
        cause: NameError,
    },
    /// A flyleaf handed in contradicts what is being written (SPEC 2.2).
    ///
    /// The library sets both required keys itself, so a caller that also sets
    /// one has said two things. Which of them was meant is not recoverable, and
    /// overwriting silently would pick one without saying so.
    Disagrees {
        /// The key both sides set.
        key: &'static str,
        /// What the flyleaf handed in says.
        found: String,
        /// What is actually being written.
        writing: String,
    },
    /// `content` is present in the flyleaf and is not a table (SPEC 2.2).
    ContentNotATable,
}

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnArchive(why) => write!(f, "not a readable ZIP archive: {why}"),
            Self::NoFlyleafMember => {
                write!(f, "no member named {:?} (SPEC 2.1)", crate::FLYLEAF_MEMBER)
            }
            Self::FlyleafNotUtf8 => {
                write!(f, "{:?} is not UTF-8 (SPEC 2.2)", crate::FLYLEAF_MEMBER)
            }
            Self::FlyleafNotToml(why) => write!(
                f,
                "{:?} is not a valid TOML document (SPEC 2.2): {why}",
                crate::FLYLEAF_MEMBER
            ),
            Self::MissingKey(k) => write!(f, "the flyleaf has no `{k}` key (SPEC 2.2)"),
            Self::KeyNotAString(k) => write!(f, "the flyleaf's `{k}` is not a string (SPEC 2.2)"),
            Self::ContentName(e) => e.fmt(f),
            Self::NoContentMember(n) => write!(
                f,
                "content.file names {n:?}, which the archive does not contain (SPEC 2.1)"
            ),
            Self::ContentNotARegularFile { name, kind } => write!(
                f,
                "the content member {name:?} is {kind} rather than a regular file entry (SPEC 2.3)"
            ),
            Self::DuplicateFlyleafMember(n) => write!(
                f,
                "{n} members are named {:?}; a container has exactly one (SPEC 2.1)",
                crate::FLYLEAF_MEMBER
            ),
            Self::DuplicateContentMember { name, count } => write!(
                f,
                "{count} members are named {name:?}; a container has exactly one content file (SPEC 2.1)"
            ),
            Self::ContentNameTaken(n) => write!(
                f,
                "the container already has a member named {n:?}, so writing the content file under that name would leave it with two (SPEC 2.1)"
            ),
            Self::ContentPathName { path, cause } => write!(
                f,
                "{} cannot be packed under its own name: {cause}",
                path.display()
            ),
            Self::Disagrees { key, found, writing } => write!(
                f,
                "the flyleaf sets `{key}` to {found:?}, but this container is being written with {writing:?} (SPEC 2.2)"
            ),
            Self::ContentNotATable => f.write_str("the flyleaf's `content` is not a table (SPEC 2.2)"),
        }
    }
}

/// The container may well be conformant, and this build cannot handle it.
///
/// SPEC 2.5 forbids rejecting a container for any of these, so they are kept
/// apart from [`Malformed`]. Reporting one as the other would have this
/// implementation calling conformant containers broken.
#[derive(Debug)]
#[non_exhaustive]
pub enum Unsupported {
    /// A `slipcase_version` this build does not implement (SPEC 3).
    Version(String),
    /// A compression method this build was not compiled with (SPEC 2.5).
    Compression(u16),
    /// An encrypted member (SPEC 2.5).
    Encrypted,
    /// Something the ZIP crate declined to read and did not name further.
    Archive(String),
    /// The flyleaf member is larger than this reader's bound (SPEC 6).
    ///
    /// Undetermined and never non-conformant: the bound belongs to the reader,
    /// so two readers holding different ones must not disagree about whether
    /// the same file conforms. Raise it with [`Limits`](crate::Limits).
    FlyleafTooLarge {
        /// The bound that was exceeded, in bytes.
        limit: u64,
        /// What the central directory recorded for the member.
        ///
        /// A hint and not a fact. Nothing checks it against what the member
        /// inflates to, so it is under `limit` whenever the directory
        /// understated the member and the bound caught it on the way past.
        declared: u64,
    },
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version(v) => write!(
                f,
                "slipcase_version {v:?} is not one this build implements (SPEC 3)"
            ),
            Self::Compression(m) => write!(
                f,
                "compression method {m} is not compiled into this build (SPEC 2.5)"
            ),
            Self::Encrypted => f.write_str("the member is encrypted (SPEC 2.5)"),
            Self::Archive(why) => write!(f, "this build cannot read the archive: {why}"),
            // Two sentences for two situations, because a reader deciding
            // whether to raise the bound is helped by knowing which it met.
            Self::FlyleafTooLarge { limit, declared } if declared > limit => write!(
                f,
                "the flyleaf member declares {declared} bytes, over this reader's limit of {limit} (SPEC 6)"
            ),
            Self::FlyleafTooLarge { limit, declared } => write!(
                f,
                "the flyleaf member declares {declared} bytes and read past this reader's limit of {limit} (SPEC 6)"
            ),
        }
    }
}

/// Anything the library can fail with.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The bytes could not be read or written.
    Io(std::io::Error),
    /// This is not a conformant container.
    Malformed(Malformed),
    /// This is or may be a conformant container, and this build cannot handle it.
    Unsupported(Unsupported),
    /// A request naming an additional member cannot be carried out.
    Member(MemberError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "i/o error: {e}"),
            Self::Malformed(e) => e.fmt(f),
            Self::Unsupported(e) => e.fmt(f),
            Self::Member(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Malformed(_) | Self::Unsupported(_) | Self::Member(_) => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<Malformed> for Error {
    fn from(e: Malformed) -> Self {
        Self::Malformed(e)
    }
}

impl From<NameError> for Error {
    fn from(e: NameError) -> Self {
        Self::Malformed(Malformed::ContentName(e))
    }
}

impl From<MemberError> for Error {
    fn from(e: MemberError) -> Self {
        Self::Member(e)
    }
}

impl From<Unsupported> for Error {
    fn from(e: Unsupported) -> Self {
        Self::Unsupported(e)
    }
}

impl Error {
    /// Sort the ZIP crate's one error type into the families of DESIGN.md 4.5.
    ///
    /// The split that matters is `UnsupportedArchive`, which covers both an
    /// encrypted member and whatever else the crate declines to read. Both are
    /// [`Unsupported`], because SPEC 2.5 forbids calling either non-conformant.
    pub(crate) fn from_zip(e: zip::result::ZipError) -> Self {
        use zip::result::ZipError as Z;
        match e {
            Z::Io(e) => Self::Io(e),
            Z::InvalidArchive(why) => Self::Malformed(Malformed::NotAnArchive(why.to_string())),
            Z::UnsupportedArchive(why) if why == Z::PASSWORD_REQUIRED => {
                Self::Unsupported(Unsupported::Encrypted)
            }
            Z::UnsupportedArchive(why) => Self::Unsupported(Unsupported::Archive(why.to_string())),
            Z::CompressionMethodNotSupported(m) => Self::Unsupported(Unsupported::Compression(m)),
            Z::InvalidPassword => Self::Unsupported(Unsupported::Encrypted),
            // Reached only by asking for a member index the archive does not have,
            // which this crate never does.
            Z::FileNotFound => Self::Malformed(Malformed::NotAnArchive(
                "a member named in the central directory is not there".into(),
            )),
            other => Self::Malformed(Malformed::NotAnArchive(other.to_string())),
        }
    }
}

/// The library's result type.
pub type Result<T> = std::result::Result<T, Error>;

/// What kind of entry an archive says a member is.
///
/// Taken from the file-type bits of the member's external attributes, which is
/// the only place a ZIP archive records this. An archive written on a system
/// with no such notion carries no bits, and [`EntryKind::Regular`] is the
/// answer for want of any other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntryKind {
    /// An ordinary file, or an entry that does not say.
    Regular,
    /// A directory.
    Directory,
    /// A symbolic link.
    Symlink,
    /// Something else the file-type bits name: a FIFO, a socket, a device.
    Other(u32),
}

impl EntryKind {
    /// The entry type SPEC 2.3 reads from the central directory: a Unix host's
    /// nonzero mode decides it, and otherwise the MS-DOS directory attribute.
    pub(crate) fn from_attributes(unix_host: bool, external: u32) -> Self {
        let mode = external >> 16;
        if unix_host && mode != 0 {
            Self::from_mode(Some(mode))
        } else if external & 0x10 != 0 {
            Self::Directory
        } else {
            Self::Regular
        }
    }

    /// Read the file-type bits of a unix mode.
    pub(crate) fn from_mode(mode: Option<u32>) -> Self {
        // The mask and values are POSIX's S_IFMT and friends. They are written
        // out rather than taken from libc because this crate has no C
        // dependency and these five numbers have not moved since the 1970s.
        const FMT: u32 = 0o170_000;
        match mode.map(|m| m & FMT) {
            None | Some(0 | 0o100_000) => Self::Regular,
            Some(0o040_000) => Self::Directory,
            Some(0o120_000) => Self::Symlink,
            Some(other) => Self::Other(other >> 12),
        }
    }
}

impl fmt::Display for EntryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Regular => f.write_str("a regular file"),
            Self::Directory => f.write_str("a directory entry"),
            Self::Symlink => f.write_str("a symbolic link entry"),
            Self::Other(t) => write!(f, "an entry of type {t:#o}"),
        }
    }
}
