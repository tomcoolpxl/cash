use std::{
    cell::{Cell, RefCell},
    fs::File,
    io,
    io::{Read, Seek, SeekFrom, Write},
    rc::Rc,
};

use crc32fast::Hasher;
use lzma_rust2::filter::bcj2::Bcj2Reader;

use crate::sevenz::{
    ByteReader, Password,
    archive::{
        Archive, ArchiveEntry, EncoderMethod, K_A_TIME, K_ADDITIONAL_STREAMS_INFO, K_ANTI,
        K_ARCHIVE_PROPERTIES, K_C_TIME, K_CODERS_UNPACK_SIZE, K_CRC, K_DUMMY, K_EMPTY_FILE,
        K_EMPTY_STREAM, K_ENCODED_HEADER, K_END, K_FILES_INFO, K_FOLDER, K_HEADER, K_M_TIME,
        K_MAIN_STREAMS_INFO, K_NAME, K_NUM_UNPACK_STREAM, K_PACK_INFO, K_SIZE, K_START_POS,
        K_SUB_STREAMS_INFO, K_UNPACK_INFO, K_WIN_ATTRIBUTES, SEVEN_Z_SIGNATURE,
        SIGNATURE_HEADER_SIZE, StartHeader, StreamMap, SubStreamsInfo,
    },
    bitset::BitSet,
    block::{BindPair, Block, Coder},
    decoder::add_decoder,
    error::Error,
};

const MAX_MEM_LIMIT_KB: usize = usize::MAX / 1024;

/// The decoder nests one reader for each coder of a block. 7-Zip accepts at most 64 coders
/// in a block.
const MAX_BLOCK_CODERS: usize = 64;

/// The window at the end of an archive that the search for an end header reads
/// (sevenz-rust2 8c99eb47b).
const END_HEADER_SEARCH_LIMIT: u64 = 512;

/// The bind pair lookups of a block scan all of its streams. 7-Zip accepts at most 64 input
/// streams in a block.
const MAX_BLOCK_IN_STREAMS: u64 = 64;

pub struct BoundedReader<R: Read> {
    inner: R,
    remain: usize,
}

impl<R: Read> BoundedReader<R> {
    pub const fn new(inner: R, max_size: usize) -> Self {
        Self {
            inner,
            remain: max_size,
        }
    }
}

impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remain == 0 {
            return Ok(0);
        }
        let bound = buf.len().min(self.remain);
        let size = self.inner.read(&mut buf[..bound])?;
        self.remain -= size;
        Ok(size)
    }
}

/// A special reader that shares it's inner reader with other instances and
/// needs to re-seek every read operation.
#[derive(Debug)]
pub(crate) struct SharedBoundedReader<'a, R> {
    inner: Rc<RefCell<&'a mut R>>,
    cur: u64,
    bounds: (u64, u64),
}

impl<R> Clone for SharedBoundedReader<'_, R> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
            cur: self.cur,
            bounds: self.bounds,
        }
    }
}

impl<R: Read + Seek> Seek for SharedBoundedReader<'_, R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new_pos = match pos {
            SeekFrom::Start(pos) => self.bounds.0 as i64 + pos as i64,
            SeekFrom::End(pos) => self.bounds.1 as i64 + pos,
            SeekFrom::Current(pos) => self.cur as i64 + pos,
        };
        if new_pos < 0 {
            return Err(io::Error::other("SeekBeforeStart"));
        }
        self.cur = new_pos as u64;
        self.inner.borrow_mut().seek(SeekFrom::Start(self.cur))
    }
}

impl<R: Read + Seek> Read for SharedBoundedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cur >= self.bounds.1 {
            return Ok(0);
        }

        let mut inner = self.inner.borrow_mut();

        inner.seek(SeekFrom::Start(self.cur))?;

        let bound = buf.len().min((self.bounds.1 - self.cur) as usize);
        let size = inner.read(&mut buf[..bound])?;
        self.cur += size as u64;
        Ok(size)
    }
}

impl<'a, R: Read + Seek> SharedBoundedReader<'a, R> {
    const fn new(inner: Rc<RefCell<&'a mut R>>, bounds: (u64, u64)) -> Self {
        Self {
            inner,
            cur: bounds.0,
            bounds,
        }
    }
}

struct Crc32VerifyingReader<R> {
    inner: R,
    crc_digest: Hasher,
    expected_value: u64,
    remaining: i64,
}

impl<R: Read> Crc32VerifyingReader<R> {
    fn new(inner: R, remaining: usize, expected_value: u64) -> Self {
        Self {
            inner,
            crc_digest: Hasher::new(),
            expected_value,
            remaining: remaining as i64,
        }
    }
}

impl<R: Read> Read for Crc32VerifyingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining <= 0 {
            return Ok(0);
        }
        let size = self.inner.read(buf)?;
        if size > 0 {
            self.remaining -= size as i64;
            self.crc_digest.update(&buf[..size]);
        }
        if self.remaining <= 0 {
            let d = std::mem::replace(&mut self.crc_digest, Hasher::new()).finalize();
            if u64::from(d) != self.expected_value {
                return Err(std::io::Error::other(Error::ChecksumVerificationFailed));
            }
        }
        Ok(size)
    }
}

impl Archive {
    /// Open 7z file under specified `path`.
    #[inline]
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, Error> {
        Self::open_with_password(path, &Password::empty())
    }

    /// Open an encrypted 7z file under specified `path` with `password`.
    ///
    /// # Parameters
    /// - `reader`   - the path to the 7z file
    /// - `password` - archive password encoded in utf16 little endian
    #[inline]
    pub fn open_with_password(
        path: impl AsRef<std::path::Path>,
        password: &Password,
    ) -> Result<Self, Error> {
        let mut file = File::open(path)?;
        Self::read(&mut file, password)
    }

    /// Read 7z file archive info use the specified `reader`.
    ///
    /// # Parameters
    /// - `reader`   - the reader of the 7z filr archive
    /// - `password` - archive password encoded in utf16 little endian
    ///
    /// # Example
    ///
    /// ```no_run
    /// use std::{
    ///     fs::File,
    ///     io::{Read, Seek},
    /// };
    ///
    /// use cash_archive::sevenz::*;
    ///
    /// let mut reader = File::open("example.7z").unwrap();
    ///
    /// let password = Password::from("the password");
    /// let archive = Archive::read(&mut reader, &password).unwrap();
    ///
    /// for entry in &archive.files {
    ///     println!("{}", entry.name());
    /// }
    /// ```
    pub fn read<R: Read + Seek>(reader: &mut R, password: &Password) -> Result<Self, Error> {
        Self::read_within(reader, password, u64::MAX)
    }

