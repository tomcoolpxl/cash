//! An archive opened for `l`, `t`, `x` and `e`: its facts and items as 7-Zip lists them,
//! and each item's data, whatever the format.

use std::fmt::Write as _;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use cash_archive::sevenz::{self, ArchiveReader, Block, Password, Problem};

use super::volume::{Location, Source};

/// The formats 7z knows, by 7-Zip's names for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    SevenZ,
    Zip,
    Tar,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
    Lzma,
    /// RAR 1.5 to 4.
    Rar,
    /// RAR 5 and 7.
    Rar5,
}

impl Kind {
    /// `-t`'s name, case aside.
    pub(super) fn by_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "7z" => Self::SevenZ,
            "zip" => Self::Zip,
            "tar" => Self::Tar,
            "gzip" | "gz" => Self::Gzip,
            "bzip2" | "bz2" => Self::Bzip2,
            "xz" => Self::Xz,
            "zstd" | "zst" => Self::Zstd,
            "lzma" => Self::Lzma,
            "rar" => Self::Rar,
            "rar5" => Self::Rar5,
            _ => return None,
        })
    }

    /// 7-Zip's name for the format, as `Type =` shows it.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::SevenZ => "7z",
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::Gzip => "gzip",
            Self::Bzip2 => "bzip2",
            Self::Xz => "xz",
            Self::Zstd => "zstd",
            Self::Lzma => "lzma",
            Self::Rar => "Rar",
            Self::Rar5 => "Rar5",
        }
    }

    /// The extension an archive of the format is named with (`GetMainExt`).
    pub(super) const fn main_ext(self) -> &'static str {
        match self {
            Self::SevenZ => "7z",
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::Gzip => "gz",
            Self::Bzip2 => "bz2",
            Self::Xz => "xz",
            Self::Zstd => "zst",
            Self::Lzma => "lzma",
            Self::Rar | Self::Rar5 => "rar",
        }
    }

    /// Whether 7-Zip writes the format (`UpdateEnabled`).
    pub(super) const fn writable(self) -> bool {
        !matches!(self, Self::Zstd | Self::Lzma | Self::Rar | Self::Rar5)
    }

    /// The format a name's suffix suggests.
    pub(super) fn by_extension(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
        Some(match ext.as_str() {
            "7z" => Self::SevenZ,
            "zip" | "z01" | "zipx" | "jar" => Self::Zip,
            "tar" | "ova" => Self::Tar,
            "gz" | "gzip" | "tgz" | "tpz" => Self::Gzip,
            "bz2" | "bzip2" | "tbz2" | "tbz" => Self::Bzip2,
            "xz" | "txz" => Self::Xz,
            "zst" | "tzst" => Self::Zstd,
            "lzma" => Self::Lzma,
            // `.rar` and `.r00` are both RAR handlers', so they name neither; a later
            // volume's `.r01` to `.r99` names RAR 1.5 to 4's.
            e if e != "r00"
                && e.strip_prefix('r')
                    .is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_digit())) =>
            {
                Self::Rar
            }
            _ => return None,
        })
    }

    /// The format an update finds by the name's suffix (`InitFormatIndex`): as
    /// `by_extension`, and `.rar` and `.r00`, which both RAR handlers claim, are RAR's.
    pub(super) fn for_update(path: &Path) -> Option<Self> {
        Self::by_extension(path).or_else(|| {
            let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
            matches!(ext.as_str(), "rar" | "r00").then_some(Self::Rar)
        })
    }

    /// Whether a name's suffix names this format: RAR's two handlers share `.rar`.
    pub(super) fn named_by(self, by_name: Self) -> bool {
        self == by_name
            || matches!(
                (self, by_name),
                (Self::Rar | Self::Rar5, Self::Rar | Self::Rar5)
            )
    }

    /// The format the first bytes say, of those with a signature.
    fn sniff(head: &[u8]) -> Option<Self> {
        if head.starts_with(&[b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C]) {
            return Some(Self::SevenZ);
        }
        if head.starts_with(b"Rar!\x1a\x07\x01\x00") {
            return Some(Self::Rar5);
        }
        if head.starts_with(b"Rar!\x1a\x07\x00") {
            return Some(Self::Rar);
        }
        if head.get(257..262) == Some(b"ustar") {
            return Some(Self::Tar);
        }
        if head.starts_with(b"PK\x03\x04")
            || head.starts_with(b"PK\x05\x06")
            || head.starts_with(b"PK\x07\x08")
        {
            return Some(Self::Zip);
        }
        [Self::Gzip, Self::Bzip2, Self::Xz, Self::Zstd]
            .into_iter()
            .find(|&kind| super::streams::signature(kind, head))
    }

    /// Whether the format is one cash's 7z opens.
    const fn readable(self) -> bool {
        matches!(
            self,
            Self::SevenZ
                | Self::Zip
                | Self::Tar
                | Self::Gzip
                | Self::Bzip2
                | Self::Xz
                | Self::Zstd
                | Self::Lzma
                | Self::Rar
                | Self::Rar5
        )
    }
}

/// One property of an item in a technical listing (`-slt`), in 7-Zip's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Prop {
    Path,
    Size,
    PackedSize,
    Modified,
    Anti,
    Created,
    Accessed,
    Attributes,
    Crc,
    Encrypted,
    Method,
    Block,
    HostOs,
    Directory,
    Mode,
    User,
    Group,
    UserId,
    GroupId,
    SymLink,
    HardLink,
    Characteristics,
    Comment,
    Commented,
    AltStream,
    Solid,
    SplitBefore,
    SplitAfter,
    CopyLink,
    Checksum,
    NtSecurity,
    DeviceMajor,
    DeviceMinor,
    Version,
    VolumeIndex,
    Offset,
}

