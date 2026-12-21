// Definitions for the compiled code data structures
//
// SPDX-License-Identifier: MIT
// Copyright (c) 2025 Diomidis Spinellis
//
// This file is part of the uutils sed package.
// It is licensed under the MIT License.
// For the full copyright and license information, please view the LICENSE
// file that was distributed with this source code.

use crate::sed::error_handling::ScriptLocation;
use crate::sed::fast_io::ReadAhead;
use crate::sed::fast_regex::{Captures, Match, Regex};
use crate::sed::named_writer::NamedWriter;
use crate::sed::script_char_provider::ScriptCharProvider;
use crate::sed::script_line_provider::ScriptLineProvider;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf; // For file descriptors and equivalent
use std::rc::Rc;
use uucore::error::UResult;

#[derive(Debug, Default, Clone)]
/// Compilation and processing options provided mostly through the
/// command-line interface
pub struct ProcessingContext {
    // Command-line flags with corresponding names
    pub all_output_files: bool,
    pub debug: bool,
    pub regex_extended: bool,
    pub follow_symlinks: bool,
    pub in_place: bool,
    pub in_place_suffix: Option<String>,
    pub length: usize,
    pub quiet: bool,
    pub posix: bool,
    pub separate: bool,
    pub sandbox: bool,
    pub unbuffered: bool,
    pub null_data: bool,
    pub uutil_extensions: bool,
    /// `-b`/`--binary` or `CASH_EOL=lf`: a carriage return is ordinary data and only LF
    /// ends a line, as with sed on Linux.
    pub cr_is_data: bool,
    /// Set while compiling when a regular expression or `y` source names a carriage
    /// return; the run then treats CR as data too (see [`Self::treats_cr_as_data`]).
    pub cr_in_script: std::cell::Cell<bool>,

    // Other context
    /// Currently processed input file name (not script)
    pub input_name: PathBuf,
    /// Current input line number
    pub line_number: usize,
    /// True if this is the last address of a range
    pub last_address: bool,
    /// True if the line read is the last line
    pub last_line: bool,
    /// True if the file is the last file of the ones specified
    pub last_file: bool,
    /// The input files after the current one, whose input `$` looks ahead into, and the
    /// place of the first of them in the list of input files
    pub later_files: Vec<PathBuf>,
    pub later_start: usize,
    /// The input files `$` has opened ahead of their turn, by their place in the list
    pub read_ahead: ReadAhead,
    /// Whether any of `later_files` has input, once `$` has looked
    pub later_input: Option<bool>,
    /// Whether standard input has been read to its end as an input file
    pub stdin_done: bool,
    /// Whether the last line read with an end ended in CRLF: the input's line ending, as
    /// far as known (D49)
    pub input_crlf: bool,
    /// Stop processing further input.
    pub stop_processing: bool,
    /// Stop without writing a missing final newline (`Q`).
    pub quit_silently: bool,
    /// Whether sed operates on bytes or UTF-8 characters
    pub character_mode: CharacterMode,
    /// Previously compiled RE, saved for reuse when specifying an empty RE
    pub saved_regex: Option<Regex>,
    /// Modification of input processing action
    // This is required to avoid doubly borrowing the reader in the 'N'
    // command.
    pub input_action: Option<InputAction>,
    /// Hold space
    pub hold: ByteSpace,
    /// Nesting of { } at compile time
    pub parsed_block_nesting: usize,
    /// Command associated with each label
    pub label_to_command_map: HashMap<String, Rc<RefCell<Command>>>,
    /// Commands with a (latchable and resetable) address range
    pub range_commands: Vec<Rc<RefCell<Command>>>,
    /// True if a substitution was made as specified in the t command
    pub substitution_made: bool,
    /// Elements to append at the end of each command processing cycle
    pub append_elements: Vec<AppendElement>,
    /// The files `R` reads, by the name the script gives them
    pub line_files: HashMap<PathBuf, LineFile>,
    /// Where GNU sed places an error found once the script is read, such as an empty
    /// regular expression with none before it (`ScriptLineProvider::gnu_end_place`)
    pub script_end_place: String,
}

/// A file `R` reads a line of at a time. Every `R` naming the file shares it, and so its
/// place in it.
pub type LineFile = Rc<RefCell<LineInput>>;