    /// [`Self::read`], refusing with [`Error::OutOfMemory`] a header whose entries would
    /// take more than `memory` bytes.
    ///
    /// A header is itself compressed, so an archive of 1.3 KB can name two million entries,
    /// and one of 25 KB fill the machine's memory.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn read_within<R: Read + Seek>(
        reader: &mut R,
        password: &Password,
        memory: u64,
    ) -> Result<Self, Error> {
        let reader_len = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;

        let mut signature = [0; 6];
        reader.read_exact(&mut signature)?;
        if signature != SEVEN_Z_SIGNATURE {
            return Err(Error::BadSignature(signature));
        }
        let mut versions = [0; 2];
        reader.read_exact(&mut versions)?;
        let version_major = versions[0];
        let version_minor = versions[1];
        if version_major != 0 {
            return Err(Error::UnsupportedVersion {
                major: version_major,
                minor: version_minor,
            });
        }

        let start_header_crc = reader.read_u32()?;

        let header_valid = if start_header_crc == 0 {
            let current_position = reader.stream_position()?;
            let mut buf = [0; 20];
            reader.read_exact(&mut buf)?;
            reader.seek(SeekFrom::Start(current_position))?;
            buf.iter().any(|a| *a != 0)
        } else {
            true
        };
        let mut archive = if header_valid {
            let start_header = Self::read_start_header(reader, start_header_crc)?;
            Self::init_archive(reader, start_header, password, true, 1, memory)
        } else {
            Self::try_to_locate_end_header(reader, reader_len, password, 1, memory)
        }?;
        archive.version = (version_major, version_minor);
        Ok(archive)
    }

    fn read_start_header<R: Read>(
        reader: &mut R,
        start_header_crc: u32,
    ) -> Result<StartHeader, Error> {
        let mut buf = [0; 20];
        reader.read_exact(&mut buf)?;
        let crc32 = crc32fast::hash(&buf);
        if crc32 != start_header_crc {
            return Err(Error::ChecksumVerificationFailed);
        }
        let mut buf_read = buf.as_slice();
        let offset = buf_read.read_u64()?;

        let size = buf_read.read_u64()?;
        let crc = buf_read.read_u32()?;
        Ok(StartHeader {
            next_header_offset: offset,
            next_header_size: size,
            next_header_crc: u64::from(crc),
        })
    }

    fn read_header<R: Read + Seek>(
        header: &mut R,
        archive: &mut Self,
        limit: &Limit,
    ) -> Result<(), Error> {
        let mut nid = header.read_u8()?;
        if nid == K_ARCHIVE_PROPERTIES {
            Self::read_archive_properties(header, limit)?;
            nid = header.read_u8()?;
        }

        if nid == K_ADDITIONAL_STREAMS_INFO {
            return Err(Error::other("Additional streams unsupported"));
        }
        if nid == K_MAIN_STREAMS_INFO {
            Self::read_streams_info(header, archive, limit)?;
            nid = header.read_u8()?;
        }
        if nid == K_FILES_INFO {
            Self::read_files_info(header, archive, limit)?;
            nid = header.read_u8()?;
        } else if !archive.blocks.is_empty() {
            // The stream map is built from the files info. Without it, blocks cannot be
            // mapped to entries.
            return Err(Error::other("Header has streams but no files info"));
        }
        if nid != K_END {
            return Err(Error::BadTerminatedHeader(nid));
        }

        Ok(())
    }

    fn read_archive_properties<R: Read + Seek>(header: &mut R, limit: &Limit) -> Result<(), Error> {
        let mut nid = header.read_u8()?;
        while nid != K_END {
            // Bound the skip length against the buffer: an unbounded value cast to `i64`
            // could go negative and seek backwards, re-reading the same bytes forever.
            let property_size = bounded_count(
                read_variable_u64(header)?,
                limit,
                "propertySize exceeds the available input",
            )?;
            header.seek(SeekFrom::Current(property_size as i64))?;
            nid = header.read_u8()?;
        }
        Ok(())
    }

    /// Locates the end header of an archive whose start header is zero, as a writer leaves
    /// it when it stops after the end header and before it fills in the start header.
    ///
    /// The end header ends the file with `K_END`, and starts with `K_ENCODED_HEADER,
    /// K_PACK_INFO` or `K_HEADER, K_MAIN_STREAMS_INFO` within the last
    /// `END_HEADER_SEARCH_LIMIT` bytes; the last such pair is the one candidate, so the
    /// work is one header's parse. The search went back a byte at a time over the last
    /// mebibyte and parsed a header at each candidate (sevenz-rust2 8c99eb47b).
    fn try_to_locate_end_header<R: Read + Seek>(
        reader: &mut R,
        reader_len: u64,
        password: &Password,
        thread_count: u32,
        memory: u64,
    ) -> Result<Self, Error> {
        let not_found = || Error::other("Start header corrupt and unable to guess end header");

        let data_len = reader_len
            .checked_sub(SIGNATURE_HEADER_SIZE)
            .ok_or_else(not_found)?;
        let window_len = data_len.min(END_HEADER_SEARCH_LIMIT);
        let mut window = [0u8; END_HEADER_SEARCH_LIMIT as usize];
        let window = &mut window[..window_len as usize];
        reader.seek(SeekFrom::Start(reader_len - window_len))?;
        reader.read_exact(window)?;

        if window.last() != Some(&K_END) {
            return Err(not_found());
        }
        let start = window
            .windows(2)
            .rposition(|pair| {
                matches!(
                    (pair[0], pair[1]),
                    (K_ENCODED_HEADER, K_PACK_INFO) | (K_HEADER, K_MAIN_STREAMS_INFO)
                )
            })
            .ok_or_else(not_found)?;

        let next_header_size = window_len - start as u64;
        let start_header = StartHeader {
            next_header_offset: data_len - next_header_size,
            next_header_size,
            next_header_crc: 0,
        };
        Self::init_archive(reader, start_header, password, false, thread_count, memory)
    }

    fn init_archive<R: Read + Seek>(
        reader: &mut R,
        start_header: StartHeader,
        password: &Password,
        verify_crc: bool,
        thread_count: u32,
        memory: u64,
    ) -> Result<Self, Error> {
        // Bound the declared next-header size against the actual file length before allocating.
        let reader_len = reader.seek(SeekFrom::End(0))?;
        // A header that ends past the end of what is there: the archive was cut short.
        let header_end = SIGNATURE_HEADER_SIZE
            .checked_add(start_header.next_header_offset)
            .and_then(|pos| pos.checked_add(start_header.next_header_size));
        match header_end {
            Some(end) if end <= reader_len => {}
            Some(_)
                if start_header.next_header_offset < 1 << 62
                    && start_header.next_header_size <= 1 << 48 =>
            {
                return Err(Error::Truncated);
            }
            _ => {
                return Err(Error::other("Cannot handle next_header_size"));
            }
        }

        let next_header_size_int = start_header.next_header_size as usize;
        if next_header_size_int == 0 {
            return Ok(Self {
                physical_size: SIGNATURE_HEADER_SIZE + start_header.next_header_offset,
                header_size: SIGNATURE_HEADER_SIZE,
                stream_len: reader_len,
                ..Self::default()
            });
        }

        // Bound the header position too: `next_header_offset` is an unbounded `u64`, so the
        // addition can overflow (a panic under overflow checks) and any value past the file
        // end is invalid anyway.
        let header_pos = SIGNATURE_HEADER_SIZE
            .checked_add(start_header.next_header_offset)
            .filter(|pos| *pos <= reader_len)
            .ok_or_else(|| Error::other("next header offset out of range"))?;
        reader.seek(SeekFrom::Start(header_pos))?;

        let mut buf = try_vec(next_header_size_int, 0)?;
        reader.read_exact(&mut buf)?;
        if verify_crc && u64::from(crc32fast::hash(&buf)) != start_header.next_header_crc {
            return Err(Error::NextHeaderCrcMismatch);
        }

        let mut archive = Self::default();
        let mut header_packed = 0u64;
        let mut buf_reader = buf.as_slice();
        let mut nid = buf_reader.read_u8()?;
        let mut header = if nid == K_ENCODED_HEADER {
            let (mut out_reader, buf_size) = Self::read_encoded_header(
                &mut buf_reader,
                reader,
                &mut archive,
                password,
                &Limit::new(next_header_size_int, memory),
                thread_count,
            )?;
            // The entries parsed from the decoded header are counted beside it below; it is
            // checked before it is decoded, as it is held whole.
            Limit::new(buf_size, memory).take(buf_size, 1)?;
            // Read the decoded header lazily. `take` caps the read at the declared unpack
            // size, and `read_to_end` grows the buffer only with decoded data. `read_to_end`
            // grows a buffer past its starting capacity first with an infallible allocation
            // of twice that capacity and later with fallible ones. A new buffer starts
            // without capacity, and its infallible growth holds at most 32 bytes.
            buf = Vec::new();
            (&mut out_reader)
                .take(buf_size as u64)
                .read_to_end(&mut buf)
                .map_err(|e| Error::bad_password(e, !password.is_empty()))?;
            if buf.len() != buf_size {
                return Err(Error::bad_password(
                    io::Error::from(io::ErrorKind::UnexpectedEof),
                    !password.is_empty(),
                ));
            }
            header_packed = archive.pack_sizes.iter().sum();
            let header_blocks = std::mem::take(&mut archive.blocks);
            archive = Self {
                header_blocks,
                ..Self::default()
            };
            buf_reader = buf.as_slice();
            nid = buf_reader.read_u8()?;
            buf_reader
        } else {
            buf_reader
        };
        // Upper bound for any header-declared count/size: it can never exceed the number
        // of bytes in the header buffer, since every counted element consumes at least
        // one header byte. This kills the "tiny file declares a huge count" OOM vector
        // without rejecting any legitimate archive.
        let limit = Limit::new(header.len(), memory);
        limit.take(header.len(), 1)?;
        let mut header = std::io::Cursor::new(&mut header);
        if nid == K_HEADER {
            Self::read_header(&mut header, &mut archive, &limit)?;
        } else {
            return Err(Error::other("Broken or unsupported archive: no Header"));
        }

        archive.is_solid = archive
            .blocks
            .iter()
            .any(|block| block.num_unpack_sub_streams > 1);
        archive.physical_size = header_pos + start_header.next_header_size;
        archive.header_size = SIGNATURE_HEADER_SIZE + start_header.next_header_size + header_packed;
        archive.stream_len = reader_len;

        Ok(archive)
    }

    fn read_encoded_header<'r, R: Read, RI: 'r + Read + Seek>(
        header: &mut R,
        reader: &'r mut RI,
        archive: &mut Self,
        password: &Password,
        limit: &Limit,
        thread_count: u32,
    ) -> Result<(Box<dyn Read + 'r>, usize), Error> {
        Self::read_streams_info(header, archive, limit)?;
        let block = archive
            .blocks
            .first()
            .ok_or_else(|| Error::other("no blocks, can't read encoded header"))?;
        let first_pack_stream_index = 0;
        let block_offset = SIGNATURE_HEADER_SIZE
            .checked_add(archive.pack_pos)
            .ok_or_else(|| Error::other("pack position out of range"))?;
        if archive.pack_sizes.is_empty() {
            return Err(Error::other("no packed streams, can't read encoded header"));
        }

        reader.seek(SeekFrom::Start(block_offset))?;
        let coder_len = block.coders.len();
        let unpack_size = block.get_unpack_size() as usize;
        let pack_size = archive.pack_sizes[first_pack_stream_index] as usize;
        let input_reader = BoundedReader::new(reader, pack_size);
        let mut decoder: Box<dyn Read> = Box::new(input_reader);
        let mut decoder = if coder_len > 0 {
            for (index, coder) in block.ordered_coder_iter() {
                if coder.num_in_streams != 1 || coder.num_out_streams != 1 {
                    return Err(Error::other(
                        "Multi input/output stream coders are not yet supported",
                    ));
                }
                let next = add_decoder(
                    decoder,
                    block.get_unpack_size_at_index(index) as usize,
                    coder,
                    password,
                    MAX_MEM_LIMIT_KB,
                    thread_count,
                )?;
                decoder = Box::new(next);
            }
            decoder
        } else {
            decoder
        };
        if block.has_crc {
            decoder = Box::new(Crc32VerifyingReader::new(decoder, unpack_size, block.crc));
        }

        Ok((decoder, unpack_size))
    }

    fn read_streams_info<R: Read>(
        header: &mut R,
        archive: &mut Self,
        limit: &Limit,
    ) -> Result<(), Error> {
        let mut nid = header.read_u8()?;
        if nid == K_PACK_INFO {
            Self::read_pack_info(header, archive, limit)?;
            nid = header.read_u8()?;
        }

        if nid == K_UNPACK_INFO {
            Self::read_unpack_info(header, archive, limit)?;
            nid = header.read_u8()?;
        } else {
            archive.blocks.clear();
        }
        if nid == K_SUB_STREAMS_INFO {
            Self::read_sub_streams_info(header, archive, limit)?;
            nid = header.read_u8()?;
        }
        if nid != K_END {
            return Err(Error::BadTerminatedStreamsInfo(nid));
        }

        Ok(())
    }

    fn read_files_info<R: Read + Seek>(
        header: &mut R,
        archive: &mut Self,
        limit: &Limit,
    ) -> Result<(), Error> {
        let num_files = bounded_count(
            read_variable_u64(header)?,
            limit,
            "num files exceeds the available input",
        )?;
        limit.take(num_files, FILE_MEMORY)?;
        let mut files: Vec<ArchiveEntry> = try_vec(num_files, ArchiveEntry::default())?;

        let mut is_empty_stream: Option<BitSet> = None;
        // The number of set bits in `is_empty_stream`: counted at each `K_EMPTY_FILE` and
        // `K_ANTI`, a header that repeated them made a pass over every file for each
        // (sevenz-rust2 8c99eb47b).
        let mut num_empty_streams = 0;
        let mut is_empty_file: Option<BitSet> = None;
        let mut is_anti: Option<BitSet> = None;
        loop {
            let prop_type = header.read_u8()?;
            if prop_type == 0 {
                break;
            }
            let size = read_variable_u64(header)?;
            match prop_type {
                K_EMPTY_STREAM => {
                    let bits = read_bits(header, num_files)?;
                    num_empty_streams = bits.len();
                    is_empty_stream = Some(bits);
                }
                K_EMPTY_FILE => {
                    if is_empty_stream.is_none() {
                        return Err(Error::other(
                            "Header format error: kEmptyStream must appear before kEmptyFile",
                        ));
                    }
                    is_empty_file = Some(read_bits(header, num_empty_streams)?);
                }
                K_ANTI => {
                    if is_empty_stream.is_none() {
                        return Err(Error::other(
                            "Header format error: kEmptyStream must appear before kEmptyFile",
                        ));
                    }
                    is_anti = Some(read_bits(header, num_empty_streams)?);
                }
                K_NAME => {
                    let external = header.read_u8()?;
                    if external != 0 {
                        return Err(Error::other("Not implemented:external != 0"));
                    }
                    // A zero `size` would underflow `size - 1`; reject it explicitly.
                    if size == 0 || (size - 1) & 1 != 0 {
                        return Err(Error::other("file names length invalid"));
                    }

                    let size = bounded_count(
                        size,
                        limit,
                        "file names length exceeds the available input",
                    )?;
                    // let mut names = vec![0u8; size - 1];
                    // header.read_exact(&mut names)?;
                    let names_reader = NamesReader::new(header, size - 1);

                    let mut next_file = 0;
                    for s in names_reader {
                        // The names blob is an independent length, so it can yield more
                        // names than `num_files`. Bail with an error instead of letting
                        // `files[next_file]` panic with an out-of-bounds index.
                        if next_file >= files.len() {
                            return Err(Error::other("Error parsing file names"));
                        }
                        files[next_file].name = s?;
                        next_file += 1;
                    }

                    if next_file != files.len() {
                        return Err(Error::other("Error parsing file names"));
                    }
                }
                K_C_TIME => {
                    let times_defined = read_all_or_bits(header, num_files)?;
                    let external = header.read_u8()?;
                    if external != 0 {
                        return Err(Error::ExternalUnsupported);
                    }
                    for (i, file) in files.iter_mut().enumerate() {
                        file.has_creation_date = times_defined.contains(i);
                        if file.has_creation_date {
                            file.creation_date = header.read_u64()?.into();
                        }
                    }
                }
                K_A_TIME => {
                    let times_defined = read_all_or_bits(header, num_files)?;
                    let external = header.read_u8()?;
                    if external != 0 {
                        return Err(Error::ExternalUnsupported);
                    }
                    for (i, file) in files.iter_mut().enumerate() {
                        file.has_access_date = times_defined.contains(i);
                        if file.has_access_date {
                            file.access_date = header.read_u64()?.into();
                        }
                    }
                }
                K_M_TIME => {
                    let times_defined = read_all_or_bits(header, num_files)?;
                    let external = header.read_u8()?;
                    if external != 0 {
                        return Err(Error::ExternalUnsupported);
                    }
                    for (i, file) in files.iter_mut().enumerate() {
                        file.has_last_modified_date = times_defined.contains(i);
                        if file.has_last_modified_date {
                            file.last_modified_date = header.read_u64()?.into();
                        }
                    }
                }
                K_WIN_ATTRIBUTES => {
                    let times_defined = read_all_or_bits(header, num_files)?;
                    let external = header.read_u8()?;
                    if external != 0 {
                        return Err(Error::ExternalUnsupported);
                    }
                    for (i, file) in files.iter_mut().enumerate() {
                        file.has_windows_attributes = times_defined.contains(i);
                        if file.has_windows_attributes {
                            file.windows_attributes = header.read_u32()?;
                        }
                    }
                }
                K_START_POS => return Err(Error::other("kStartPos is unsupported, please report")),
                K_DUMMY => {
                    // Bound the skip against the buffer: an unbounded value cast to `i64`
                    // could go negative and seek backwards, re-reading the same bytes forever.
                    let skip = bounded_count(
                        size,
                        limit,
                        "files-info property size exceeds the available input",
                    )?;
                    header.seek(SeekFrom::Current(skip as i64))?;
                }
                _ => {
                    let skip = bounded_count(
                        size,
                        limit,
                        "files-info property size exceeds the available input",
                    )?;
                    header.seek(SeekFrom::Current(skip as i64))?;
                }
            }
        }

        let mut non_empty_file_counter = 0;
        let mut empty_file_counter = 0;
        for (i, file) in files.iter_mut().enumerate() {
            file.has_stream = is_empty_stream.as_ref().is_none_or(|s| !s.contains(i));
            if file.has_stream {
                let Some(sub_stream_info) = archive.sub_streams_info.as_ref() else {
                    return Err(Error::other(
                        "Archive contains file with streams but no subStreamsInfo",
                    ));
                };
                file.is_directory = false;
                file.is_anti_item = false;
                // The count of streamed files and `total_unpack_streams` are independent
                // header quantities. Reject a mismatch instead of indexing out of bounds.
                let (Some(&crc), Some(&size)) = (
                    sub_stream_info.crcs.get(non_empty_file_counter),
                    sub_stream_info.unpack_sizes.get(non_empty_file_counter),
                ) else {
                    return Err(Error::other(
                        "Archive declares more streamed files than sub-streams",
                    ));
                };
                file.has_crc = sub_stream_info.has_crc.contains(non_empty_file_counter);
                file.crc = crc;
                file.size = size;
                non_empty_file_counter += 1;
            } else {
                file.is_directory = if let Some(s) = &is_empty_file {
                    !s.contains(empty_file_counter)
                } else {
                    true
                };
                file.is_anti_item = is_anti
                    .as_ref()
                    .is_some_and(|s| s.contains(empty_file_counter));
                file.has_crc = false;
                file.size = 0;
                empty_file_counter += 1;
            }
        }
        archive.files = files;

        Self::calculate_stream_map(archive)?;
        Ok(())
    }

    fn calculate_stream_map(archive: &mut Self) -> Result<(), Error> {
        let mut stream_map = StreamMap::default();

        let mut next_block_pack_stream_index = 0;
        let num_blocks = archive.blocks.len();
        stream_map.block_first_pack_stream_index = try_vec(num_blocks, 0)?;
        for i in 0..num_blocks {
            stream_map.block_first_pack_stream_index[i] = next_block_pack_stream_index;
            // A block's pack-stream span `[first .. first + packed_streams.len())` is later
            // used to slice `pack_stream_offsets`/`pack_sizes` in `build_decode_stack{,2}`.
            // Reject a block whose span runs past the available pack streams instead of
            // panicking there.
            next_block_pack_stream_index = next_block_pack_stream_index
                .checked_add(archive.blocks[i].packed_streams.len())
                .ok_or_else(|| Error::other("pack stream index overflow"))?;
            if next_block_pack_stream_index > archive.pack_sizes.len() {
                return Err(Error::other(
                    "block references pack streams beyond the available pack sizes",
                ));
            }
        }

        // `SubStreamsInfo` is indexed by the running sub-stream count over all
        // blocks. Record each block's first index here so `build_decode_stack`
        // does not re-sum the preceding blocks every time it opens one, which
        // made extracting an archive of many non-solid blocks quadratic.
        let mut next_sub_stream_index: usize = 0;
        stream_map.block_first_sub_stream_index = try_vec(num_blocks, 0)?;
        for i in 0..num_blocks {
            stream_map.block_first_sub_stream_index[i] = next_sub_stream_index;
            next_sub_stream_index = next_sub_stream_index
                .checked_add(archive.blocks[i].num_unpack_sub_streams)
                .ok_or_else(|| Error::other("sub-stream index overflow"))?;
        }

        let mut next_pack_stream_offset: u64 = 0;
        let num_pack_sizes = archive.pack_sizes.len();
        stream_map.pack_stream_offsets = try_vec(num_pack_sizes, 0)?;
        for i in 0..num_pack_sizes {
            stream_map.pack_stream_offsets[i] = next_pack_stream_offset;
            next_pack_stream_offset = next_pack_stream_offset
                .checked_add(archive.pack_sizes[i])
                .ok_or_else(|| Error::other("pack stream offset overflow"))?;
        }

        // Files with data take the blocks' sub-streams in order; files without data may
        // stand anywhere between them (7-Zip puts them first, other writers need not).
        stream_map.block_files = try_vec(num_blocks, Vec::new())?;
        stream_map.file_block_index = try_vec(archive.files.len(), None)?;
        let mut block_index = 0;
        for i in 0..archive.files.len() {
            if !archive.files[i].has_stream {
                continue;
            }
            while block_index < num_blocks
                && stream_map.block_files[block_index].len()
                    >= archive.blocks[block_index].num_unpack_sub_streams
            {
                block_index += 1;
            }
            if block_index >= num_blocks {
                return Err(Error::other("Too few blocks in archive"));
            }
            if stream_map.block_files[block_index].is_empty() {
                // The first file of a block shows the block's packed size, as 7-Zip lists it.
                let first = stream_map.block_first_pack_stream_index[block_index];
                let count = archive.blocks[block_index].packed_streams.len();
                archive.files[i].compressed_size = archive
                    .pack_sizes
                    .get(first..first + count)
                    .ok_or_else(|| {
                        Error::other("block references a pack stream index beyond pack_sizes")
                    })?
                    .iter()
                    .sum();
            }
            stream_map.block_files[block_index].push(i);
            stream_map.file_block_index[i] = Some(block_index);
        }
        if stream_map
            .block_files
            .iter()
            .zip(&archive.blocks)
            .any(|(files, block)| files.len() != block.num_unpack_sub_streams)
        {
            return Err(Error::other(
                "block declares more sub-streams than the archive has files",
            ));
        }

        archive.stream_map = stream_map;
        Ok(())
    }

    fn read_pack_info<R: Read>(
        header: &mut R,
        archive: &mut Self,
        limit: &Limit,
    ) -> Result<(), Error> {
        archive.pack_pos = read_variable_u64(header)?;
        let num_pack_streams = bounded_count(
            read_variable_u64(header)?,
            limit,
            "num pack streams exceeds the available input",
        )?;
        limit.take(num_pack_streams, PACK_STREAM_MEMORY)?;
        let mut nid = header.read_u8()?;
        if nid == K_SIZE {
            archive.pack_sizes = try_vec(num_pack_streams, 0u64)?;
            for i in 0..archive.pack_sizes.len() {
                archive.pack_sizes[i] = read_variable_u64(header)?;
            }
            nid = header.read_u8()?;
        }

        if nid == K_CRC {
            archive.pack_crcs_defined = read_all_or_bits(header, num_pack_streams)?;
            archive.pack_crcs = try_vec(num_pack_streams, 0)?;
            for i in 0..num_pack_streams {
                if archive.pack_crcs_defined.contains(i) {
                    archive.pack_crcs[i] = u64::from(header.read_u32()?);
                }
            }
            nid = header.read_u8()?;
        }

        if nid != K_END {
            return Err(Error::BadTerminatedPackInfo(nid));
        }

        Ok(())
    }
    fn read_unpack_info<R: Read>(
        header: &mut R,
        archive: &mut Self,
        limit: &Limit,
    ) -> Result<(), Error> {
        let nid = header.read_u8()?;
        if nid != K_FOLDER {
            return Err(Error::other("Expected kFolder"));
        }
        let num_blocks = bounded_count(
            read_variable_u64(header)?,
            limit,
            "num blocks exceeds the available input",
        )?;
        limit.take(num_blocks, BLOCK_MEMORY)?;

        archive
            .blocks
            .try_reserve_exact(num_blocks)
            .map_err(|_| Error::OutOfMemory)?;
        let external = header.read_u8()?;
        if external != 0 {
            return Err(Error::ExternalUnsupported);
        }

        for _ in 0..num_blocks {
            archive.blocks.push(Self::read_block(header, limit)?);
        }

        let nid = header.read_u8()?;
        if nid != K_CODERS_UNPACK_SIZE {
            return Err(Error::other("Expected kCodersUnpackSize"));
        }

        for block in &mut archive.blocks {
            // `total_output_streams` is bounded in `read_block`, but clamp the eager
            // reservation to `limit` as well so it can never over-allocate.
            let tos = block.total_output_streams;
            block.unpack_sizes = try_with_capacity(tos.min(limit.count))?;
            for _ in 0..tos {
                block.unpack_sizes.push(read_variable_u64(header)?);
            }
        }

        let mut nid = header.read_u8()?;
        if nid == K_CRC {
            let crcs_defined = read_all_or_bits(header, num_blocks)?;
            for (i, block) in archive.blocks.iter_mut().enumerate().take(num_blocks) {
                if crcs_defined.contains(i) {
                    block.has_crc = true;
                    block.crc = u64::from(header.read_u32()?);
                } else {
                    block.has_crc = false;
                }
            }
            nid = header.read_u8()?;
        }
        if nid != K_END {
            return Err(Error::BadTerminatedUnpackInfo);
        }

        Ok(())
    }

    fn read_sub_streams_info<R: Read>(
        header: &mut R,
        archive: &mut Self,
        limit: &Limit,
    ) -> Result<(), Error> {
        for block in &mut archive.blocks {
            block.num_unpack_sub_streams = 1;
        }
        let mut total_unpack_streams = archive.blocks.len();

        let mut nid = header.read_u8()?;
        if nid == K_NUM_UNPACK_STREAM {
            total_unpack_streams = 0;
            for block in &mut archive.blocks {
                let num_streams = bounded_count(
                    read_variable_u64(header)?,
                    limit,
                    "numStreams exceeds the available input",
                )?;
                block.num_unpack_sub_streams = num_streams;
                // Each sub-stream still consumes header bytes downstream, so the running
                // total stays bounded by `limit`; reject anything larger up front.
                total_unpack_streams += num_streams;
                if total_unpack_streams > limit.count {
                    return Err(Error::other("total unpack streams exceeds available input"));
                }
            }
            nid = header.read_u8()?;
        }

        limit.take(total_unpack_streams, SUB_STREAM_MEMORY)?;
        let mut sub_streams_info = SubStreamsInfo {
            unpack_sizes: try_vec(total_unpack_streams, 0)?,
            has_crc: try_bit_set(total_unpack_streams)?,
            crcs: try_vec(total_unpack_streams, 0)?,
        };

        let mut next_unpack_stream = 0;
        for block in &archive.blocks {
            if block.num_unpack_sub_streams == 0 {
                continue;
            }
            let mut sum: u64 = 0;
            if nid == K_SIZE {
                for _i in 0..block.num_unpack_sub_streams - 1 {
                    let size = read_variable_u64(header)?;
                    sub_streams_info.unpack_sizes[next_unpack_stream] = size;
                    next_unpack_stream += 1;
                    sum = sum
                        .checked_add(size)
                        .ok_or_else(|| Error::other("sub-stream size sum overflow"))?;
                }
            }
            if sum > block.get_unpack_size() {
                return Err(Error::other(
                    "sum of unpack sizes of block exceeds total unpack size",
                ));
            }
            // Calculate the last size from the total minus the sum of N-1 sizes.
            sub_streams_info.unpack_sizes[next_unpack_stream] = block.get_unpack_size() - sum;
            next_unpack_stream += 1;
        }
        if nid == K_SIZE {
            nid = header.read_u8()?;
        }

        let mut num_digests = 0;
        for block in &archive.blocks {
            if block.num_unpack_sub_streams != 1 || !block.has_crc {
                num_digests += block.num_unpack_sub_streams;
            }
        }

        if nid == K_CRC {
            let has_missing_crc = read_all_or_bits(header, num_digests)?;
            let mut missing_crcs = try_vec(num_digests, 0)?;
            for (i, missing_crc) in missing_crcs.iter_mut().enumerate() {
                if has_missing_crc.contains(i) {
                    *missing_crc = u64::from(header.read_u32()?);
                }
            }
            let mut next_crc = 0;
            let mut next_missing_crc = 0;
            for block in &archive.blocks {
                if block.num_unpack_sub_streams == 1 && block.has_crc {
                    sub_streams_info.has_crc.insert(next_crc);
                    sub_streams_info.crcs[next_crc] = block.crc;
                    next_crc += 1;
                } else {
                    for _i in 0..block.num_unpack_sub_streams {
                        if has_missing_crc.contains(next_missing_crc) {
                            sub_streams_info.has_crc.insert(next_crc);
                        } else {
                            sub_streams_info.has_crc.remove(next_crc);
                        }
                        sub_streams_info.crcs[next_crc] = missing_crcs[next_missing_crc];
                        next_crc += 1;
                        next_missing_crc += 1;
                    }
                }
            }

            nid = header.read_u8()?;
        }

        if nid != K_END {
            return Err(Error::BadTerminatedSubStreamsInfo);
        }

        archive.sub_streams_info = Some(sub_streams_info);
        Ok(())
    }

    fn read_block<R: Read>(header: &mut R, limit: &Limit) -> Result<Block, Error> {
        let mut block = Block::default();

        let num_coders = bounded_count(
            read_variable_u64(header)?,
            limit,
            "num coders exceeds the available input",
        )?;
        if num_coders > MAX_BLOCK_CODERS {
            return Err(Error::other("Block has too many coders"));
        }
        limit.take(num_coders, size_of::<Coder>())?;
        let mut coders = try_with_capacity(num_coders)?;
        let mut total_in_streams: u64 = 0;
        let mut total_out_streams: u64 = 0;
        for _i in 0..num_coders {
            let mut coder = Coder::default();
            let bits = header.read_u8()?;
            let id_size = bits & 0xF;
            let is_simple = (bits & 0x10) == 0;
            let has_attributes = (bits & 0x20) != 0;
            let more_alternative_methods = (bits & 0x80) != 0;

            coder.id_size = id_size as usize;

            header.read_exact(coder.decompression_method_id_mut())?;
            if is_simple {
                coder.num_in_streams = 1;
                coder.num_out_streams = 1;
            } else {
                coder.num_in_streams = read_variable_u64(header)?;
                coder.num_out_streams = read_variable_u64(header)?;
                // The block keeps one unpack size for each coder. 7-Zip rejects other
                // output stream counts as well.
                if coder.num_out_streams != 1 {
                    return Err(Error::other("Coder must have exactly one output stream"));
                }
            }
            // Each stream is referenced by a bind-pair/packed-stream entry that consumes
            // header bytes, so the totals cannot legitimately exceed `limit`. The counts are
            // unbounded attacker-controlled varints, so the sums are checked: an overflowing
            // addition must be rejected rather than wrap past the bound below.
            total_in_streams = total_in_streams
                .checked_add(coder.num_in_streams)
                .ok_or_else(|| Error::other("coder stream counts exceed available input"))?;
            total_out_streams = total_out_streams
                .checked_add(coder.num_out_streams)
                .ok_or_else(|| Error::other("coder stream counts exceed available input"))?;
            if total_in_streams > limit.count as u64 || total_out_streams > limit.count as u64 {
                return Err(Error::other("coder stream counts exceed available input"));
            }
            if total_in_streams > MAX_BLOCK_IN_STREAMS {
                return Err(Error::other("Block has too many input streams"));
            }
            if has_attributes {
                let properties_size = bounded_count(
                    read_variable_u64(header)?,
                    limit,
                    "properties size exceeds the available input",
                )?;
                let mut props = try_vec(properties_size, 0u8)?;
                header.read_exact(&mut props)?;
                coder.properties = props;
            }
            coders.push(coder);
            // would need to keep looping as above:
            if more_alternative_methods {
                return Err(Error::other(
                    "Alternative methods are unsupported, please report. The reference implementation doesn't support them either.",
                ));
            }
        }
        block.coders = coders;
        let total_in_streams = total_in_streams as usize;
        let total_out_streams = total_out_streams as usize;
        block.total_input_streams = total_in_streams;
        block.total_output_streams = total_out_streams;

        if total_out_streams == 0 {
            return Err(Error::other("Total output streams can't be 0"));
        }
        let num_bind_pairs = total_out_streams - 1;
        // The decoder builds the coders behind a stream once for every use of it. 7-Zip
        // rejects a block that uses a stream twice as well.
        let mut in_stream_used = try_vec(total_in_streams, false)?;
        let mut out_stream_used = try_vec(total_out_streams, false)?;
        let mut bind_pairs = try_with_capacity(num_bind_pairs)?;
        for _ in 0..num_bind_pairs {
            let bp = BindPair {
                in_index: read_variable_u64(header)?,
                out_index: read_variable_u64(header)?,
            };
            // Bind-pair indices are later used to index fixed-size coder arrays and the
            // coder graph. Validate them at parse time so decoding cannot panic on an
            // out-of-range index.
            if bp.in_index >= total_in_streams as u64 || bp.out_index >= total_out_streams as u64 {
                return Err(Error::other("bind pair references an out-of-range stream"));
            }
            let (in_index, out_index) = (bp.in_index as usize, bp.out_index as usize);
            if in_stream_used[in_index] || out_stream_used[out_index] {
                return Err(Error::other("bind pair references a stream used before"));
            }
            in_stream_used[in_index] = true;
            out_stream_used[out_index] = true;
            bind_pairs.push(bp);
        }
        block.bind_pairs = bind_pairs;

        if total_in_streams < num_bind_pairs {
            return Err(Error::other(
                "Total input streams can't be less than the number of bind pairs",
            ));
        }
        let num_packed_streams = total_in_streams - num_bind_pairs;
        // Decoding a block reads its first packed stream.
        if num_packed_streams == 0 {
            return Err(Error::other("Block has no packed streams"));
        }
        let mut packed_streams = try_vec(num_packed_streams, 0)?;
        if num_packed_streams == 1 {
            let mut index = u64::MAX;
            for i in 0..total_in_streams {
                if block.find_bind_pair_for_in_stream(i as u64).is_none() {
                    index = i as u64;
                    break;
                }
            }
            if index == u64::MAX {
                return Err(Error::other("Couldn't find stream's bind pair index"));
            }
            packed_streams[0] = index;
        } else {
            for packed_stream in &mut packed_streams {
                let index = read_variable_u64(header)?;
                if index >= total_in_streams as u64 || in_stream_used[index as usize] {
                    return Err(Error::other(
                        "packed stream references an out-of-range or used stream",
                    ));
                }
                in_stream_used[index as usize] = true;
                *packed_stream = index;
            }
        }
        block.packed_streams = packed_streams;

        Ok(block)
    }
}