impl Prop {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Path => "Path",
            Self::Size => "Size",
            Self::PackedSize => "Packed Size",
            Self::Modified => "Modified",
            Self::Anti => "Anti",
            Self::Created => "Created",
            Self::Accessed => "Accessed",
            Self::Attributes => "Attributes",
            Self::Crc => "CRC",
            Self::Encrypted => "Encrypted",
            Self::Method => "Method",
            Self::Block => "Block",
            Self::HostOs => "Host OS",
            Self::Directory => "Directory",
            Self::Mode => "Mode",
            Self::User => "User",
            Self::Group => "Group",
            Self::UserId => "User ID",
            Self::GroupId => "Group ID",
            Self::SymLink => "Symbolic Link",
            Self::HardLink => "Hard Link",
            Self::Characteristics => "Characteristics",
            Self::Comment => "Comment",
            Self::Commented => "Commented",
            Self::AltStream => "Alternate Stream",
            Self::Solid => "Solid",
            Self::SplitBefore => "Split Before",
            Self::SplitAfter => "Split After",
            Self::CopyLink => "Copy Link",
            Self::Checksum => "Checksum",
            Self::NtSecurity => "NT Security",
            Self::DeviceMajor => "Device Major",
            Self::DeviceMinor => "Device Minor",
            Self::Version => "Version",
            Self::VolumeIndex => "Volume Index",
            Self::Offset => "Offset",
        }
    }
}

/// How finely an item's modified time was kept (`k_PropVar_TimePrec_*`), which `u`
/// compares the disk's time at: to the 100 ns unless the format says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TimePrec {
    #[default]
    Exact,
    /// Seconds since 1970 (tar, gzip, zip's UT field).
    Unix,
    /// MS-DOS's local time in two seconds (zip).
    Dos,
    /// Digits of a second (a pax time).
    Digits(u32),
}

/// An item as 7-Zip lists it.
#[derive(Clone, Debug, Default)]
pub(super) struct Item {
    /// The path, `/` between its parts.
    pub(super) path: String,
    pub(super) is_dir: bool,
    pub(super) size: Option<u64>,
    pub(super) packed: Option<u64>,
    /// Times as FILETIME ticks.
    pub(super) modified: Option<u64>,
    pub(super) created: Option<u64>,
    pub(super) accessed: Option<u64>,
    pub(super) anti: bool,
    pub(super) attrib: Option<u32>,
    pub(super) crc: Option<u32>,
    pub(super) encrypted: bool,
    pub(super) method: Option<String>,
    pub(super) block: Option<u64>,
    /// The digits of a second a technical listing gives the modified, created and
    /// accessed times: 7 for FILETIME, 0 for Unix times, a pax time's own.
    pub(super) time_digits: [usize; 3],
    /// The nanoseconds past each time's ticks, for 8 and 9 digits.
    pub(super) time_extra: [u8; 3],
    /// How finely the modified time was kept.
    pub(super) mtime_prec: TimePrec,
    pub(super) host_os: Option<String>,
    /// The format's other properties, by name.
    pub(super) extra: Vec<(Prop, String)>,
    /// What a link names (`kpidSymLink`, `kpidHardLink`): a tar's.
    pub(super) link: Option<Link>,
    /// An NTFS alternate stream (`kpidIsAltStream`), its path the file's, `:` and the
    /// stream's name: listed with `-sns` only, extracted into the file's stream unless
    /// `-sns-`, and counted apart.
    pub(super) alt_stream: bool,
}

impl Item {
    /// An alternate stream's file and stream names: the path split at the last part's
    /// first `:`.
    pub(super) fn stream_parts(&self) -> Option<(String, &str)> {
        if !self.alt_stream {
            return None;
        }
        let (directory, name) = match self.path.rsplit_once('/') {
            Some((directory, name)) => (Some(directory), name),
            None => (None, self.path.as_str()),
        };
        let (file, stream) = name.split_once(':')?;
        Some((
            directory.map_or_else(|| file.to_owned(), |f| format!("{f}/{file}")),
            stream,
        ))
    }
}

/// A link an item is, and the path it names as the archive keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Link {
    /// A hard link, its path from the archive's root; else a symbolic link.
    pub(super) hard: bool,
    /// A symbolic link whose path is from its own directory (a tar's, a Unix one, a
    /// Windows one so flagged); else from the output directory.
    pub(super) relative: bool,
    /// A junction rather than a symbolic link (Windows reparse data).
    pub(super) junction: bool,
    pub(super) path: String,
}

impl Link {
    /// A link kept in an item's data (`is_SymLink_in_Data`): a Unix symbolic link's
    /// path, or Windows reparse data; `None` for data that is neither.
    pub(super) fn of_data(data: &[u8], unix: bool) -> Option<Self> {
        if unix {
            return (!data.is_empty()).then(|| Self {
                hard: false,
                relative: true,
                junction: false,
                path: String::from_utf8_lossy(data).into_owned(),
            });
        }
        let target = cash_win32::reparse::target(data)?;
        Some(Self {
            hard: false,
            relative: target.relative,
            junction: target.junction,
            path: target.path,
        })
    }
}