/// What `R` reads its lines from.
#[derive(Debug)]
pub enum LineInput {
    /// A file that could not be opened, which `R` reads nothing from, as in GNU sed.
    Missing,
    /// A directory, which GNU sed opens and then fails to read: "read error on F: Is a
    /// directory". It read nothing.
    Directory,
    /// An open file, started over for each input file of `-s` or `-i`.
    File(BufReader<File>),
    /// GNU sed's special file `/dev/stdin`, standard input, through a handle of its own;
    /// never started over. Windows has no such file, so `R` read nothing from it.
    Stdin(BufReader<File>),
}

impl ProcessingContext {
    /// The byte that ends a line: NUL with `-z`, newline otherwise. GNU sed uses it to
    /// split the input, to end each output line, and in place of newline in `N`, `G`,
    /// `H`, `D`, `P` and `W`. `-z` used to be accepted and ignored (`REVIEW_REPORT.md`
    /// TXT-09).
    pub fn delimiter(&self) -> u8 {
        if self.null_data { 0 } else { b'\n' }
    }

    /// Whether input lines keep their carriage return as ordinary data.
    ///
    /// By default a CRLF line is matched without its CR and written back with it, so
    /// Windows files stay CRLF and `$` anchors before the CR. A script that names a
    /// carriage return (`s/\r$//`) sees the real line instead, and so does every run with
    /// `-b` or `CASH_EOL=lf`.
    pub fn treats_cr_as_data(&self) -> bool {
        self.cr_is_data || self.cr_in_script.get()
    }
}

#[derive(Clone, Debug)]
/// Elements that shall be appended at the end of each command processing cycle
pub enum AppendElement {
    // The specified text bytes, and whether the line it goes with ended in CRLF (D49)
    Text(Rc<[u8]>, bool),
    Path(PathBuf), // The contents of the specified file path
    Line(Vec<u8>), // A line `R` read, written as it is, its end included or not (GNU)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
/// Whether sed operates on bytes or UTF-8 characters
pub enum CharacterMode {
    Byte, // Interpret data as arbitrary bytes (C/POSIX locale).
    #[default]
    Utf8, // Interpret data as UTF-8 characters (UTF-8 locale).
}

#[derive(Clone, Debug, Default, PartialEq)]
/// A space mirroring IOChunk's owned line storage.
pub struct ByteSpace {
    pub content: Vec<u8>,  // Line content without newline
    pub has_newline: bool, // True if \n-terminated
    /// Whether its lines ended in CRLF (`IOChunk::has_crlf_lines`)
    pub has_crlf: bool,
}

#[derive(Debug)]
/// Types of address specifications that precede commands
pub enum Address {
    Re(Option<Regex>),                  // Line that matches (optional) regex
    Line(usize),                        // Specific line
    RelLine(usize),                     // Relative line
    Last,                               // Last line
    Step { first: usize, step: usize }, // `first~step`: every `step`th line from `first`
    StepEnd(usize),                     // Range ending at specified step from first
}

#[derive(Debug)]
/// A single part of an RE replacement
pub enum ReplacementPart {
    Literal(Vec<u8>),     // Normal text
    WholeMatch,           // &
    Group(u32),           // \1 to \9
    Case(CaseConversion), // \U, \L, \E, \u, \l (GNU)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// A GNU case conversion in a replacement: `\U` and `\L` turn what follows to upper or
/// lower case until `\E` or another of them; `\u` and `\l` turn only the next character.
pub enum CaseConversion {
    Upper,
    Lower,
    End,
    UpperNext,
    LowerNext,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Case {
    Upper,
    Lower,
}

/// The case conversions in force while a replacement is put together, as GNU sed has
/// them: `\U`, `\L` and `\E` also cancel a `\u` or `\l` still waiting, and one of those
/// waits past an empty part (`s/\(x*\)a/\u\1b/` gives `B`).
#[derive(Default)]
struct CaseState {
    all: Option<Case>,
    next: Option<Case>,
}

impl CaseState {
    fn set(&mut self, conversion: CaseConversion) {
        match conversion {
            CaseConversion::Upper => (self.all, self.next) = (Some(Case::Upper), None),
            CaseConversion::Lower => (self.all, self.next) = (Some(Case::Lower), None),
            CaseConversion::End => (self.all, self.next) = (None, None),
            CaseConversion::UpperNext => self.next = Some(Case::Upper),
            CaseConversion::LowerNext => self.next = Some(Case::Lower),
        }
    }