/// What a file named in the header takes in memory: its entry, its name's allocation, its
/// place in the stream map, and what the caller keeps of it (cash's `7z` 500 bytes in all).
const FILE_MEMORY: usize = 4 * size_of::<ArchiveEntry>();

/// What a block takes, its coders apart: itself, the four small vectors it holds, and its
/// places in the stream map.
const BLOCK_MEMORY: usize = 2 * size_of::<Block>();

/// What a packed stream takes: its size, its CRC and its offset, and a CRC's flag.
const PACK_STREAM_MEMORY: usize = 3 * size_of::<u64>() + 1;

/// What a sub-stream takes: its size and its CRC, twice while read, and a CRC's flag.
const SUB_STREAM_MEMORY: usize = 3 * size_of::<u64>() + 1;

/// What a header may declare: how many of anything, and how much memory all of it may take.
struct Limit {
    /// The bytes of the header: see [`bounded_count`].
    count: usize,
    /// The bytes of memory left of what the caller allowed.
    memory: Cell<u64>,
}

impl Limit {
    const fn new(count: usize, memory: u64) -> Self {
        Self {
            count,
            memory: Cell::new(memory),
        }
    }

    /// Takes the memory of `count` things of `size` bytes each, before they are allocated.
    fn take(&self, count: usize, size: usize) -> Result<(), Error> {
        let wanted = (count as u64).saturating_mul(size as u64);
        let left = self
            .memory
            .get()
            .checked_sub(wanted)
            .ok_or(Error::OutOfMemory)?;
        self.memory.set(left);
        Ok(())
    }
}