/// Why an archive did not open, in 7-Zip's kinds.
#[derive(Debug)]
pub(super) enum OpenFailure {
    /// It is not an archive of any format tried: the format its name or `-t` named, if
    /// one did, with the flags that say why ("Is not archive", "Unexpected end of
    /// archive", "Headers Error").
    NotArchive {
        tried: Option<Kind>,
        flags: Vec<&'static str>,
        /// The archive was inside a split one's volumes, and is named by the first
        /// volume's name less `.001`.
        in_split: bool,
    },
    /// Its header is encrypted and the password given or typed is not the one.
    WrongPassword,
    /// Its header is encrypted and no password was given: one is to be asked for.
    PasswordNeeded,
    /// Standard input as an archive of a format 7-Zip cannot read in one pass, or of
    /// no format named (`E_NOTIMPL`).
    NotImplemented,
    Io(io::Error),
}

/// Standard input spooled to a file for `-si`, removed when done with.
pub(super) struct Spool(pub(super) PathBuf);

impl Drop for Spool {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Opens standard input's archive (`-si`) as 7-Zip opens a stream it reads once
/// (`IArchiveOpenSeq`): as the format `-t` names only, tar or a stream format; what one
/// pass cannot know before the data is left out (the archive's size, a stream's sizes
/// and method), and names made from the archive's are made from `-si`'s.
pub(super) fn open_stdin(
    path: &Path,
    forced: Option<Kind>,
    name: &str,
    zone: &cash_core::timefmt::Zone,
) -> Result<Opened, OpenFailure> {
    let kind = forced
        .filter(|k| {
            matches!(
                k,
                Kind::Tar | Kind::Gzip | Kind::Bzip2 | Kind::Xz | Kind::Zstd | Kind::Lzma
            )
        })
        .ok_or(OpenFailure::NotImplemented)?;
    let mut opened = open(path, Some(kind), None, zone)?;
    opened.physical_size = None;
    opened.tail = 0;
    let spool_name = path
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    let made = super::streams::default_name(&spool_name, kind);
    for item in &mut opened.items {
        if item.path == made {
            item.path = super::streams::default_name(name, kind);
        }
    }
    let blank_sizes = |items: &mut Vec<Item>| {
        for item in items {
            item.size = None;
            item.packed = None;
        }
    };
    match kind {
        Kind::Tar => {
            opened.seq_headers = opened
                .props
                .iter()
                .find(|(n, _)| *n == "Headers Size")
                .and_then(|(_, v)| v.parse().ok());
            opened.props.retain(|(n, _)| *n != "Headers Size");
            for (n, v) in &mut opened.props {
                if *n == "Characteristics" {
                    "ASCII".clone_into(v);
                }
            }
        }
        Kind::Gzip => {
            blank_sizes(&mut opened.items);
            for item in &mut opened.items {
                item.crc = None;
            }
        }
        Kind::Xz | Kind::Lzma => {
            opened.props.clear();
            blank_sizes(&mut opened.items);
            for item in &mut opened.items {
                item.method = None;
            }
            let reports =
                kind == Kind::Xz && super::streams::xz_sizes_in_headers(&Location::single(path));
            if let Backend::Stream(stream) = &mut opened.backend {
                stream.reports_size = reports;
            }
        }
        Kind::Zstd => {
            blank_sizes(&mut opened.items);
            for (n, v) in &mut opened.props {
                if *n == "Method" {
                    "header-open-only: data-frames:0".clone_into(v);
                }
            }
        }
        _ => blank_sizes(&mut opened.items),
    }
    Ok(opened)
}

/// An archive, open.
pub(super) struct Opened {
    pub(super) kind: Kind,
    /// The archive's size, when its format knows it on opening.
    pub(super) physical_size: Option<u64>,
    /// The format its name says, when it opened as another (7-Zip's
    /// `ErrorFormatIndex`).
    pub(super) type_warning: Option<&'static str>,
    /// Where the archive starts in its file, after an SFX module (`kpidOffset`).
    pub(super) offset: u64,
    /// What `Print_OpenArchive_Props` shows after the physical size.
    pub(super) props: Vec<(&'static str, String)>,
    /// The properties a technical listing shows for each item.
    pub(super) item_props: Vec<Prop>,
    pub(super) items: Vec<Item>,
    /// Bytes after the archive's end.
    pub(super) tail: u64,
    /// What went wrong reading it, though it opened ("Unexpected end of archive").
    pub(super) error_flags: Vec<&'static str>,
    /// What looked wrong ("Headers Error").
    pub(super) warning_flags: Vec<&'static str>,
    /// `kpidError`: what went wrong, in words (a RAR set's missing volume).
    pub(super) error_message: Option<String>,
    /// The volumes of a RAR set read with it, the one named first among them.
    pub(super) volumes: Option<Split>,
    /// A tar read in one pass from standard input: its headers' bytes, which 7-Zip
    /// counts as what it read when it copies the data it extracts uncounted.
    pub(super) seq_headers: Option<u64>,
    /// The split archive whose volumes hold this one.
    pub(super) split: Option<Split>,
    backend: Backend,
}

/// A split archive (`SplitHandler.cpp`): its volumes, the first one's size and the sum.
#[derive(Clone, Debug)]
pub(super) struct Split {
    pub(super) parts: Vec<PathBuf>,
    pub(super) first_size: u64,
    pub(super) total: u64,
}

/// What reads an open archive's data.
enum Backend {
    SevenZ(Box<ArchiveReader<Source>>),
    Stream(super::streams::Stream),
    Tar(super::tar7::Tar),
    Zip(Box<super::zip7::Zip>),
    Rar(Box<super::rar7::Rar>),
}

/// An item's data as extraction reads it: read it, then `finish` says whether all of
/// it was there and right.
pub(super) trait Data: Read {
    /// Reads what is left, and says what was wrong with the data, if anything.
    fn finish(&mut self) -> Result<(), Problem>;
    /// Whether the item's data is encrypted, which 7-Zip names in its errors.
    fn encrypted(&self) -> bool;
    /// The size the format reports once the data is decoded, when it knew none before.
    fn unpacked(&self) -> Option<u64> {
        None
    }
}

impl Data for sevenz::EntryReader<'_> {
    fn finish(&mut self) -> Result<(), Problem> {
        sevenz::EntryReader::finish(self)
    }

