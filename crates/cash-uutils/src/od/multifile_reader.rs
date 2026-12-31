// This file is part of the uutils coreutils package.
//
// For the full copyright and license information, please view the LICENSE
// file that was distributed with this source code.

// spell-checker:ignore (ToDO) multifile curr fnames fname xfrd fillloop mockstream

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::rc::Rc;

use uucore::{display::Quotable, error::strip_errno, show_error};

use crate::messages::translate;
use crate::od::MESSAGES;

/// Buffer size used when skipping bytes by reading and discarding them.
const SKIP_BUFFER_SIZE: usize = 16 * 1024;

pub enum InputSource<'a> {
    FileName(&'a OsStr),
    Stdin,
}

/// The file currently being read. A real `File` is kept as a concrete handle so
/// that `skip` can `fstat`/`seek` it; anything else (stdin, an in-memory stream)
/// can only be advanced by reading.
enum CurrentReader {
    File(File),
    Stdin(io::Stdin),
}

impl io::Read for CurrentReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(f) => f.read(buf),
            Self::Stdin(r) => r.read(buf),
        }
    }
}

// MultifileReader - concatenate all our input, file or stdin.
pub struct MultifileReader<'a> {
    ni: Vec<InputSource<'a>>,
    curr_file: Option<CurrentReader>,
    any_err: bool,
    file_name: Option<&'a OsStr>,
    /// cash: how many bytes `read` has given.
    position: u64,
    /// cash: the errors met and not said yet.
    errors: ReadErrors,
}

/// The errors of files that could not be opened or read, in order, each with the number of
/// bytes read before it, until they are said.
///
/// cash: the files are read some kilobytes ahead of the lines printed, so an error said
/// where it was met came before lines of the files ahead of it. It is kept, and the
/// printing side says it once it has printed every full line of the bytes before it, as
/// GNU's `od` does, which reads one line at a time.
#[derive(Clone, Default)]
pub struct ReadErrors(Rc<RefCell<VecDeque<(u64, String)>>>);

impl ReadErrors {
    fn push(&self, position: u64, message: String) {
        self.0.borrow_mut().push_back((position, message));
    }

    /// Says the errors met before the byte `end` was read, or every one for `None`, with
    /// what `writer` holds written out first.
    pub fn say_before(&self, end: Option<u64>, writer: &mut impl io::Write) {
        loop {
            let due = self
                .0
                .borrow_mut()
                .pop_front_if(|(position, _)| end.is_none_or(|end| *position < end));
            let Some((_, message)) = due else {
                return;
            };
            // An output that cannot be written is an error at the next write to it.
            let _ = writer.flush();
            show_error!("{message}");
        }
    }
}

pub trait HasError {
    fn has_error(&self) -> bool;
}

impl MultifileReader<'_> {
    pub fn new(fnames: Vec<InputSource>) -> MultifileReader {
        let mut mf = MultifileReader {
            ni: fnames,
            curr_file: None, // normally this means done; call next_file()
            any_err: false,
            file_name: None,
            position: 0,
            errors: ReadErrors::default(),
        };
        mf.next_file(0);
        mf
    }

    /// The errors met in reading, for the side that prints to say.
    pub fn errors(&self) -> ReadErrors {
        self.errors.clone()
    }

    /// Moves on to the next file that opens; `position` bytes were read before it.
    fn next_file(&mut self, position: u64) {
        // loop retries with subsequent files if err - normally 'loops' once
        loop {
            if self.ni.is_empty() {
                self.curr_file = None;
                break;
            }
            match self.ni.remove(0) {
                InputSource::Stdin => {
                    // The buffering up the stack is aware of the `-N` limit; standard
                    // input's own here is not.
                    self.curr_file = Some(CurrentReader::Stdin(io::stdin()));
                    break;
                }
                InputSource::FileName(fname) => {
                    match File::open(fname) {
                        Ok(f) => {
                            self.file_name = Some(fname);
                            // No need to wrap `f` in a BufReader - buffered reading is taken care
                            // of elsewhere.
                            self.curr_file = Some(CurrentReader::File(f));
                            break;
                        }
                        Err(e) => {
                            // If any file can't be opened,
                            // print an error at the time that the file is needed,
                            // then move to the next file
                            let error_msg = match e.kind() {
                                io::ErrorKind::NotFound => "No such file or directory",
                                _ => &strip_errno(&e),
                            };
                            self.errors.push(
                                position,
                                format!("{}: {error_msg}", fname.maybe_quote().external(true)),
                            );
                            self.any_err = true;
                        }
                    }
                }
            }
        }
    }

    /// Skip `n_skip` bytes from the start of the combined input.
    ///
    /// The bytes are read and discarded. Skipping past the end of the whole
    /// input is an error, matching GNU `od`.
    pub fn skip(&mut self, mut n_skip: u64) -> io::Result<()> {
        while n_skip > 0 {
            let Some(curr) = self.curr_file.as_mut() else {
                break;
            };
            n_skip = skip_in_file(curr, n_skip)?;
            if n_skip == 0 {
                break;
            }
            // Current file is exhausted; continue skipping in the next one.
            self.next_file(0);
        }

        if n_skip > 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                translate!("od-error-skip-past-end"),
            ));
        }
        Ok(())
    }
}