/// Validates an attacker-controlled count/size decoded from the header against an upper
/// bound derived from the input (the number of bytes in the header buffer).
///
/// Every counted element (a file, pack stream, coder, sub-stream, name byte, ...) consumes
/// at least one header byte downstream, so a legitimate count can never exceed the buffer
/// length. Rejecting anything larger stops a tiny archive from declaring a huge count and
/// forcing an out-of-memory allocation, without rejecting any valid archive.
///
/// The `error` message is static. Memory can be exhausted when the count is rejected, and an
/// error must not allocate.
#[inline]
fn bounded_count(value: u64, limit: &Limit, error: &'static str) -> Result<usize, Error> {
    if value > limit.count as u64 {
        return Err(Error::other(error));
    }
    Ok(value as usize)
}

/// Allocates an empty vector with room for `capacity` entries for a count from the archive
/// header. Returns an error when the entries exceed the address space or the allocator fails.
///
/// The allocation errors of the reader carry static messages. Memory can be exhausted when
/// they occur, and an error must not allocate.
fn try_with_capacity<T>(capacity: usize) -> Result<Vec<T>, Error> {
    let mut vec = Vec::new();
    vec.try_reserve_exact(capacity)
        .map_err(|_| Error::OutOfMemory)?;
    Ok(vec)
}