    fn encrypted(&self) -> bool {
        self.is_encrypted()
    }
}

/// Opens `path` as `forced`, or as its first bytes say; a format its name suggests is
/// the one an error names.
pub(super) fn open(
    path: &Path,
    forced: Option<Kind>,
    password: Option<&str>,
    zone: &cash_core::timefmt::Zone,
) -> Result<Opened, OpenFailure> {
    // A first volume, NAME.001, opens through the split handler: the archive NAME, its
    // volumes read as one.
    if forced.is_none()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("001"))
    {
        let location = Location::volumes(path);
        let sizes = location.sizes();
        let inner = path.with_extension("");
        let mut opened =
            open_at(&location, &inner, None, password, zone).map_err(|failure| match failure {
                OpenFailure::NotArchive { tried, flags, .. } => OpenFailure::NotArchive {
                    tried,
                    flags,
                    in_split: true,
                },
                other => other,
            })?;
        opened.split = Some(Split {
            parts: location.parts().to_vec(),
            first_size: sizes.first().copied().unwrap_or(0),
            total: sizes.iter().sum(),
        });
        return Ok(opened);
    }
    open_at(&Location::single(path), path, forced, password, zone)
}

/// Opens the archive at `location`, named `name` (whose extension names its format).
#[expect(
    clippy::too_many_lines,
    reason = "each format's opening, in 7-Zip's order"
)]
fn open_at(
    location: &Location,
    path: &Path,
    forced: Option<Kind>,
    password: Option<&str>,
    zone: &cash_core::timefmt::Zone,
) -> Result<Opened, OpenFailure> {
    let mut file = location.open().map_err(OpenFailure::Io)?;
    let mut head = [0u8; 1100];
    let read = read_up_to(&mut file, &mut head).map_err(OpenFailure::Io)?;
    file.seek(SeekFrom::Start(0)).map_err(OpenFailure::Io)?;
    let head = &head[..read];
    let sniffed = Kind::sniff(head).filter(|k| k.readable());
    let not_archive = |tried: Option<Kind>| OpenFailure::NotArchive {
        tried,
        flags: if tried.is_some() {
            vec!["Is not archive"]
        } else {
            Vec::new()
        },
        in_split: false,
    };
    // The format -t names; else the one the name's extension names, then the one the
    // first bytes say, then lzma, which has no signature (7-Zip's `CArc::OpenStream`).
    let by_name = Kind::by_extension(path);
    // Nothing that opens at the start (a tar whose first checksum is wrong does not): a
    // RAR 5 archive after other bytes, as after an SFX's module, unless the name says
    // RAR, whose handlers looked at the start only.
    // A name RAR's handlers claim is tried as RAR only: nor tar, nor lzma, nor further on.
    let named_rar = Kind::for_update(path) == Some(Kind::Rar);
    let tar = super::tar7::looks_like_tar(head) && !named_rar;
    let embedded = if forced.is_none()
        && sniffed.is_none()
        && !(tar && super::tar7::header_sum_ok(head))
        && !named_rar
    {
        find_rar5(&mut file).map_err(OpenFailure::Io)?
    } else {
        None
    };
    let start = embedded.unwrap_or(0);
    let (kind, type_warning) = match forced {
        Some(forced) if forced == Kind::Lzma && super::streams::signature(Kind::Lzma, head) => {
            (forced, None)
        }
        Some(forced) if forced == Kind::Tar && super::tar7::looks_like_tar(head) => (forced, None),
        Some(forced) if sniffed.is_some_and(|s| s.named_by(forced)) => (forced, None),
        Some(forced) => return Err(not_archive(Some(forced))),
        None => match (by_name, sniffed) {
            (_, Some(sniffed)) => (
                sniffed,
                by_name.filter(|&n| !sniffed.named_by(n)).map(Kind::name),
            ),
            (by_name, None) if embedded.is_some() => {
                let not_pe = pe_named(path) && !is_pe(head);
                (
                    Kind::Rar5,
                    by_name.map(Kind::name).or_else(|| not_pe.then_some("PE")),
                )
            }
            (by_name, None) if tar => (
                Kind::Tar,
                by_name.filter(|&n| n != Kind::Tar).map(Kind::name),
            ),
            // A zip found by its end, as a split zip's last part, which starts inside a
            // member; or another part of one, opened through its last.
            (Some(Kind::Zip), None) => (Kind::Zip, None),
            (None, None) if super::zip7::is_split_part(path) => (Kind::Zip, None),
            (by_name, None) if !named_rar && super::streams::signature(Kind::Lzma, head) => (
                Kind::Lzma,
                by_name.filter(|&n| n != Kind::Lzma).map(Kind::name),
            ),
            (by_name, None) => return Err(not_archive(by_name)),
        },
    };
    let mut opened = if kind == Kind::SevenZ {
        open_7z(file, password)?
    } else if kind == Kind::Rar || kind == Kind::Rar5 {
        drop(file);
        let opening = if kind == Kind::Rar {
            super::rar7::open4(path, password, zone)?
        } else {
            super::rar7::open5(path, password, zone, start)?
        };
        let sizes: Vec<u64> = opening
            .volumes
            .iter()
            .map(|p| p.metadata().map_or(0, |m| m.len()))
            .collect();
        let len = sizes.first().copied().unwrap_or(0);
        Opened {
            kind,
            physical_size: Some(opening.physical_size),
            type_warning: None,
            offset: start,
            props: opening.props,
            item_props: opening.item_props,
            items: opening.items,
            tail: if opening.volumes.len() > 1 {
                0
            } else {
                len.saturating_sub(start + opening.physical_size)
            },
            error_flags: opening.error_flags,
            warning_flags: opening.warning_flags,
            error_message: opening.error_message,
            volumes: Some(Split {
                first_size: len,
                total: sizes.iter().sum(),
                parts: opening.volumes,
            }),
            seq_headers: None,
            split: None,
            backend: Backend::Rar(Box::new(opening.rar)),
        }
    } else if kind == Kind::Zip {
        let len = file.seek(SeekFrom::End(0)).map_err(OpenFailure::Io)?;
        drop(file);
        let Some(mut opening) = super::zip7::open(location, zone).map_err(OpenFailure::Io)? else {
            return Err(not_archive(by_name.or(Some(kind))));
        };
        if let Some(password) = password {
            opening.zip.set_password(password);
        }
        Opened {
            kind,
            physical_size: Some(opening.physical_size),
            type_warning: None,
            offset: 0,
            props: opening.props,
            item_props: super::zip7::ITEM_PROPS.to_vec(),
            items: opening.items,
            tail: len.saturating_sub(opening.physical_size),
            error_flags: opening.error_flags,
            warning_flags: Vec::new(),
            error_message: opening.error_message,
            volumes: opening.volumes,
            seq_headers: None,
            split: None,
            backend: Backend::Zip(Box::new(opening.zip)),
        }
    } else if kind == Kind::Tar {
        let len = file.seek(SeekFrom::End(0)).map_err(OpenFailure::Io)?;
        drop(file);
        let Some(opening) = super::tar7::open(location, path).map_err(OpenFailure::Io)? else {
            return Err(not_archive(by_name.or(Some(kind))));
        };
        Opened {
            kind,
            physical_size: Some(opening.physical_size),
            type_warning: None,
            offset: 0,
            props: opening.props,
            item_props: super::tar7::ITEM_PROPS.to_vec(),
            items: opening.items,
            tail: len.saturating_sub(opening.physical_size),
            error_flags: opening.error_flags,
            warning_flags: opening.warning_flags,
            error_message: None,
            volumes: None,
            seq_headers: None,
            split: None,
            backend: Backend::Tar(opening.tar),
        }
    } else {
        let mut file = file;
        let Some(opening) =
            super::streams::open(kind, &mut file, path, location, head).map_err(OpenFailure::Io)?
        else {
            return Err(not_archive(by_name.or(Some(kind))));
        };
        Opened {
            kind,
            physical_size: opening.physical_size,
            type_warning: None,
            offset: 0,
            props: opening.props,
            item_props: opening.item_props,
            items: vec![opening.item],
            tail: 0,
            error_flags: Vec::new(),
            warning_flags: Vec::new(),
            error_message: None,
            volumes: None,
            seq_headers: None,
            split: None,
            backend: Backend::Stream(opening.stream),
        }
    };
    opened.type_warning = type_warning;
    // GetItem_DefaultPath: a file without a name takes the archive's, less its extension.
    let file_name = path
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    for item in &mut opened.items {
        if item.path.is_empty() && !item.is_dir {
            item.path = super::streams::default_name(&file_name, opened.kind);
        }
    }
    Ok(opened)
}