    /// Append `text` to `result`, converted. In UTF-8 mode a character whose other case
    /// is more than one character (`ß`) stays as it is, as with GNU's `towupper`, and a
    /// byte that is not UTF-8 is copied; in byte mode only ASCII letters change.
    fn append(&mut self, result: &mut Vec<u8>, text: &[u8], mode: CharacterMode) {
        if text.is_empty() {
            return;
        }
        if self.all.is_none() && self.next.is_none() {
            result.extend_from_slice(text);
            return;
        }
        let mut case = self.next.take().or(self.all);
        match mode {
            CharacterMode::Byte => {
                for &byte in text {
                    result.push(match case {
                        Some(Case::Upper) => byte.to_ascii_uppercase(),
                        Some(Case::Lower) => byte.to_ascii_lowercase(),
                        None => byte,
                    });
                    case = self.all;
                }
            }
            CharacterMode::Utf8 => {
                for chunk in text.utf8_chunks() {
                    for c in chunk.valid().chars() {
                        let converted = match case {
                            Some(Case::Upper) => single_char(c.to_uppercase()),
                            Some(Case::Lower) => single_char(c.to_lowercase()),
                            None => None,
                        };
                        let mut buf = [0u8; 4];
                        result.extend_from_slice(
                            converted.unwrap_or(c).encode_utf8(&mut buf).as_bytes(),
                        );
                        case = self.all;
                    }
                    if !chunk.invalid().is_empty() {
                        result.extend_from_slice(chunk.invalid());
                        case = self.all;
                    }
                }
            }
        }
    }
}

/// The one character a case mapping gives, or `None` when it gives more.
fn single_char(mut mapped: impl Iterator<Item = char>) -> Option<char> {
    match (mapped.next(), mapped.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

// The maximum value allowed in regex quantifier
pub const RE_DUP_MAX: usize = 32767;

/// Regex modes (BRE or ERE)
#[derive(Copy, Clone, Debug)]
pub enum RegexMode {
    Basic,
    Extended,
}

#[derive(Debug)]
/// All specified replacements for an RE
pub struct ReplacementTemplate {
    pub parts: Vec<ReplacementPart>,
    pub max_group_number: usize, // Highest used group number (e.g. 8 for \8)
    /// How case conversions (`\U`, `\u`, ...) read the text: as characters or bytes.
    pub character_mode: CharacterMode,
}

impl Default for ReplacementTemplate {
    /// Create an empty template.
    fn default() -> Self {
        ReplacementTemplate::new(Vec::new())
    }
}

impl ReplacementTemplate {
    /// Construct from the parts
    pub fn new(parts: Vec<ReplacementPart>) -> Self {
        let max_group_number = parts
            .iter()
            .filter_map(|part| match part {
                ReplacementPart::Group(n) => Some(*n),
                _ => None,
            })
            .max()
            .unwrap_or(0);

        Self {
            parts,
            max_group_number: max_group_number as usize,
            character_mode: CharacterMode::default(),
        }
    }

    /// The template with case conversions reading the text in `character_mode`.
    #[must_use]
    pub fn with_character_mode(mut self, character_mode: CharacterMode) -> Self {
        self.character_mode = character_mode;
        self
    }

    /// Apply the template to the given RE captures.
    /// Example:
    /// let result = regex.replace_all(input, |caps: &Captures| {
    ///    template.apply_captures(caps) });
    ///
    /// A group the RE does not have is empty, as in GNU sed. Only an empty RE, which
    /// reuses the last one, gets here with one (`s/./X/;s//\1/`); GNU sed checks the
    /// groups of any other when it reads the script. It was a run-time error.
    pub fn apply_captures(&self, caps: &Captures) -> UResult<Vec<u8>> {
        let mut result = Vec::new();

        let mode = self.character_mode;
        let mut case = CaseState::default();
        for part in &self.parts {
            match part {
                ReplacementPart::Literal(s) => case.append(&mut result, s, mode),

                ReplacementPart::WholeMatch => {
                    let text = caps.get(0)?.map_or_default(|m| m.as_bytes());
                    case.append(&mut result, text, mode);
                }

                ReplacementPart::Group(n) => {
                    let i = *n as usize;
                    let text = caps.get(i)?.map_or_default(|m| m.as_bytes());
                    case.append(&mut result, text, mode);
                }

                ReplacementPart::Case(conversion) => case.set(*conversion),
            }
        }

        Ok(result)
    }

    /// Apply the template to the given RE single match.
    ///
    /// A template whose `max_group_number` is above 0 goes to `apply_captures`: a
    /// single match has no groups (`\1` to `\9`). One here would be empty, as a group
    /// that matched nothing is there; it panicked.
    pub fn apply_match(&self, m: &Match) -> Vec<u8> {
        let mut result = Vec::new();

        let mode = self.character_mode;
        let mut case = CaseState::default();
        for part in &self.parts {
            match part {
                ReplacementPart::Literal(s) => case.append(&mut result, s, mode),

                ReplacementPart::WholeMatch => case.append(&mut result, m.as_bytes(), mode),

                ReplacementPart::Case(conversion) => case.set(*conversion),

                ReplacementPart::Group(_) => {}
            }
        }
        result
    }
}

#[derive(Debug, Default)]
/// Substitution command
pub struct Substitution {
    pub regex: Option<Regex>,                         // Regular expression
    pub replacement: ReplacementTemplate,             // Specified broken-down replacement
    pub occurrence: usize, // Which occurrence to substitute (1-based, default 1)
    pub global: bool,      // Global substitution flag ('g')
    pub print_flag: bool,  // True if 'p' flag
    pub p_before_e: bool,  // True if 'p' appears before 'e'
    pub ignore_case: bool, // True if 'I' flag
    pub execute: bool,     // True if 'e' flag (GNU extension)
    pub multiline: bool,   // True if 'm' or 'M' flag (GNU extension)
    pub write_file: Option<Rc<RefCell<NamedWriter>>>, // Writer to file if 'w' flag is used
}

#[derive(Debug, PartialEq, Eq)]
/// Result of parsing a transliteration string in byte or character mode.
pub enum ParsedTransliteration {
    Bytes(Vec<u8>),
    Text(String),
}

impl ParsedTransliteration {
    /// The string's bytes, whichever mode it was read in.
    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Bytes(bytes) => bytes,
            Self::Text(text) => text.into_bytes(),
        }
    }
}

/// The block of the first and most common Unicode characters:
/// ASCII, Latin Extended, Greek, Curillic, Coptic, Arabic, etc.
/// It comprises all UCS-2 characters.  We use a fast lookup array for these.
const COMMON_UNICODE: usize = 2048;

#[derive(Debug)]
/// Transliteration command (y)
pub struct Transliteration {
    byte_fast: [u8; 256],
    unicode_fast: [char; COMMON_UNICODE],
    unicode_slow: HashMap<char, char>,
    pub(crate) is_byte_identity: bool,
}

impl Default for Transliteration {
    /// Create a new Transliteration with identity mapping for the fast-path.
    fn default() -> Self {
        let mut fast = [0u8; 256];
        for (slot, value) in fast.iter_mut().zip(0..=u8::MAX) {
            *slot = value;
        }
        let mut unicode_fast = ['\0'; COMMON_UNICODE];
        for (slot, cp) in unicode_fast.iter_mut().zip(0u32..) {
            *slot = char::from_u32(cp).unwrap_or('\0');
        }
        Self {
            byte_fast: fast,
            unicode_fast,
            unicode_slow: HashMap::new(),
            is_byte_identity: true,
        }
    }
}

impl Transliteration {
    /// Create through character mappings from `source` to `target`.
    pub fn from_strings(source: &str, target: &str) -> Self {
        let mut result = Self::default();
        for (from, to) in source.chars().zip(target.chars()) {
            result.insert(from, to);
        }
        result
    }