/// Allocates `len` copies of `value` for a count from the archive header. Returns an error
/// when the entries exceed the address space or the allocator fails.
fn try_vec<T: Clone>(len: usize, value: T) -> Result<Vec<T>, Error> {
    let mut vec = try_with_capacity(len)?;
    vec.resize(len, value);
    Ok(vec)
}

/// Allocates a bit set of `bit_count` bits for a count from the archive header. Returns an
/// error when the bits exceed the address space or the allocator fails.
fn try_bit_set(bit_count: usize) -> Result<BitSet, Error> {
    BitSet::try_with_capacity(bit_count).map_err(|_| Error::OutOfMemory)
}

fn read_variable_u64<R: Read>(reader: &mut R) -> io::Result<u64> {
    let first = u64::from(reader.read_u8()?);
    let mut mask = 0x80_u64;
    let mut value = 0;
    for i in 0..8 {
        if (first & mask) == 0 {
            return Ok(value | ((first & (mask - 1)) << (8 * i)));
        }
        let b = u64::from(reader.read_u8()?);
        value |= b << (8 * i);
        mask >>= 1;
    }
    Ok(value)
}

fn read_all_or_bits<R: Read>(header: &mut R, size: usize) -> Result<BitSet, Error> {
    let all = header.read_u8()?;
    if all != 0 {
        let mut bits = try_bit_set(size)?;
        for i in 0..size {
            bits.insert(i);
        }
        Ok(bits)
    } else {
        read_bits(header, size)
    }
}