pub(super) fn read_up_to(file: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match file.read(&mut buf[done..])? {
            0 => break,
            n => done += n,
        }
    }
    Ok(done)
}

/// How far into a file 7-Zip looks for an archive's signature, as after an SFX's
/// module: one starting at 8 MiB is found, one a byte further is not.
const MAX_START: u64 = 1 << 23;

/// Where a RAR 5 signature starts within the first `MAX_START` bytes of the file, as
/// 7-Zip's `FindSignatureInStream` finds it.
fn find_rar5(file: &mut (impl Read + Seek)) -> io::Result<Option<u64>> {
    const MARKER: &[u8] = b"Rar!\x1a\x07\x01\x00";
    file.seek(SeekFrom::Start(0))?;
    let mut data = Vec::new();
    file.by_ref()
        .take(MAX_START + MARKER.len() as u64)
        .read_to_end(&mut data)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(data
        .windows(MARKER.len())
        .position(|w| w == MARKER)
        .map(|at| at as u64))
}

/// Whether the name is one 7-Zip's PE handler claims.
fn pe_named(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        ["exe", "dll", "sys"]
            .iter()
            .any(|pe| e.eq_ignore_ascii_case(pe))
    })
}

/// Whether the first bytes are a PE image's: `MZ`, and `PE\0\0` where its header says.
fn is_pe(head: &[u8]) -> bool {
    let Some(at) = head.get(0x3C..0x40) else {
        return false;
    };
    let at = u32::from_le_bytes([at[0], at[1], at[2], at[3]]) as usize;
    head.starts_with(b"MZ") && head.get(at..at + 4) == Some(b"PE\0\0")
}