    /// Create through byte mappings from `source` to `target`.
    pub fn from_bytes(source: &[u8], target: &[u8]) -> Self {
        let mut result = Self::default();
        for (&from, &to) in source.iter().zip(target) {
            result.byte_fast[from as usize] = to;
        }
        result
    }

    /// Set a transliteration mapping from one character to another.
    fn insert(&mut self, from: char, to: char) {
        let cp = from as usize;
        if cp < COMMON_UNICODE {
            self.unicode_fast[cp] = to;
        } else {
            self.unicode_slow.insert(from, to);
        }
        if from.is_ascii() && to.is_ascii() {
            self.byte_fast[from as usize] = to as u8;
        } else {
            self.is_byte_identity = false;
        }
    }

    /// Look up a character transliteration.
    pub fn lookup_char(&self, ch: char) -> char {
        let cp = ch as usize;
        if cp < COMMON_UNICODE {
            self.unicode_fast[cp]
        } else {
            self.unicode_slow.get(&ch).copied().unwrap_or(ch)
        }
    }

    /// Fast byte lookup for pure ASCII transliterations.
    pub fn lookup_byte(&self, byte: u8) -> u8 {
        self.byte_fast[byte as usize]
    }
}

#[derive(Debug)]
/// An internally compiled command.
pub struct Command {
    pub code: char,                         // Command code
    pub addr1: Option<Address>,             // Start address
    pub addr2: Option<Address>,             // End address
    pub non_select: bool,                   // True if '!'
    pub start_line: Option<usize>,          // Start line number (or None if unlatched)
    pub range_started: bool,                // True once the range has been entered
    pub data: CommandData,                  // Command-specific data
    pub next: Option<Rc<RefCell<Command>>>, // Pointer to next command
    pub location: ScriptLocation,           // Command's definition location
}

impl Default for Command {
    fn default() -> Self {
        Command {
            code: '_',
            addr1: None,
            addr2: None,
            non_select: false,
            start_line: None,
            range_started: false,
            data: CommandData::None,
            next: None,
            location: ScriptLocation::default(),
        }
    }
}

impl Command {
    /// Construct with position information from the given providers.
    pub fn at_position(lines: &ScriptLineProvider, line: &ScriptCharProvider) -> Self {
        Command {
            location: ScriptLocation::at_position(lines, line),
            ..Default::default()
        }
    }
}

#[derive(Debug)]
/// Command-specific data
/// After parsing, t, T, b Label elements are converted into BranchTarget ones.
pub enum CommandData {
    None,
    BranchTarget(Option<Rc<RefCell<Command>>>), // Commands for 'b', 't', 'T', '{'
    Label(Option<String>),                      // Label name for 'b', 't', 'T', ':'
    Path(PathBuf),                              // File path for 'r'
    LineFile(LineFile),                         // File input for 'R' (GNU)
    NamedWriter(Rc<RefCell<NamedWriter>>),      // File output for 'w'
    Number(usize),                              // Number for 'l', 'q', 'Q' (GNU)
    Substitution(Box<Substitution>),            // Substitute command 's'
    Text(Rc<[u8]>),                             // Text for 'a', 'c', 'i'
    Transliteration(Box<Transliteration>),      // Transliteration command 'y'
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Flag for space modifications
pub enum SpaceFlag {
    Append,  // Append to contents
    Replace, // Replace contents
}

#[derive(Debug, Clone)]
/// Action to execute after reading a new input line
pub struct InputAction {
    /// Next command to execute (rather than commands from start)
    pub next_command: Option<Rc<RefCell<Command>>>,
    /// How the line read becomes the pattern space
    pub next_line: NextLine,
}

#[derive(Debug, Clone)]
/// How a line read for `n` or `N` becomes the pattern space (uutils sed 3676eac3)
pub enum NextLine {
    /// Replace the pattern space with the line (`n`), which has gone out already
    Replace,
    /// Append the line, after a newline, to these contents (`N`)
    Append {
        /// The pattern space the line is appended to
        prepend: Vec<u8>,
        /// Whether its lines ended in CRLF (`IOChunk::has_crlf_lines`)
        crlf: bool,
        /// Whether it ended in a newline: an `N` on the last line prints it so, and a
        /// last line without one stays without (uutils sed f886f7cd)
        has_newline: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sed::fast_io::IOChunk;

    // Return the captures for the RE applied to the specified string
    fn caps_for<'a>(re: &str, chunk: &'a mut IOChunk) -> Captures<'a> {
        Regex::new(re, CharacterMode::Utf8)
            .unwrap()
            .captures(chunk)
            .unwrap()
            .expect("captures")
    }

