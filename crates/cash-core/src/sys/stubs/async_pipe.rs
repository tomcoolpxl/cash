//! Async pipe reading utilities for non-Unix platforms.
//!
//! Uses `spawn_blocking` internally for the I/O operation only,
//! not for the entire subshell execution.

use std::io::{self, Read};

pub(crate) struct AsyncPipeReader {
    inner: Option<std::io::PipeReader>,
}

impl AsyncPipeReader {
    pub(crate) fn new(fd: std::io::PipeReader) -> io::Result<Self> {
        Ok(Self { inner: Some(fd) })
    }

    pub(crate) async fn read_to_string(&mut self) -> io::Result<String> {
        let Some(reader) = self.inner.take() else {
            return Ok(String::new());
        };

        // Bytes, then text: output that is not UTF-8 (a Latin-1 file, a stray 0xFF) has
        // each bad byte as U+FFFD, as the shell's strings hold it elsewhere. Reading it
        // as a String failed the whole command line with "stream did not contain valid
        // UTF-8".
        tokio::task::spawn_blocking(move || {
            let mut bytes = Vec::new();
            { reader }.read_to_end(&mut bytes)?;
            Ok(match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
            })
        })
        .await
        .map_err(io::Error::other)?
    }
}