fn open_7z(mut file: Source, password: Option<&str>) -> Result<Opened, OpenFailure> {
    let len = file.seek(SeekFrom::End(0)).map_err(OpenFailure::Io)?;
    file.seek(SeekFrom::Start(0)).map_err(OpenFailure::Io)?;
    let pw = password.map_or_else(Password::empty, Password::from);
    // No more than half the memory there is for the header: a small archive can name
    // millions of entries.
    let memory = cash_win32::memory::counts().map_or(u64::MAX, |m| m.physical_available / 2);
    let archive = match sevenz::Archive::read_within(&mut file, &pw, memory) {
        Ok(archive) => archive,
        Err(sevenz::Error::PasswordRequired) if password.is_none() => {
            return Err(OpenFailure::PasswordNeeded);
        }
        Err(sevenz::Error::PasswordRequired | sevenz::Error::MaybeBadPassword(_)) => {
            return Err(OpenFailure::WrongPassword);
        }
        Err(sevenz::Error::OutOfMemory) => {
            return Err(OpenFailure::Io(io::ErrorKind::OutOfMemory.into()));
        }
        Err(sevenz::Error::Truncated) => {
            return Err(OpenFailure::NotArchive {
                tried: Some(Kind::SevenZ),
                flags: vec!["Unexpected end of archive"],
                in_split: false,
            });
        }
        Err(sevenz::Error::Io(e, _)) if e.kind() == io::ErrorKind::UnexpectedEof => {
            return Err(OpenFailure::NotArchive {
                tried: Some(Kind::SevenZ),
                flags: vec!["Unexpected end of archive"],
                in_split: false,
            });
        }
        Err(_) => {
            return Err(OpenFailure::NotArchive {
                tried: Some(Kind::SevenZ),
                flags: vec!["Headers Error"],
                in_split: false,
            });
        }
    };
    let items = items_of(&archive);
    let mut props = vec![("Headers Size", archive.header_size.to_string())];
    let method = archive_method(&archive.blocks);
    if !method.is_empty() {
        props.push(("Method", method));
    }
    props.push(("Solid", if archive.is_solid { "+" } else { "-" }.to_owned()));
    props.push(("Blocks", archive.blocks.len().to_string()));
    let mut item_props = vec![Prop::Path, Prop::Size, Prop::PackedSize, Prop::Modified];
    let files = &archive.files;
    if files.iter().any(|f| f.is_anti_item) {
        item_props.push(Prop::Anti);
    }
    if files.iter().any(|f| f.has_creation_date) {
        item_props.push(Prop::Created);
    }
    if files.iter().any(|f| f.has_access_date) {
        item_props.push(Prop::Accessed);
    }
    if files.iter().any(|f| f.has_windows_attributes) {
        item_props.push(Prop::Attributes);
    }
    if files.iter().any(|f| f.has_crc) {
        item_props.push(Prop::Crc);
    }
    item_props.extend([Prop::Encrypted, Prop::Method, Prop::Block]);
    let physical_size = archive.physical_size;
    let reader = ArchiveReader::from_archive(archive, file, pw);
    Ok(Opened {
        kind: Kind::SevenZ,
        physical_size: Some(physical_size),
        type_warning: None,
        offset: 0,
        props,
        item_props,
        items,
        tail: len.saturating_sub(physical_size),
        error_flags: Vec::new(),
        warning_flags: Vec::new(),
        error_message: None,
        volumes: None,
        seq_headers: None,
        split: None,
        backend: Backend::SevenZ(Box::new(reader)),
    })
}

fn items_of(archive: &sevenz::Archive) -> Vec<Item> {
    let map = &archive.stream_map;
    archive
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let block = map.file_block_index[index];
            let first_in_block = block.is_some_and(|b| map.block_files[b].first() == Some(&index));
            Item {
                path: file.name.clone(),
                is_dir: file.is_directory,
                size: Some(file.size),
                packed: match block {
                    None => Some(0),
                    Some(_) if first_in_block => Some(file.compressed_size),
                    Some(_) => None,
                },
                modified: file
                    .has_last_modified_date
                    .then(|| u64::from(file.last_modified_date)),
                created: file
                    .has_creation_date
                    .then(|| u64::from(file.creation_date)),
                accessed: file.has_access_date.then(|| u64::from(file.access_date)),
                anti: file.is_anti_item,
                attrib: file
                    .has_windows_attributes
                    .then_some(file.windows_attributes),
                crc: file.has_crc.then(|| u32::try_from(file.crc).unwrap_or(0)),
                encrypted: block.is_some_and(|b| archive.blocks[b].is_encrypted()),
                method: block.map(|b| block_method(&archive.blocks[b])),
                block: block.map(|b| b as u64),
                time_digits: [7; 3],
                time_extra: [0; 3],
                mtime_prec: TimePrec::Exact,
                host_os: None,
                extra: Vec::new(),
                link: None,
                alt_stream: false,
            }
        })
        .collect()
}

fn method_id(id: &[u8]) -> u64 {
    id.iter().fold(0, |acc, b| (acc << 8) | u64::from(*b))
}