fn read_bits<R: Read>(header: &mut R, size: usize) -> Result<BitSet, Error> {
    let mut bits = try_bit_set(size)?;
    let mut mask = 0u32;
    let mut cache = 0u32;
    for i in 0..size {
        if mask == 0 {
            mask = 0x80;
            cache = u32::from(header.read_u8()?);
        }
        if (cache & mask) != 0 {
            bits.insert(i);
        }
        mask >>= 1;
    }
    Ok(bits)
}

struct NamesReader<'a, R: Read> {
    max_bytes: usize,
    read_bytes: usize,
    cache: Vec<u16>,
    reader: &'a mut R,
}

impl<'a, R: Read> NamesReader<'a, R> {
    const fn new(reader: &'a mut R, max_bytes: usize) -> Self {
        Self {
            max_bytes,
            reader,
            read_bytes: 0,
            cache: Vec::new(),
        }
    }
}

impl<R: Read> Iterator for NamesReader<'_, R> {
    type Item = Result<String, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.max_bytes <= self.read_bytes {
            return None;
        }
        self.cache.clear();
        let mut buf = [0; 2];
        while self.read_bytes < self.max_bytes {
            let r = self.reader.read_exact(&mut buf);
            self.read_bytes += 2;
            if let Err(e) = r {
                return Some(Err(e.into()));
            }
            let u = u16::from_le_bytes(buf);
            if u == 0 {
                break;
            }
            // A name can be as long as the header. Grow the buffer with fallible allocation.
            if self.cache.len() == self.cache.capacity()
                && self.cache.try_reserve(self.cache.len().max(16)).is_err()
            {
                return Some(Err(Error::OutOfMemory));
            }
            self.cache.push(u);
        }

        Some(utf16_to_string(&self.cache))
    }
}

/// Decodes a UTF-16 name. The name is allocated with fallible allocation at its exact length.
fn utf16_to_string(units: &[u16]) -> Result<String, Error> {
    let mut len = 0;
    for c in char::decode_utf16(units.iter().copied()) {
        len += c
            .map_err(|_| Error::other("entry name is invalid UTF-16"))?
            .len_utf8();
    }
    let mut name = String::new();
    name.try_reserve_exact(len)
        .map_err(|_| Error::OutOfMemory)?;
    name.extend(char::decode_utf16(units.iter().copied()).flatten());
    Ok(name)
}

/// Reads a 7z archive file.
pub struct ArchiveReader<R: Read + Seek> {
    source: R,
    archive: Archive,
    password: Password,
    thread_count: u32,
}

impl ArchiveReader<File> {
    /// Opens a 7z archive file at the given `path` and creates a [`ArchiveReader`] to read it.
    #[inline]
    pub fn open(path: impl AsRef<std::path::Path>, password: Password) -> Result<Self, Error> {
        let file = File::open(path.as_ref())
            .map_err(|e| Error::file_open(e, path.as_ref().to_string_lossy().to_string()))?;
        Self::new(file, password)
    }
}

impl<R: Read + Seek> ArchiveReader<R> {
    /// Creates a [`ArchiveReader`] to read a 7z archive file from the given `source` reader.
    #[inline]
    pub fn new(mut source: R, password: Password) -> Result<Self, Error> {
        let archive = Archive::read(&mut source, &password)?;
        Ok(Self::from_archive(archive, source, password))
    }

    /// Creates an [`ArchiveReader`] from an archive already read from `source`.
    #[inline]
    pub const fn from_archive(archive: Archive, source: R, password: Password) -> Self {
        Self {
            source,
            archive,
            password,
            thread_count: 1,
        }
    }

    /// Sets the number of threads LZMA2 may decode with (one unless set, as 7-Zip's
    /// `-mmt` asks).
    pub fn set_thread_count(&mut self, thread_count: u32) {
        self.thread_count = thread_count.clamp(1, 256);
    }

    /// The password encrypted blocks are read with from now on.
    pub fn set_password(&mut self, password: Password) {
        self.password = password;
    }

    /// Returns a reference to the underlying [`Archive`] structure.
    #[inline]
    pub const fn archive(&self) -> &Archive {
        &self.archive
    }

    /// The source the archive is read from, given back.
    pub fn into_inner(self) -> R {
        self.source
    }