    #[test]
    // s/foo//
    fn test_empty_template() {
        let template = ReplacementTemplate::default();
        let input = &mut IOChunk::new_from_str("foo");
        let caps = caps_for("foo", input);

        let result = template.apply_captures(&caps).unwrap();
        assert_eq!(result, b"");
    }

    #[test]
    // s/abc/hello/
    fn test_literal_only() {
        let template = ReplacementTemplate::new(vec![ReplacementPart::Literal(b"hello".to_vec())]);
        let input = &mut IOChunk::new_from_str("abc");
        let caps = caps_for("abc", input);

        let result = template.apply_captures(&caps).unwrap();
        assert_eq!(result, b"hello");
    }

    #[test]
    // s/foo\d+/got: &/
    fn test_whole_match() {
        let template = ReplacementTemplate::new(vec![
            ReplacementPart::Literal(b"got: ".to_vec()),
            ReplacementPart::WholeMatch,
        ]);
        let input = &mut IOChunk::new_from_str("foo42");
        let caps = caps_for(r"foo\d+", input);

        let result = template.apply_captures(&caps).unwrap();
        assert_eq!(result, b"got: foo42");
    }

    #[test]
    fn test_apply_match_uses_matched_bytes() {
        let template = ReplacementTemplate::new(vec![
            ReplacementPart::Literal(b"<".to_vec()),
            ReplacementPart::WholeMatch,
            ReplacementPart::Literal(b">".to_vec()),
        ]);
        let m = Match::from_bytes(1, 3, b"\xE9x");

        assert_eq!(template.apply_match(&m), b"<\xE9x>");
    }