/// 7-Zip's codec names, for the methods it shows without properties.
const fn codec_name(id: u64) -> Option<&'static str> {
    Some(match id {
        0x00 => "Copy",
        0x03 => "Delta",
        0x0A => "ARM64",
        0x0B => "RISCV",
        0x21 => "LZMA2",
        0x02_0302 => "Swap2",
        0x02_0304 => "Swap4",
        0x03_0101 => "LZMA",
        0x03_0401 => "PPMD",
        0x04_0108 => "Deflate",
        0x04_0109 => "Deflate64",
        0x04_0202 => "BZip2",
        0x0303_011B => "BCJ2",
        0x0303_0103 => "BCJ",
        0x0303_0205 => "PPC",
        0x0303_0401 => "IA64",
        0x0303_0501 => "ARM",
        0x0303_0701 => "ARMT",
        0x0303_0805 => "SPARC",
        0x06F1_0701 => "7zAES",
        0x06F0_0181 => "AES256CBC",
        _ => return None,
    })
}

/// `GetStringForSizeValue`: `n` for 2^n, else `Nm`, `Nk` or `Nb`.
fn size_value(value: u32) -> String {
    if value.is_power_of_two() {
        return value.trailing_zeros().to_string();
    }
    if value & ((1 << 20) - 1) == 0 {
        format!("{}m", value >> 20)
    } else if value & ((1 << 10) - 1) == 0 {
        format!("{}k", value >> 10)
    } else {
        format!("{value}b")
    }
}

/// `GetLzma2String`: the dictionary an LZMA2 property byte gives.
fn lzma2_dictionary(prop: u8) -> String {
    let d = u32::from(prop);
    if d > 40 {
        return String::new();
    }
    if d & 1 == 0 {
        return ((d >> 1) + 12).to_string();
    }
    let mut d = (d >> 1) + 1;
    let mut unit = 'k';
    if d >= 10 {
        unit = 'm';
        d -= 10;
    }
    format!("{}{unit}", 3u32 << d)
}

fn hex_id(id: u64) -> String {
    let mut text = format!("{id:X}");
    if text.len() % 2 == 1 {
        text.insert(0, '0');
    }
    text
}

/// A block's coders as an item's `Method =` shows them, the last coder first:
/// `SetMethodToProp`.
pub(super) fn block_method(block: &Block) -> String {
    let mut names: Vec<String> = Vec::new();
    for coder in &block.coders {
        let id = method_id(coder.encoder_method_id());
        let props = coder.properties();
        let detail = match id {
            0x03_0101 if props.len() == 5 => {
                let dict = u32::from_le_bytes([props[1], props[2], props[3], props[4]]);
                let mut s = size_value(dict);
                let mut d = u32::from(props[0]);
                if d != 0x5D {
                    let lc = d % 9;
                    d /= 9;
                    let pb = d / 5;
                    let lp = d % 5;
                    if lc != 3 {
                        let _ = write!(s, ":lc{lc}");
                    }
                    if lp != 0 {
                        let _ = write!(s, ":lp{lp}");
                    }
                    if pb != 2 {
                        let _ = write!(s, ":pb{pb}");
                    }
                }
                s
            }
            0x21 if props.len() == 1 => lzma2_dictionary(props[0]),
            0x03_0401 if props.len() == 5 => format!(
                "o{}:mem{}",
                props[0],
                size_value(u32::from_le_bytes([props[1], props[2], props[3], props[4]]))
            ),
            0x03 if props.len() == 1 => (u32::from(props[0]) + 1).to_string(),
            0x0A | 0x0B if props.len() == 4 => {
                u32::from_le_bytes([props[0], props[1], props[2], props[3]]).to_string()
            }
            0x06F1_0701 if !props.is_empty() => (props[0] & 0x3F).to_string(),
            _ => String::new(),
        };
        let name = match id {
            0x03_0101 | 0x21 | 0x03_0401 | 0x03 | 0x0A | 0x0B | 0x0303_011B | 0x0303_0103
            | 0x06F1_0701 => codec_name(id).map(str::to_owned),
            _ => None,
        };
        let text = match name {
            Some(name) if detail.is_empty() => name,
            Some(name) => format!("{name}:{detail}"),
            None => codec_name(id).map_or_else(|| hex_id(id), str::to_owned),
        };
        names.push(text);
    }
    names.reverse();
    names.join(" ")
}