    /// Copies a block's packed streams to `out` as they are, for an archive written anew
    /// around them; returns their sizes.
    pub fn copy_packed(&mut self, block_index: usize, out: &mut dyn Write) -> io::Result<Vec<u64>> {
        let archive = &self.archive;
        let block = archive
            .blocks
            .get(block_index)
            .ok_or_else(|| io::Error::other("no such block"))?;
        let first = archive.stream_map.block_first_pack_stream_index[block_index];
        let mut sizes = Vec::with_capacity(block.packed_streams.len());
        for pack in first..first + block.packed_streams.len() {
            let start = SIGNATURE_HEADER_SIZE
                + archive.pack_pos
                + archive.stream_map.pack_stream_offsets[pack];
            let size = archive.pack_sizes[pack];
            self.source.seek(SeekFrom::Start(start))?;
            let copied = io::copy(&mut (&mut self.source).take(size), out)?;
            if copied != size {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            sizes.push(size);
        }
        Ok(sizes)
    }

    fn build_decode_stack<'r>(
        source: &'r mut R,
        archive: &Archive,
        block_index: usize,
        password: &Password,
        thread_count: u32,
    ) -> Result<(Box<dyn Read + 'r>, usize), Error> {
        let block = &archive.blocks[block_index];
        if block.total_input_streams > block.total_output_streams {
            return Self::build_decode_stack2(source, archive, block_index, password, thread_count);
        }
        let first_pack_stream_index = archive.stream_map.block_first_pack_stream_index[block_index];
        let block_offset = SIGNATURE_HEADER_SIZE
            .checked_add(archive.pack_pos)
            .and_then(|v| {
                v.checked_add(archive.stream_map.pack_stream_offsets[first_pack_stream_index])
            })
            .ok_or_else(|| Error::other("block offset out of range"))?;

        let (mut has_crc, mut crc) = (block.has_crc, block.crc);

        // Single stream blocks might have it's CRC stored in the single substream information.
        if !has_crc
            && block.num_unpack_sub_streams == 1
            && let Some(sub_streams_info) = archive.sub_streams_info.as_ref()
        {
            let substream_index = archive.stream_map.block_first_sub_stream_index[block_index];

            // Only when there is a single stream, we can use it's CRC to verify the compressed block data.
            // Multiple streams would contain the CRC of the compressed data for each file in the block.
            if sub_streams_info.has_crc.contains(substream_index) {
                has_crc = true;
                crc = sub_streams_info.crcs[substream_index];
            }
        }

        source.seek(SeekFrom::Start(block_offset))?;
        let pack_size = archive.pack_sizes[first_pack_stream_index] as usize;

        let mut decoder: Box<dyn Read> = Box::new(BoundedReader::new(source, pack_size));
        let block = &archive.blocks[block_index];
        for (index, coder) in block.ordered_coder_iter() {
            if coder.num_in_streams != 1 || coder.num_out_streams != 1 {
                return Err(Error::unsupported(
                    "Multi input/output stream coders are not supported",
                ));
            }
            let next = add_decoder(
                decoder,
                block.get_unpack_size_at_index(index) as usize,
                coder,
                password,
                MAX_MEM_LIMIT_KB,
                thread_count,
            )?;
            decoder = Box::new(next);
        }
        if has_crc {
            decoder = Box::new(Crc32VerifyingReader::new(
                decoder,
                block.get_unpack_size() as usize,
                crc,
            ));
        }

        Ok((decoder, pack_size))
    }

    fn build_decode_stack2<'r>(
        source: &'r mut R,
        archive: &Archive,
        block_index: usize,
        password: &Password,
        thread_count: u32,
    ) -> Result<(Box<dyn Read + 'r>, usize), Error> {
        const MAX_CODER_COUNT: usize = 32;
        let block = &archive.blocks[block_index];
        if block.coders.len() > MAX_CODER_COUNT {
            return Err(Error::unsupported("Block has too many coders"));
        }

        if block.total_input_streams <= block.total_output_streams {
            return Err(Error::other("a block of several packed streams expected"));
        }
        let shared_source = Rc::new(RefCell::new(source));
        let first_pack_stream_index = archive.stream_map.block_first_pack_stream_index[block_index];
        let start_pos = SIGNATURE_HEADER_SIZE
            .checked_add(archive.pack_pos)
            .ok_or_else(|| Error::other("pack position out of range"))?;
        let offsets = &archive.stream_map.pack_stream_offsets[first_pack_stream_index..];

        let mut sources = Vec::with_capacity(block.packed_streams.len());

        for (i, offset) in offsets[..block.packed_streams.len()].iter().enumerate() {
            let pack_pos = start_pos
                .checked_add(*offset)
                .ok_or_else(|| Error::other("pack stream offset out of range"))?;
            let pack_size = archive.pack_sizes[first_pack_stream_index + i];
            let pack_end = pack_pos
                .checked_add(pack_size)
                .ok_or_else(|| Error::other("pack stream size out of range"))?;

            let pack_reader =
                SharedBoundedReader::new(Rc::clone(&shared_source), (pack_pos, pack_end));

            sources.push(pack_reader);
        }

        let mut coder_to_stream_map = [usize::MAX; MAX_CODER_COUNT];

        let mut si = 0;
        for (i, coder) in block.coders.iter().enumerate() {
            coder_to_stream_map[i] = si;
            si += coder.num_in_streams as usize;
        }

        let main_coder_index = {
            let mut coder_used = [false; MAX_CODER_COUNT];
            for bp in &block.bind_pairs {
                // `out_index` is validated `< total_output_streams` at parse time, but the
                // `coder_used` array indexes coders (max `MAX_CODER_COUNT`); reject an
                // index that would fall outside it instead of panicking.
                let out_index = bp.out_index as usize;
                if out_index >= block.coders.len() {
                    return Err(Error::other("bind pair out index exceeds coder count"));
                }
                coder_used[out_index] = true;
            }
            let mut mci = 0;
            for (i, used) in coder_used[..block.coders.len()].iter().enumerate() {
                if !used {
                    mci = i;
                    break;
                }
            }
            mci
        };

        // Build the decoder for the folder's final output by resolving the main coder's
        // output stream. `get_in_stream2` recursively wires up the whole coder graph,
        // so this also handles single-input filters (e.g. Delta) layered on top of a
        // BCJ2 coder's output, not just a bare BCJ2 main coder.
        let mut decoder = Self::get_in_stream2(
            block,
            &sources,
            &coder_to_stream_map,
            password,
            main_coder_index,
            0,
            thread_count,
        )?;
        if block.has_crc {
            decoder = Box::new(Crc32VerifyingReader::new(
                decoder,
                block.get_unpack_size() as usize,
                block.crc,
            ));
        }
        Ok((
            decoder,
            archive.pack_sizes[first_pack_stream_index] as usize,
        ))
    }

    fn get_in_stream<'r>(
        block: &Block,
        sources: &[SharedBoundedReader<'r, R>],
        coder_to_stream_map: &[usize],
        password: &Password,
        in_stream_index: usize,
        depth: usize,
        thread_count: u32,
    ) -> Result<Box<dyn Read + 'r>, Error>
    where
        R: 'r,
    {
        let index = block
            .packed_streams
            .iter()
            .position(|&i| i == in_stream_index as u64);
        if let Some(index) = index {
            return Ok(Box::new(sources[index].clone()));
        }

        let bp = block
            .find_bind_pair_for_in_stream(in_stream_index as u64)
            .ok_or_else(|| Error::other("Couldn't find bind pair for stream"))?;
        let index = bp.out_index as usize;

        Self::get_in_stream2(
            block,
            sources,
            coder_to_stream_map,
            password,
            index,
            depth,
            thread_count,
        )
    }

    fn get_in_stream2<'r>(
        block: &Block,
        sources: &[SharedBoundedReader<'r, R>],
        coder_to_stream_map: &[usize],
        password: &Password,
        in_stream_index: usize,
        depth: usize,
        thread_count: u32,
    ) -> Result<Box<dyn Read + 'r>, Error>
    where
        R: 'r,
    {
        // Each coder is visited at most once in an acyclic graph, so a traversal deeper
        // than the coder count means the bind pairs form a cycle. Bail out instead of
        // recursing until the stack overflows (an uncatchable abort).
        if depth > block.coders.len() {
            return Err(Error::other("cyclic coder bind-pair graph"));
        }
        let (Some(coder), Some(&start_index)) = (
            block.coders.get(in_stream_index),
            coder_to_stream_map.get(in_stream_index),
        ) else {
            return Err(Error::other("in_stream_index out of range"));
        };
        if start_index == usize::MAX {
            return Err(Error::other("in_stream_index out of range"));
        }
        let uncompressed_len = *block
            .unpack_sizes
            .get(in_stream_index)
            .ok_or_else(|| Error::other("in_stream_index out of range"))?
            as usize;
        if coder.num_in_streams == 1 {
            let input = Self::get_in_stream(
                block,
                sources,
                coder_to_stream_map,
                password,
                start_index,
                depth + 1,
                thread_count,
            )?;

            let decoder = add_decoder(
                input,
                uncompressed_len,
                coder,
                password,
                MAX_MEM_LIMIT_KB,
                thread_count,
            )?;
            return Ok(Box::new(decoder));
        }

        // BCJ2 is the only multi-input coder we support. It takes four input streams
        // (main, call, jump and range-coder) and produces a single output stream.
        if coder.encoder_method_id() == EncoderMethod::ID_BCJ2 {
            let num_in_streams = coder.num_in_streams as usize;
            // The BCJ2 decoder indexes exactly four input streams; reject a malformed count
            // up front instead of handing a short/long input list to the upstream decoder.
            if num_in_streams != 4 {
                return Err(Error::other(
                    "BCJ2 coder must declare exactly four input streams",
                ));
            }
            let mut inputs: Vec<Box<dyn Read>> = Vec::with_capacity(num_in_streams);
            for i in start_index..start_index + num_in_streams {
                inputs.push(Self::get_in_stream(
                    block,
                    sources,
                    coder_to_stream_map,
                    password,
                    i,
                    depth + 1,
                    thread_count,
                )?);
            }
            return Ok(Box::new(Bcj2Reader::new(inputs, uncompressed_len as u64)));
        }

        Err(Error::unsupported("Unsupported multi-input coder"))
    }

    /// Reads the entries in the archive's order, handing `each` those `wanted` says,
    /// each with its data; returns early when `each` says `false`.
    ///
    /// A block is decoded only when it holds a wanted entry, from its start and up to its
    /// last wanted entry: the entries before a wanted one in a solid block are decoded and
    /// passed over, those after the last are not decoded. What goes wrong with an
    /// entry's data is the entry's [`Problem`], not an error here.
    pub fn for_each_entries<E>(
        &mut self,
        wanted: &dyn Fn(usize) -> bool,
        mut each: impl FnMut(usize, &ArchiveEntry, &mut EntryReader<'_>) -> Result<bool, E>,
    ) -> Result<(), E> {
        let Self {
            source,
            archive,
            password,
            thread_count,
        } = self;
        let archive: &Archive = archive;
        // Each block's last wanted entry: what comes after it is not decoded.
        let mut last_wanted: Vec<Option<usize>> = vec![None; archive.blocks.len()];
        for (index, block) in archive.stream_map.file_block_index.iter().enumerate() {
            if let Some(block) = block
                && wanted(index)
            {
                last_wanted[*block] = Some(index);
            }
        }
        let files = &archive.files;
        let mut index = 0;
        while index < files.len() {
            let Some(block_index) = archive.stream_map.file_block_index[index] else {
                if wanted(index) && !each(index, &files[index], &mut EntryReader::empty())? {
                    return Ok(());
                }
                index += 1;
                continue;
            };
            let Some(last) = last_wanted[block_index] else {
                index += 1;
                continue;
            };
            let encrypted = archive.blocks[block_index].is_encrypted();
            let mut state =
                Self::build_decode_stack(source, archive, block_index, password, *thread_count)
                    .map(|(reader, _)| reader)
                    .map_err(|e| Problem::of_error(&e));
            // The block's entries, with any entry without data standing between them.
            while index < files.len() {
                let entry = &files[index];
                match archive.stream_map.file_block_index[index] {
                    None => {
                        if wanted(index) && !each(index, entry, &mut EntryReader::empty())? {
                            return Ok(());
                        }
                    }
                    Some(b) if b == block_index && index > last => {}
                    Some(b) if b == block_index => {
                        let crc = entry.has_crc.then_some(entry.crc as u32);
                        let mut reader = match &mut state {
                            Ok(stream) => {
                                EntryReader::new(Some(&mut **stream), entry.size, crc, encrypted)
                            }
                            Err(problem) => EntryReader::failed(*problem, encrypted),
                        };
                        let go_on = !wanted(index) || each(index, entry, &mut reader)?;
                        let outcome = reader.finish();
                        if let Err(problem) = outcome
                            && problem != Problem::Crc
                            && state.is_ok()
                        {
                            // The rest of the block no longer lines up with its entries.
                            state = Err(problem);
                        }
                        if !go_on {
                            return Ok(());
                        }
                    }
                    Some(_) => break,
                }
                index += 1;
            }
        }
        Ok(())
    }
}