    #[test]
    // s/foo(\d+)/number: \1/
    fn test_backreference() {
        let template = ReplacementTemplate::new(vec![
            ReplacementPart::Literal(b"number: ".to_vec()),
            ReplacementPart::Group(1),
        ]);
        let input = &mut IOChunk::new_from_str("foo42");
        let caps = caps_for(r"foo(\d+)", input);

        let result = template.apply_captures(&caps).unwrap();
        assert_eq!(result, b"number: 42");
    }

    #[test]
    // s/(\w+):(\d+)/key: \1, value: \2/
    fn test_multiple_parts() {
        let template = ReplacementTemplate::new(vec![
            ReplacementPart::Literal(b"key: ".to_vec()),
            ReplacementPart::Group(1),
            ReplacementPart::Literal(b", value: ".to_vec()),
            ReplacementPart::Group(2),
        ]);
        let input = &mut IOChunk::new_from_str("x:123");
        let caps = caps_for(r"(\w+):(\d+)", input);

        let result = template.apply_captures(&caps).unwrap();
        assert_eq!(result, b"key: x, value: 123");
    }

    // A group the RE does not have is empty, as in GNU sed, where an empty RE reuses one
    // with fewer groups than the replacement names (`s/./X/;s//\1/`). It was an error.
    #[test]
    // s/(\w+):(\d+)/key: \1, value: \3/
    fn test_missing_group_is_empty() {
        let template = ReplacementTemplate::new(vec![
            ReplacementPart::Literal(b"key: ".to_vec()),
            ReplacementPart::Group(1),
            ReplacementPart::Literal(b", value: ".to_vec()),
            ReplacementPart::Group(3),
        ]);
        let input = &mut IOChunk::new_from_str("x:123");
        let caps = caps_for(r"(\w+):(\d+)", input);

        let result = template.apply_captures(&caps).unwrap();
        assert_eq!(result, b"key: x, value: ");
    }

    // max_group_number
    #[test]
    fn test_max_group_number_with_groups() {
        let template = ReplacementTemplate::new(vec![
            ReplacementPart::Literal(b"a".to_vec()),
            ReplacementPart::Group(2),
            ReplacementPart::WholeMatch,
            ReplacementPart::Group(5),
            ReplacementPart::Literal(b"z".to_vec()),
        ]);
        assert_eq!(template.max_group_number, 5);
    }