/// The archive's `Method =`: each method once, by id, LZMA2's and LZMA's largest
/// dictionaries.
fn archive_method(blocks: &[Block]) -> String {
    let mut ids: Vec<u64> = Vec::new();
    let mut lzma2_prop = 0u8;
    let mut lzma_dict = 0u32;
    for block in blocks {
        for coder in &block.coders {
            let id = method_id(coder.encoder_method_id());
            if let Err(at) = ids.binary_search(&id) {
                ids.insert(at, id);
            }
            let props = coder.properties();
            if id == 0x21 && props.len() == 1 {
                lzma2_prop = lzma2_prop.max(props[0]);
            }
            if id == 0x03_0101 && props.len() == 5 {
                lzma_dict =
                    lzma_dict.max(u32::from_le_bytes([props[1], props[2], props[3], props[4]]));
            }
        }
    }
    ids.iter()
        .map(|&id| match id {
            0x21 => format!("LZMA2:{}", lzma2_dictionary(lzma2_prop)),
            0x03_0101 => format!("LZMA:{}", size_value(lzma_dict)),
            _ => codec_name(id).map_or_else(|| hex_id(id), str::to_owned),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Opened {
    /// The warnings opening gave, in 7-Zip's order of its flags: the headers', then
    /// data after the archive's end.
    pub(super) fn warnings(&self) -> Vec<&'static str> {
        let mut list = self.warning_flags.clone();
        if self.tail > 0 {
            list.push("There are data after the end of archive");
        }
        list
    }

    /// Whether extracting the item asks for a password: an encrypted one, of those the
    /// format's handler would ask for.
    pub(super) fn needs_password(&self, index: usize) -> bool {
        match &self.backend {
            Backend::Rar(rar) => rar.needs_password(index),
            _ => self.items.get(index).is_some_and(|item| item.encrypted),
        }
    }

    /// The password encrypted data is read with, typed after the archive was opened.
    pub(super) fn set_password(&mut self, password: &str) {
        match &mut self.backend {
            Backend::SevenZ(reader) => reader.set_password(Password::from(password)),
            Backend::Zip(zip) => zip.set_password(password),
            Backend::Rar(rar) => rar.set_password(password),
            Backend::Stream(_) | Backend::Tar(_) => {}
        }
    }

    /// The 7z reader underneath, which updating copies blocks from.
    pub(super) fn reader(&mut self) -> Option<&mut ArchiveReader<Source>> {
        match &mut self.backend {
            Backend::SevenZ(reader) => Some(reader),
            Backend::Stream(_) | Backend::Tar(_) | Backend::Zip(_) | Backend::Rar(_) => None,
        }
    }

    /// The 7z archive's blocks, items and header, as read.
    pub(super) fn archive(&self) -> Option<&sevenz::Archive> {
        match &self.backend {
            Backend::SevenZ(reader) => Some(reader.archive()),
            Backend::Stream(_) | Backend::Tar(_) | Backend::Zip(_) | Backend::Rar(_) => None,
        }
    }

    /// The tar archive's items as read, for updating.
    pub(super) const fn tar(&self) -> Option<&super::tar7::Tar> {
        match &self.backend {
            Backend::Tar(tar) => Some(tar),
            _ => None,
        }
    }

    /// The zip archive's records as read, for updating.
    pub(super) fn zip(&self) -> Option<&super::zip7::Zip> {
        match &self.backend {
            Backend::Zip(zip) => Some(zip),
            _ => None,
        }
    }

    /// The stream's file and header, for updating.
    pub(super) const fn stream(&self) -> Option<&super::streams::Stream> {
        match &self.backend {
            Backend::Stream(stream) => Some(stream),
            _ => None,
        }
    }

    /// Reads the items `wanted` names in the archive's order, handing each its data;
    /// `testing`, as `7z t` does, for the formats that tell the two apart. RAR is given
    /// the items asked for, `asked`, and hands over those its solid streams decode before
    /// them as well, as 7-Zip's handler skips them.
    pub(super) fn extract<E: From<io::Error>>(
        &mut self,
        testing: bool,
        asked: &dyn Fn(usize) -> bool,
        wanted: &dyn Fn(usize) -> bool,
        mut each: impl FnMut(usize, &mut dyn Data) -> Result<bool, E>,
    ) -> Result<(), E> {
        match &mut self.backend {
            Backend::SevenZ(reader) => {
                reader.for_each_entries(wanted, |index, _entry, reader| each(index, reader))
            }
            Backend::Stream(stream) => {
                if wanted(0) {
                    let mut data = stream.data()?;
                    each(0, &mut data)?;
                }
                Ok(())
            }
            Backend::Tar(tar) => {
                for index in 0..self.items.len() {
                    if !wanted(index) {
                        continue;
                    }
                    let mut data = tar.data(index)?;
                    if !each(index, &mut data)? {
                        break;
                    }
                }
                Ok(())
            }
            Backend::Zip(zip) => {
                for index in 0..self.items.len() {
                    if !wanted(index) {
                        continue;
                    }
                    let mut data = zip.data(index)?;
                    if !each(index, &mut data)? {
                        break;
                    }
                }
                Ok(())
            }
            Backend::Rar(rar) => rar.extract(&self.items, testing, asked, each),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rar5_signature_is_found_up_to_8_mib_in() {
        const MARKER: &[u8] = b"Rar!\x1a\x07\x01\x00";
        let at = |start: usize| {
            let mut data = vec![0u8; start];
            data.extend_from_slice(MARKER);
            find_rar5(&mut io::Cursor::new(data)).unwrap()
        };
        assert_eq!(at(0), Some(0));
        assert_eq!(at(480_768), Some(480_768));
        assert_eq!(at(1 << 23), Some(1 << 23));
        assert_eq!(at((1 << 23) + 1), None);
    }

    #[test]
    fn a_pe_has_its_header_where_mz_says() {
        let mut head = vec![0u8; 0x200];
        head[..2].copy_from_slice(b"MZ");
        head[0x3C] = 0x80;
        assert!(!is_pe(&head));
        head[0x80..0x84].copy_from_slice(b"PE\0\0");
        assert!(is_pe(&head));
        head[0x3C] = 0xF0;
        head.truncate(0xF2);
        assert!(!is_pe(&head));
        assert!(pe_named(Path::new("setup.EXE")));
        assert!(!pe_named(Path::new("setup.dat")));
    }

    #[test]
    fn dictionaries_as_7_zip_names_them() {
        assert_eq!(lzma2_dictionary(9), "96k");
        assert_eq!(lzma2_dictionary(0), "12");
        assert_eq!(lzma2_dictionary(24), "24");
        assert_eq!(lzma2_dictionary(25), "24m");
        assert_eq!(size_value(1 << 24), "24");
        assert_eq!(size_value(24 << 10), "24k");
    }
}