/// Skip up to `n_skip` bytes within a single file. Returns the number of bytes
/// that still need to be skipped (0 if the skip landed inside this file, or
/// the remainder if the file ended first).
fn skip_in_file(curr: &mut CurrentReader, n_skip: u64) -> io::Result<u64> {
    Ok(n_skip - uucore::io::read_and_discard(curr, n_skip, SKIP_BUFFER_SIZE)?)
}

impl io::Read for MultifileReader<'_> {
    /// Fill buf with bytes read from the list of files
    /// Returns `Ok(<number of bytes read>)`
    /// Handles io errors itself, thus always returns OK
    /// Fills the provided buffer completely, unless it has run out of input.
    /// If any call returns short (`< buf.len()`), all subsequent calls will return Ok<0>
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut xfrd = 0;
        // while buffer we are filling is not full.. May go through several files.
        'fillloop: while xfrd < buf.len() {
            match self.curr_file {
                None => break,
                Some(ref mut curr_file) => {
                    loop {
                        // stdin may return on 'return' (enter), even though the buffer isn't full.
                        xfrd += match curr_file.read(&mut buf[xfrd..]) {
                            Ok(0) => break,
                            Ok(n) => n,
                            Err(e) => {
                                self.errors.push(
                                    self.position + xfrd as u64,
                                    format!(
                                        "{}: {}",
                                        self.file_name
                                            .unwrap_or(OsStr::new("I/O"))
                                            .maybe_quote()
                                            .external(true),
                                        strip_errno(&e)
                                    ),
                                );
                                self.any_err = true;
                                break;
                            }
                        };
                        if xfrd == buf.len() {
                            // transferred all that was asked for.
                            break 'fillloop;
                        }
                    }
                }
            }
            self.next_file(self.position + xfrd as u64);
        }
        self.position += xfrd as u64;
        Ok(xfrd)
    }
}

impl HasError for MultifileReader<'_> {
    fn has_error(&self) -> bool {
        self.any_err
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write as _};
    use tempfile::NamedTempFile;

    #[test]
    fn test_multi_file_reader_one_read() {
        let mut file1 = NamedTempFile::new().unwrap();
        file1.write_all(b"abcd").unwrap();
        let path1 = file1.path().as_os_str();

        let mut file2 = NamedTempFile::new().unwrap();
        file2.write_all(b"ABCD").unwrap();
        let path2 = file2.path().as_os_str();

        let inputs = vec![InputSource::FileName(path1), InputSource::FileName(path2)];
        let mut v = [0; 10];

        let mut sut = MultifileReader::new(inputs);

        assert_eq!(sut.read(v.as_mut()).unwrap(), 8);
        assert_eq!(v, [0x61, 0x62, 0x63, 0x64, 0x41, 0x42, 0x43, 0x44, 0, 0]);
        assert_eq!(sut.read(v.as_mut()).unwrap(), 0);
    }

    #[test]
    fn test_multi_file_reader_two_reads() {
        let mut file1 = NamedTempFile::new().unwrap();
        file1.write_all(b"abcd").unwrap();
        let path1 = file1.path().as_os_str();

        let mut file2 = NamedTempFile::new().unwrap();
        file2.write_all(b"ABCD").unwrap();
        let path2 = file2.path().as_os_str();

        let inputs = vec![InputSource::FileName(path1), InputSource::FileName(path2)];
        let mut v = [0; 5];

        let mut sut = MultifileReader::new(inputs);

        assert_eq!(sut.read(v.as_mut()).unwrap(), 5);
        assert_eq!(v, [0x61, 0x62, 0x63, 0x64, 0x41]);
        assert_eq!(sut.read(v.as_mut()).unwrap(), 3);
        assert_eq!(v, [0x42, 0x43, 0x44, 0x64, 0x41]); // last two bytes are not overwritten
    }
    #[test]
    fn test_errors_wait_for_the_bytes_before_them() {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(b"abcd").unwrap();
        let path = file.path().as_os_str();
        let missing = file.path().with_extension("nosuch");
        let mut sut = MultifileReader::new(vec![
            InputSource::FileName(path),
            InputSource::FileName(missing.as_os_str()),
            InputSource::FileName(path),
        ]);
        let errors = sut.errors();
        let mut v = [0; 16];
        assert_eq!(sut.read(v.as_mut()).unwrap(), 8);
        assert!(sut.has_error());

        // The second file was missing after four bytes: a line of those four comes first.
        let waiting = || errors.0.borrow().len();
        errors.say_before(Some(4), &mut io::sink());
        assert_eq!(waiting(), 1);
        errors.say_before(Some(5), &mut io::sink());
        assert_eq!(waiting(), 0);
    }
}