    #[test]
    fn test_max_group_number_without_groups() {
        let template = ReplacementTemplate::new(vec![
            ReplacementPart::Literal(b"no".to_vec()),
            ReplacementPart::WholeMatch,
            ReplacementPart::Literal(b"groups".to_vec()),
        ]);
        assert_eq!(template.max_group_number, 0);
    }

    // Transliteration
    // Creation and internal functions
    #[test]
    fn test_identity_lookup_fast_path() {
        let t = Transliteration::default();
        assert_eq!(t.lookup_char('A'), 'A');
        assert_eq!(t.lookup_char('z'), 'z');
        assert_eq!(t.lookup_char('\u{07FF}'), '\u{07FF}'); // highest 2-byte UTF-8 char
    }

    #[test]
    fn test_identity_lookup_slow_path() {
        let t = Transliteration::default();
        assert_eq!(t.lookup_char('\u{0800}'), '\u{0800}'); // just outside fast path
        assert_eq!(t.lookup_char('\u{1F600}'), '\u{1F600}'); // 😀
    }

    #[test]
    fn test_from_bytes_and_lookup_byte() {
        let t = Transliteration::from_bytes(b"a\xE9", b"Z!");
        assert_eq!(t.lookup_byte(b'a'), b'Z');
        assert_eq!(t.lookup_byte(0xE9), b'!');
        assert_eq!(t.lookup_byte(b'b'), b'b');
    }

    #[test]
    fn test_is_byte_identity_tracks_non_ascii_character_mappings() {
        assert!(Transliteration::from_strings("ab", "xy").is_byte_identity);
        assert!(!Transliteration::from_strings("aé", "xy").is_byte_identity);
        assert!(!Transliteration::from_strings("ab", "xé").is_byte_identity);
    }

    #[test]
    fn test_insert_and_lookup_fast_path() {
        let mut t = Transliteration::default();
        t.insert('a', 'α');
        t.insert('b', 'β');
        assert_eq!(t.lookup_char('a'), 'α');
        assert_eq!(t.lookup_char('b'), 'β');
        assert_eq!(t.lookup_char('c'), 'c'); // unchanged
    }

    #[test]
    fn test_insert_and_lookup_slow_path() {
        let mut t = Transliteration::default();
        t.insert('🦀', 'c'); // U+1F980 Crab emoji -> 'c'
        assert_eq!(t.lookup_char('🦀'), 'c');
        assert_eq!(t.lookup_char('🦁'), '🦁'); // unchanged
    }

    #[test]
    fn test_overwrite_mapping() {
        let mut t = Transliteration::default();
        t.insert('x', '1');
        assert_eq!(t.lookup_char('x'), '1');
        t.insert('x', '2');
        assert_eq!(t.lookup_char('x'), '2');
    }

    #[test]
    fn test_all_fast_path_mapped_to_space() {
        let mut t = Transliteration::default();
        for cp in 0..COMMON_UNICODE {
            if let Some(ch) = u32::try_from(cp).ok().and_then(char::from_u32) {
                t.insert(ch, ' ');
            }
        }
        assert_eq!(t.lookup_char('A'), ' ');
        assert_eq!(t.lookup_char('\u{07FF}'), ' ');
    }

    // from_strings
    #[test]
    fn test_basic_transliteration() {
        let t = Transliteration::from_strings("abcδ", "1234");

        assert_eq!(t.lookup_char('a'), '1');
        assert_eq!(t.lookup_char('b'), '2');
        assert_eq!(t.lookup_char('c'), '3');
        assert_eq!(t.lookup_char('δ'), '4');
        assert_eq!(t.lookup_char('e'), 'e'); // not mapped, fallback
    }

    #[test]
    fn test_unicode_slow_path() {
        let source = "é漢🦀";
        let target = "e文c";
        let t = Transliteration::from_strings(source, target);

        assert_eq!(t.lookup_char('é'), 'e');
        assert_eq!(t.lookup_char('漢'), '文');
        assert_eq!(t.lookup_char('🦀'), 'c');
        assert_eq!(t.lookup_char('x'), 'x'); // fast fallback
        assert_eq!(t.lookup_char('文'), '文'); // slow fallback
    }

    #[test]
    fn test_overwrite_fast_path() {
        let t = Transliteration::from_strings("aa", "12");
        assert_eq!(t.lookup_char('a'), '2'); // last mapping wins
    }
}