/// What went wrong with an entry's data, in 7-Zip's kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// A method or filter cash cannot decode.
    UnsupportedMethod,
    /// The data cannot be decoded.
    Data,
    /// The data decoded, but its CRC is not the one stored.
    Crc,
    /// The data ends before the size stored.
    UnexpectedEnd,
    /// The data is encrypted and no password was given.
    PasswordNeeded,
    /// More follows the data where the format says it ends (7-Zip's
    /// `kDataAfterEnd`, for the formats of one stream).
    DataAfterEnd,
    /// The password given does not open the data (zip's check byte).
    WrongPassword,
}

impl Problem {
    fn of_error(error: &Error) -> Self {
        match error {
            Error::UnsupportedCompressionMethod(_) | Error::Unsupported(_) => {
                Self::UnsupportedMethod
            }
            Error::PasswordRequired => Self::PasswordNeeded,
            Error::ChecksumVerificationFailed => Self::Crc,
            Error::Io(e, _) | Error::MaybeBadPassword(e) => Self::of_io(e),
            _ => Self::Data,
        }
    }

    fn of_io(error: &io::Error) -> Self {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            return Self::UnexpectedEnd;
        }
        match error.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
            Some(inner) => Self::of_error(inner),
            None => Self::Data,
        }
    }
}

/// One entry's data, read from its block: no more than its size, checked against its
/// CRC once all of it has been read.
pub struct EntryReader<'a> {
    source: Option<&'a mut dyn Read>,
    remaining: u64,
    crc: Option<u32>,
    hasher: Hasher,
    encrypted: bool,
    outcome: Option<Result<(), Problem>>,
}

impl<'a> EntryReader<'a> {
    fn new(source: Option<&'a mut dyn Read>, size: u64, crc: Option<u32>, encrypted: bool) -> Self {
        Self {
            source,
            remaining: size,
            crc,
            hasher: Hasher::new(),
            encrypted,
            outcome: None,
        }
    }

    fn empty() -> Self {
        Self::new(None, 0, None, false)
    }

    fn failed(problem: Problem, encrypted: bool) -> Self {
        let mut reader = Self::new(None, 0, None, encrypted);
        reader.outcome = Some(Err(problem));
        reader
    }

    /// Whether the entry's block is encrypted, which 7-Zip names in its data errors
    /// ("Wrong password?").
    pub const fn is_encrypted(&self) -> bool {
        self.encrypted
    }

    /// Reads what is left of the entry, unseen, and says whether all of it was there and
    /// matched its CRC.
    pub fn finish(&mut self) -> Result<(), Problem> {
        if let Some(outcome) = self.outcome {
            return outcome;
        }
        let mut buf = [0u8; 16 * 1024];
        while self.outcome.is_none() {
            if self.read(&mut buf).is_err() || self.remaining == 0 {
                break;
            }
        }
        self.outcome.unwrap_or(Ok(()))
    }

    fn settle(&mut self) {
        let crc = std::mem::replace(&mut self.hasher, Hasher::new()).finalize();
        self.outcome = Some(match self.crc {
            Some(expected) if expected != crc => Err(Problem::Crc),
            _ => Ok(()),
        });
    }
}

impl Read for EntryReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(Err(problem)) = self.outcome {
            return Err(io::Error::other(format!("{problem:?}")));
        }
        if self.remaining == 0 {
            if self.outcome.is_none() {
                self.settle();
                if let Some(Err(problem)) = self.outcome {
                    return Err(io::Error::other(format!("{problem:?}")));
                }
            }
            return Ok(0);
        }
        let Some(source) = self.source.as_mut() else {
            self.outcome = Some(Err(Problem::UnexpectedEnd));
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        };
        let want = buf
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        match source.read(&mut buf[..want]) {
            Ok(0) => {
                self.outcome = Some(Err(Problem::UnexpectedEnd));
                Err(io::Error::from(io::ErrorKind::UnexpectedEof))
            }
            Ok(n) => {
                self.hasher.update(&buf[..n]);
                self.remaining -= n as u64;
                if self.remaining == 0 {
                    self.settle();
                    if let Some(Err(problem)) = self.outcome {
                        return Err(io::Error::other(format!("{problem:?}")));
                    }
                }
                Ok(n)
            }
            Err(e) => {
                let problem = Problem::of_io(&e);
                self.outcome = Some(Err(problem));
                Err(e)
            }
        }
    }
}
