//! Word expansion utilities.

use std::borrow::Cow;
use std::cmp::min;
use std::io::Write as _;
use std::path::Path;

use cash_parser::word::{ParameterTransformOp, SubstringMatchKind};
use itertools::Itertools;

use crate::ExecutionParameters;
use crate::arithmetic;
use crate::arithmetic::ExpandAndEvaluate;
use crate::braceexpansion;
use crate::commands;
use crate::env;
use crate::error;
use crate::escape;
use crate::extensions;
use crate::patterns;
use crate::prompt;
use crate::shell::Shell;
use crate::sys;
use crate::trace_categories;
use crate::variables::ShellVariable;
use crate::variables::{self, ShellValue};

mod fieldsplit;

// An `&` and a backslash of a pattern replacement that were quoted: literal, rather than
// the match and an escape.
const QUOTED_REPLACEMENT_AMPERSAND: char = '\u{F0000}';
const QUOTED_REPLACEMENT_BACKSLASH: char = '\u{F0001}';

/// `word`, the word of a `${...}` in double quotes, with each `\}` a `}`, as Bash reads it;
/// another backslash is left for the double quotes to read.
fn unescape_closing_brace(word: &str) -> Cow<'_, str> {
    if !word.contains("\\}") {
        return Cow::Borrowed(word);
    }
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('}') => out.push('}'),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// A pattern replacement for the text `matched`, onto `output`. The replacement is shell
/// data, not fancy-regex replacement syntax: `$1` remains literal. Bash's
/// `patsub_replacement` (`expand_match`) substitutes only unescaped ampersands with the
/// entire match.
fn render_replacement(replacement: &str, matched: &str, expand_match: bool, output: &mut String) {
    let mut chars = replacement.chars();
    while let Some(ch) = chars.next() {
        if ch == QUOTED_REPLACEMENT_AMPERSAND {
            output.push('&');
        } else if ch == QUOTED_REPLACEMENT_BACKSLASH {
            output.push('\\');
        } else if ch == '\\' && matches!(chars.clone().next(), Some('&')) {
            chars.next();
            output.push('&');
        } else if ch == '&' && expand_match {
            output.push_str(matched);
        } else {
            output.push(ch);
        }
    }
}

/// A pattern replacement's expanded text, with each quoted `&` and backslash marked:
/// `"&"` and `"$r"` are literal, as `'&'` and `\&` are. Only the text's own quotes were
/// seen, so `"$r"` with `r='&&'` put the match in (LANG-14).
fn mark_quoted_replacement_text(piece: ExpansionPiece) -> String {
    match piece {
        ExpansionPiece::Unsplittable(s) => s
            .chars()
            .map(|c| match c {
                '&' => QUOTED_REPLACEMENT_AMPERSAND,
                '\\' => QUOTED_REPLACEMENT_BACKSLASH,
                c => c,
            })
            .collect(),
        piece => String::from(piece),
    }
}

/// Controls how the expander handles a backslash-escape sequence (`\X`)
/// when it appears outside any explicit quoting (single, double, ANSI-C).
/// Inside actual double-quoted text, the parser's own escape rules apply
/// and this setting is ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum UnquotedBackslashHandling {
    /// Default unquoted shell semantics: the backslash is consumed and `X`
    /// is preserved literally.
    #[default]
    Strip,
    /// The backslash and `X` are both preserved verbatim. Useful in pattern
    /// contexts where the matcher will interpret the backslash itself.
    Preserve,
    /// Treat `\X` as if it were inside a double-quoted string: the backslash
    /// is consumed only when `X` is one of the characters that double-quote
    /// syntax treats as escapable; otherwise both characters are preserved.
    /// A backslash followed by a literal newline is a line continuation
    /// (both characters are consumed). Used by prompt-string expansion.
    DoubleQuoted,
}

/// Options to customize the behavior of the word expander.
pub(crate) struct ExpanderOptions {
    /// Whether to perform tilde-expansion.
    pub tilde_expand: bool,
    /// Whether to perform brace-expansion.
    pub brace_expand: bool,
    /// Whether to perform command substitutions. If disabled, command substitutions
    /// are replaced with an empty string.
    pub execute_command_substitutions: bool,
    /// Whether to perform pathname expansion (globbing). If disabled, glob patterns
    /// are returned as literal strings.
    pub pathname_expand: bool,
    /// How to handle backslash-escape sequences encountered outside of any
    /// explicit quoting. See [`UnquotedBackslashHandling`] for details.
    pub unquoted_backslash_handling: UnquotedBackslashHandling,
    /// Whether the word is the prefix Tab completes, which a relative path spelled the
    /// Windows way need only start (`dist\win`); a command's word must name the path
    /// ([`takes_relative_backslash_path`]).
    pub completing: bool,
}

impl Default for ExpanderOptions {
    fn default() -> Self {
        Self {
            tilde_expand: true,
            brace_expand: true,
            execute_command_substitutions: true,
            pathname_expand: true,
            unquoted_backslash_handling: UnquotedBackslashHandling::default(),
            completing: false,
        }
    }
}

/// The set of characters that, when preceded by a backslash inside a
/// double-quoted string, form a valid escape sequence (the backslash is
/// consumed). Any other character's backslash is preserved literally.
/// Newline is a special case: `\<newline>` is a line continuation and
/// consumes both characters, leaving nothing.
pub(crate) const DOUBLE_QUOTED_ESCAPE_CHARS: &[char] = &['\\', '$', '`', '"', '\n'];

/// Describes what a parameter's expansion is a list of. Operators whose behavior depends
/// on that shape -- `${#x}` and `${x:offset:length}` today -- consult this to decide
/// whether they address characters or elements, via the methods below.
#[derive(Clone, Debug)]
enum ExpansionKind {
    /// A single string; addressed by character.
    String,
    /// The elements of an indexed array, along with their subscripts in ascending order.
    /// The subscripts matter because bash addresses these by subscript rather than by
    /// position, which only makes a difference when the array is sparse.
    IndexedArray(Vec<u64>),
    /// Elements with no indices to address them by: an associative array, the positional
    /// parameters, or a generated list of names.
    ElementList,
    /// A scalar that was written `${x[@]}` or `${x[*]}`. bash counts it as a single
    /// element but slices it as a string.
    ScalarAsArray,
}

impl ExpansionKind {
    /// Returns whether `${x:offset:length}` rejects a negative length, which bash does for
    /// every real array form.
    const fn is_array(&self) -> bool {
        matches!(self, Self::IndexedArray(_) | Self::ElementList)
    }

    /// Returns whether `${#x}` counts characters rather than elements.
    const fn counts_chars(&self) -> bool {
        matches!(self, Self::String)
    }

    /// Returns whether `${x:offset:length}` addresses characters rather than elements.
    /// bash slices a scalar as a string even when it was written `${x[@]}`, so this is not
    /// the same question as [`Self::counts_chars`].
    const fn slices_chars(&self) -> bool {
        matches!(self, Self::String | Self::ScalarAsArray)
    }

    /// Returns the size of the space that `${x:offset:length}` offsets live in, which a
    /// negative offset counts back from. For an indexed array that is subscript space, one
    /// past the highest subscript; a sparse array's is wider than its element count.
    fn offset_space(&self, len: i64) -> i64 {
        match self {
            Self::IndexedArray(subscripts) => subscripts.last().map_or(0, |&last| {
                i64::try_from(last).unwrap_or(i64::MAX).saturating_add(1)
            }),
            _ => len,
        }
    }

    /// Returns the lowest offset that is out of range. bash validates the offset before it
    /// ever looks at the length, and yields an empty slice for anything at or past this
    /// point.
    fn offset_limit(&self, len: i64) -> i64 {
        match self {
            // An offset of exactly the length is in range for a string, and for elements
            // addressed by position; it just selects an empty slice.
            Self::String | Self::ScalarAsArray | Self::ElementList => len + 1,
            // An indexed array runs out just past its highest subscript.
            Self::IndexedArray(_) => self.offset_space(len),
        }
    }

    /// Translates an in-range offset into a position in the element list. For an indexed
    /// array bash selects the first element whose subscript is at least the offset; the
    /// length then counts elements positionally from there.
    fn offset_to_position(&self, offset: i64) -> i64 {
        match self {
            Self::IndexedArray(subscripts) => {
                let position =
                    subscripts.partition_point(|&s| i64::try_from(s).is_ok_and(|s| s < offset));
                i64::try_from(position).unwrap_or(i64::MAX)
            }
            _ => offset,
        }
    }
}

#[derive(Debug)]
struct Expansion {
    fields: Vec<WordField>,
    concatenate: bool,
    kind: ExpansionKind,
    undefined: bool,
}

impl Default for Expansion {
    fn default() -> Self {
        Self {
            fields: vec![],
            concatenate: true,
            kind: ExpansionKind::String,
            undefined: false,
        }
    }
}

impl From<String> for Expansion {
    fn from(value: String) -> Self {
        Self {
            fields: vec![WordField::from(value)],
            ..Self::default()
        }
    }
}

impl From<ExpansionPiece> for Expansion {
    fn from(piece: ExpansionPiece) -> Self {
        Self {
            fields: vec![WordField::from(piece)],
            ..Self::default()
        }
    }
}

impl Expansion {
    fn classify(&self) -> ParameterState {
        let non_empty = self
            .fields
            .iter()
            .any(|field| field.0.iter().any(|piece| !piece.as_str().is_empty()));

        if self.undefined {
            ParameterState::Undefined
        } else if non_empty {
            ParameterState::NonZeroLength
        } else if self.fields.is_empty() {
            // An array referenced via [@]/[*] that yields no fields (i.e. an empty
            // array) is treated as unset by bash for the +/- conditional operators.
            // This is distinct from a scalar holding an empty string, which has a
            // single (empty) field and remains a defined empty string.
            ParameterState::Undefined
        } else {
            ParameterState::DefinedEmptyString
        }
    }

    fn undefined() -> Self {
        Self {
            fields: vec![WordField::from(String::new())],
            concatenate: true,
            undefined: true,
            kind: ExpansionKind::String,
        }
    }

    /// Returns the length that `${#x}` reports.
    fn polymorphic_len(&self) -> usize {
        self.len_in(self.kind.counts_chars())
    }

    /// Returns the length that `${x:offset:length}` addresses.
    fn slice_len(&self) -> usize {
        self.len_in(self.kind.slices_chars())
    }

    fn len_in(&self, chars: bool) -> usize {
        if chars {
            self.fields
                .iter()
                .fold(0, |acc, field| acc + field.char_count())
        } else {
            self.fields.len()
        }
    }

    fn polymorphic_subslice(&self, index: usize, end: usize) -> Self {
        let len = end - index;

        // If we're addressing elements, then interpret `index` and `end` as indices
        // into the elements.
        if !self.kind.slices_chars() {
            let actual_len = min(len, self.fields.len() - index);
            let fields = self.fields[index..(index + actual_len)].to_vec();

            Self {
                fields,
                concatenate: self.concatenate,
                undefined: self.undefined,
                kind: self.kind.clone(),
            }
        } else {
            // Otherwise, interpret `index` and `end` as indices into the string contents.
            let mut fields = vec![];

            // Keep track of how far away the interesting data is from the current read offset.
            let mut dist_to_slice = index;
            // Keep track of how many characters are left to be copied.
            let mut left = len;

            // Go through fields, copying the interesting parts.
            for field in &self.fields {
                let mut pieces = vec![];

                for piece in &field.0 {
                    // Stop once we've extracted enough characters.
                    if left == 0 {
                        break;
                    }

                    // Get the inner string of the piece, and figure out how many
                    // characters are in it; make sure to get the *character count*
                    // and not just call `.len()` to get the byte count.
                    let piece_str = piece.as_str();
                    let piece_char_count = piece_str.chars().count();

                    // If the interesting data isn't even in this piece yet, then
                    // continue until we find it.
                    if dist_to_slice >= piece_char_count {
                        dist_to_slice -= piece_char_count;
                        continue;
                    }

                    // Figure out how far into this piece we're interested in copying.
                    let desired_offset_into_this_piece = dist_to_slice;
                    // Figure out how many characters we're going to use from *this* piece.
                    let len_from_this_piece =
                        min(left, piece_char_count - desired_offset_into_this_piece);

                    let slice = |s: &str| -> String {
                        s.chars()
                            .skip(desired_offset_into_this_piece)
                            .take(len_from_this_piece)
                            .collect()
                    };
                    let new_piece = match piece {
                        ExpansionPiece::Unsplittable(s) => ExpansionPiece::Unsplittable(slice(s)),
                        ExpansionPiece::Splittable(s) => ExpansionPiece::Splittable(slice(s)),
                        ExpansionPiece::UnquotedLiteral(s) => {
                            ExpansionPiece::UnquotedLiteral(slice(s))
                        }
                        ExpansionPiece::EmptyListElement { has_following } => {
                            ExpansionPiece::EmptyListElement {
                                has_following: *has_following,
                            }
                        }
                    };

                    pieces.push(new_piece);

                    left -= len_from_this_piece;
                    dist_to_slice = 0;
                }

                if !pieces.is_empty() {
                    fields.push(WordField(pieces));
                }
            }

            Self {
                fields,
                concatenate: self.concatenate,
                undefined: self.undefined,
                kind: self.kind.clone(),
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct WordField(Vec<ExpansionPiece>);

impl WordField {
    pub const fn new() -> Self {
        Self(vec![])
    }

    /// Its length in characters, as `${#x}` and `${x:offset}` count in a UTF-8 locale; in
    /// bytes, `café` was 5 and `${x: -1}` empty (LANG-09).
    pub fn char_count(&self) -> usize {
        self.0.iter().fold(0, |acc, piece| acc + piece.char_count())
    }
}

impl From<WordField> for String {
    fn from(field: WordField) -> Self {
        field.0.into_iter().map(Self::from).collect()
    }
}

impl From<WordField> for patterns::Pattern {
    fn from(value: WordField) -> Self {
        let pieces: Vec<_> = value
            .0
            .into_iter()
            .map(patterns::PatternPiece::from)
            .collect();

        Self::from(pieces)
    }
}

impl From<ExpansionPiece> for WordField {
    fn from(piece: ExpansionPiece) -> Self {
        Self(vec![piece])
    }
}

impl From<String> for WordField {
    fn from(value: String) -> Self {
        Self(vec![ExpansionPiece::Splittable(value)])
    }
}

#[derive(Clone, Debug, PartialEq)]
enum ExpansionPiece {
    /// Quoted text: never field-split, never treated as a pattern.
    Unsplittable(String),
    /// The unquoted result of a parameter expansion, command substitution or arithmetic
    /// expansion: field-split on IFS, then treated as a pattern.
    Splittable(String),
    /// Unquoted literal text of the word itself: never field-split (bash only splits the
    /// results of expansions), but still treated as a pattern.
    UnquotedLiteral(String),
    /// An empty element of an unquoted array or positional-parameter expansion.
    EmptyListElement {
        /// Whether another element follows in the same list expansion.
        has_following: bool,
    },
}

impl From<ExpansionPiece> for String {
    fn from(piece: ExpansionPiece) -> Self {
        match piece {
            ExpansionPiece::Unsplittable(s)
            | ExpansionPiece::Splittable(s)
            | ExpansionPiece::UnquotedLiteral(s) => s,
            ExpansionPiece::EmptyListElement { .. } => Self::new(),
        }
    }
}

impl From<ExpansionPiece> for patterns::PatternPiece {
    fn from(piece: ExpansionPiece) -> Self {
        match piece {
            ExpansionPiece::Unsplittable(s) => Self::Literal(s),
            ExpansionPiece::Splittable(s) | ExpansionPiece::UnquotedLiteral(s) => Self::Pattern(s),
            ExpansionPiece::EmptyListElement { .. } => Self::Literal(String::new()),
        }
    }
}

impl From<ExpansionPiece> for crate::regex::RegexPiece {
    fn from(piece: ExpansionPiece) -> Self {
        match piece {
            ExpansionPiece::Unsplittable(s) => Self::Literal(s),
            ExpansionPiece::Splittable(s) | ExpansionPiece::UnquotedLiteral(s) => Self::Pattern(s),
            ExpansionPiece::EmptyListElement { .. } => Self::Literal(String::new()),
        }
    }
}

impl ExpansionPiece {
    const fn as_str(&self) -> &str {
        match self {
            Self::Unsplittable(s) | Self::Splittable(s) | Self::UnquotedLiteral(s) => s.as_str(),
            Self::EmptyListElement { .. } => "",
        }
    }

    fn char_count(&self) -> usize {
        self.as_str().chars().count()
    }

    fn make_unsplittable(self) -> Self {
        match self {
            Self::Unsplittable(_) => self,
            Self::Splittable(s) | Self::UnquotedLiteral(s) => Self::Unsplittable(s),
            Self::EmptyListElement { .. } => Self::Unsplittable(String::new()),
        }
    }

    fn list_element(value: String, has_following: bool) -> Self {
        if value.is_empty() {
            Self::EmptyListElement { has_following }
        } else {
            Self::Splittable(value)
        }
    }
}

enum ParameterState {
    Undefined,
    DefinedEmptyString,
    NonZeroLength,
}

/// Applies all basic expansion to the given word, yielding a pattern.
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The word to expand, as a string.
pub(crate) async fn basic_expand_pattern(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<patterns::Pattern, error::Error> {
    // When expanding patterns, we do not want backslash removal to occur in unquoted
    // contexts, as that would interfere with pattern syntax.
    let options = ExpanderOptions {
        // Bash performs no brace expansion in this context.
        brace_expand: false,
        unquoted_backslash_handling: UnquotedBackslashHandling::Preserve,
        ..Default::default()
    };
    let mut expander = WordExpander::new_from_options(shell, params, &options);

    expander.basic_expand_pattern(word_str.as_ref()).await
}

/// Applies all basic expansion to the given word, yielding a regex.
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The word to expand, as a string.
pub(crate) async fn basic_expand_regex(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<crate::regex::Regex, error::Error> {
    let mut expander = WordExpander::new(shell, params);

    // Brace expansion does not appear to be used in regexes.
    expander.disable_brace_expansion = true;

    expander.basic_expand_regex(word_str.as_ref()).await
}

/// Applies all basic expansion to the given word (represented as a string).
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The word to expand, as a string.
pub(crate) async fn basic_expand_word(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<String, error::Error> {
    let mut expander = WordExpander::new(shell, params);
    // Bash performs no brace expansion in this context.
    expander.disable_brace_expansion = true;
    expander.basic_expand_to_str(word_str.as_ref()).await
}

/// Expands a heredoc body.
///
/// Performs parameter expansion, command substitution, and arithmetic expansion
/// on the heredoc content while preserving literal quote characters. Unlike
/// [`basic_expand_word`], this treats `"` and `'` as literal characters rather
/// than quote delimiters.
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The heredoc body to expand, as a string.
pub(crate) async fn basic_expand_heredoc_word(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<String, error::Error> {
    let mut expander = WordExpander::new(shell, params);
    expander.literal_quotes = Some(LiteralQuotes::Heredoc);
    expander.heredoc = true;
    expander.disable_brace_expansion = true;
    expander.basic_expand_to_str(word_str.as_ref()).await
}

/// Expands a prompt string whose backslash escapes are already decoded.
///
/// Bash expands it as if it were inside double quotes (`Q_DOUBLE_QUOTES`): parameters,
/// command substitutions and arithmetic expand, `"` and `'` stay literal, and a backslash
/// is dropped only before `$`, `` ` ``, `"`, `\` or a newline. No tilde, brace or
/// pathname expansion, and no field splitting.
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The decoded prompt string.
pub(crate) async fn basic_expand_prompt_word(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<String, error::Error> {
    let mut expander = WordExpander::new(shell, params);
    expander.literal_quotes = Some(LiteralQuotes::Prompt);
    expander.disable_brace_expansion = true;
    expander.unquoted_backslash_handling = UnquotedBackslashHandling::DoubleQuoted;
    expander.basic_expand_to_str(word_str.as_ref()).await
}

/// Applies all basic expansion to the given word (represented as a string),
/// with custom expander options.
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The word to expand, as a string.
pub(crate) async fn basic_expand_word_with_options(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
    options: &ExpanderOptions,
) -> Result<String, error::Error> {
    let mut expander = WordExpander::new_from_options(shell, params, options);
    expander.basic_expand_to_str(word_str.as_ref()).await
}

/// Apply tilde-expansion, parameter expansion, command substitution, and arithmetic expansion;
/// then perform field splitting and pathname expansion on the result.
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The word to expand, as a string.
pub(crate) async fn full_expand_and_split_word(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<Vec<String>, error::Error> {
    let mut expander = WordExpander::new(shell, params);
    expander.full_expand_with_splitting(word_str.as_ref()).await
}

/// [`full_expand_and_split_word`] for the file a redirection names: without pathname
/// expansion in POSIX mode when the shell is not interactive, as Bash's (`echo x > *.txt`
/// writes `*.txt`). It wrote the one file the pattern matched.
pub(crate) async fn full_expand_redirection_target(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<Vec<String>, error::Error> {
    let unglobbed = shell.options().posix_mode && !shell.options().interactive;
    let mut expander = WordExpander::new(shell, params);
    expander.disable_pathname_expansion |= unglobbed;
    expander.full_expand_with_splitting(word_str.as_ref()).await
}

/// [`full_expand_and_split_word`] for a word of a command, a `for` list or a `case`: one
/// shaped like an assignment (`prefix=~/x`) gets tilde expansion after its `=` and its
/// `:`s, as in Bash outside POSIX mode (LANG-24). An array literal's elements do not.
pub(crate) async fn full_expand_and_split_command_word(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<Vec<String>, error::Error> {
    if is_plain_literal(word_str.as_ref()) {
        return Ok(vec![word_str.as_ref().to_owned()]);
    }
    let mut expander = WordExpander::new(shell, params);
    expander.parser_options.tilde_expansion_in_assignment_words =
        !expander.parser_options.posix_mode;
    expander.full_expand_with_splitting(word_str.as_ref()).await
}

/// Whether `word` can only expand to itself, as one field: it has no quoting, no `$` or
/// backquote, no brace, tilde or glob character, nothing a backslash or history could
/// act on. Most command words are such (`echo`, `-la`, `src/main.rs`, `key=value`), and
/// each went through the whole expander, an eighth of an `echo` loop's time.
fn is_plain_literal(word: &str) -> bool {
    !word.is_empty()
        && word.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'-' | b'_' | b'.' | b'/' | b':' | b',' | b'@' | b'%' | b'+' | b'='
                )
        })
}

/// [`full_expand_and_split_command_word`] with no pathname expansion: for the words after
/// a program that globs for itself (D81, `shopt winglob`).
pub(crate) async fn full_expand_and_split_command_word_unglobbed(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<Vec<String>, error::Error> {
    if is_plain_literal(word_str.as_ref()) {
        return Ok(vec![word_str.as_ref().to_owned()]);
    }
    let mut expander = WordExpander::new(shell, params);
    expander.parser_options.tilde_expansion_in_assignment_words =
        !expander.parser_options.posix_mode;
    expander.disable_pathname_expansion = true;
    expander.full_expand_with_splitting(word_str.as_ref()).await
}

/// [`basic_expand_word`] for the word a `case` tests, with the tilde expansion of
/// [`full_expand_and_split_command_word`].
pub(crate) async fn basic_expand_command_word(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<String, error::Error> {
    let mut expander = WordExpander::new(shell, params);
    // Bash performs no brace expansion in this context.
    expander.disable_brace_expansion = true;
    expander.parser_options.tilde_expansion_in_assignment_words =
        !expander.parser_options.posix_mode;
    expander.basic_expand_to_str(word_str.as_ref()).await
}

/// Apply tilde-expansion, parameter expansion, command substitution, and arithmetic expansion;
/// then perform field splitting and pathname expansion on the result.
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The word to expand, as a string.
/// * `options` - Options to customize the behavior of the expander.
pub(crate) async fn full_expand_and_split_word_with_options(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
    options: &ExpanderOptions,
) -> Result<Vec<String>, error::Error> {
    let mut expander = WordExpander::new_from_options(shell, params, options);
    expander.full_expand_with_splitting(word_str.as_ref()).await
}

/// Expands a word in assignment context (enables tilde-after-colon expansion).
///
/// # Arguments
///
/// * `shell` - The shell in which to perform expansion.
/// * `params` - The execution parameters to use during expansion.
/// * `word_str` - The word to expand, as a string.
pub(crate) async fn basic_expand_assignment_word(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    word_str: impl AsRef<str>,
) -> Result<String, error::Error> {
    let mut expander = WordExpander::new(shell, params);
    // Bash performs no brace expansion in this context.
    expander.disable_brace_expansion = true;
    expander.parser_options.tilde_expansion_after_colon = true;
    expander.basic_expand_to_str(word_str.as_ref()).await
}

/// Assigns a value to a named parameter.
///
/// # Arguments
///
/// * `shell` - The shell in which to perform the assignment.
/// * `params` - The execution parameters to use during the assignment.
/// * `name` - The name of the parameter to assign to. May be a variable name, or a more complex,
///   assignable parameter expression (e.g., an array element).
/// * `value` - The value to assign to the parameter.
pub async fn assign_to_named_parameter(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    name: &str,
    value: String,
) -> Result<(), error::Error> {
    let parser_options = shell.parser_options();
    let mut expander = WordExpander::new(shell, params);
    let parameter = cash_parser::word::parse_parameter(name, &parser_options)?;
    expander.assign_to_parameter(&parameter, value).await?;
    Ok(())
}

/// Like [`assign_to_named_parameter`], for a builtin (`printf -v`, `wait -p`).
///
/// A subscript in the name the caller spelled is resolved by [`resolve_subscript`],
/// so `array_expand_once` applies and no command runs.
pub async fn assign_to_named_parameter_in_builtin(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    name: &str,
    value: String,
) -> Result<(), error::Error> {
    let parameter = cash_parser::word::parse_parameter(name, &shell.parser_options())?;
    if let cash_parser::word::Parameter::NamedWithIndex { name, index } = &parameter {
        let expand_once = shell.options().assoc_expand_once;
        let index = resolve_subscript(shell, params, name, index, false, expand_once).await?;
        return shell.assign_variable(
            name,
            Some(index),
            variables::ShellValueLiteral::Scalar(value),
        );
    }
    WordExpander::new(shell, params)
        .assign_to_parameter(&parameter, value)
        .await?;
    Ok(())
}

/// Resolves the subscript of a `name[subscript]` that reached a builtin as an argument.
///
/// `unset 'a[$i]'`, `read 'a[$i]'`, `declare 'a[$i]=v'`, `[[ -v 'a[$i]' ]]`: the text was
/// already expanded once as a word, and Bash expands it again here.
///
/// An indexed subscript is expanded, then evaluated as arithmetic; an associative one is
/// expanded and used as the key. With `expand_once` (`array_expand_once` in the builtins
/// that honour it) neither is expanded again, so an indexed `$i` is an arithmetic error,
/// as in Bash 5.3. `associative` treats `name` as associative even before it exists
/// (`declare -A`).
///
/// cash: a command substitution met in this second expansion is refused, not run. The
/// text has usually been expanded once already, so it can hold a variable's value:
/// `unset "a[$key]"` with `key='$(cmd)'` runs `cmd` in Bash, its best-known array
/// injection. Parameters and `$((…))` are expanded as Bash expands them (spec §4, as
/// divergence 27 does for arithmetic).
pub async fn resolve_subscript(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    name: &str,
    index: &str,
    associative: bool,
    expand_once: bool,
) -> Result<String, error::Error> {
    if !expand_once && runs_a_command(index) {
        return Err(
            error::ErrorKind::CommandSubstitutionInSubscript(format!("{name}[{index}]")).into(),
        );
    }
    let associative = associative
        || shell
            .env()
            .get(name)
            .is_some_and(|(_, var)| var.is_associative(shell));
    if associative {
        return if expand_once {
            Ok(index.to_owned())
        } else {
            basic_expand_word(shell, params, index).await
        };
    }
    let value = if expand_once {
        let expression = cash_parser::arithmetic::parse(index)
            .map_err(|e| arithmetic::syntax_error(index, e.arithmetic_offset()))?;
        shell.eval_arithmetic(&expression)?
    } else {
        arithmetic::expand_and_eval(shell, params, index, false).await?
    };
    Ok(value.to_string())
}

/// Whether expanding `text` would run a command, anywhere in it, nested ones included:
/// a backquote; a `$(` that does not open `$((`; a `$((` that the parser takes for a
/// command substitution after all (`$((cmd) )`, as Bash does); or a `${ cmd; }` or
/// `${| cmd; }` current-shell substitution, which no parameter expansion looks like.
fn runs_a_command(text: &str) -> bool {
    text.contains('`')
        || text.match_indices("$(").any(|(at, _)| {
            let from = text.get(at..).unwrap_or_default();
            !from.starts_with("$((") || !opens_arithmetic(from)
        })
        || text.match_indices("${").any(|(at, _)| {
            text.get(at + 2..)
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c == '|' || c.is_whitespace())
        })
}

/// Whether `text`, which starts `$((`, opens arithmetic rather than a command
/// substitution of a subshell. Text that does not parse counts as a command.
fn opens_arithmetic(text: &str) -> bool {
    cash_parser::word::parse(text, &cash_parser::ParserOptions::default()).is_ok_and(|pieces| {
        pieces.first().is_some_and(|first| {
            matches!(
                first.piece,
                cash_parser::word::WordPiece::ArithmeticExpression(_)
            )
        })
    })
}

struct WordExpander<'a, SE: extensions::ShellExtensions> {
    /// The shell in which to perform expansion.
    shell: &'a mut Shell<SE>,
    /// The execution parameters to use during expansion.
    params: &'a ExecutionParameters,
    /// The parser options to use during expansion.
    parser_options: cash_parser::ParserOptions,
    /// Whether to disable brace expansion.
    disable_brace_expansion: bool,
    /// Whether to disable command substitutions.
    disable_command_substitutions: bool,
    /// Whether to disable pathname expansion (globbing).
    disable_pathname_expansion: bool,
    /// How to handle backslash-escape sequences encountered outside of any
    /// explicit quoting. See [`UnquotedBackslashHandling`] for details.
    unquoted_backslash_handling: UnquotedBackslashHandling,
    /// Whether we are currently expanding inside a double-quoted context.
    in_double_quotes: bool,
    /// Whether the top level of the word is read with quotes as literal characters,
    /// and by which rules. `None` for an ordinary word.
    literal_quotes: Option<LiteralQuotes>,
    /// Whether the word is a here-document's body, whose `${v-word}` words are read as
    /// inside double quotes, but for `$'...'`.
    heredoc: bool,
    /// Whether the word is the prefix Tab completes ([`ExpanderOptions::completing`]).
    completing: bool,
}

/// cash (D53): whether the unquoted relative word `word`, spelled the Windows way
/// (`dist\windows`), means the path it spells: at the prompt with `winpaths`, when the
/// path exists and the word Bash makes of it (`distwindows`) names nothing. `cd
/// dist\windows` reached `cd` as `distwindows`, and Tab on `dist\win` found nothing (the
/// user, 2026-11-05). Bash's reading wins where it names something, so a file `ab` keeps
/// `a\b` meaning it; where neither reading names anything, Bash's holds too, so `v\1`
/// beside a directory `v` is still `v1`. A word with a wildcard names what the glob
/// finds, and needs only its directory. When `completing`, the word is a prefix and only
/// its directory must exist (`dist\win`); `dist\` typed for Tab names the directory in
/// both readings, and its backslash says what is wanted is inside it.
pub(crate) fn takes_relative_backslash_path<SE: extensions::ShellExtensions>(
    shell: &Shell<SE>,
    word: &str,
    completing: bool,
) -> bool {
    if !shell.options().windows_drive_paths {
        return false;
    }
    let Some((windows, bash)) = cash_parser::word::relative_backslash_readings(word) else {
        return false;
    };
    let directory = windows
        .rsplit_once('/')
        .map_or(".", |(directory, _)| directory);
    if !shell.absolute_path(Path::new(directory)).is_dir() {
        return false;
    }
    if word.ends_with('\\') {
        return completing;
    }
    if shell.absolute_path(Path::new(&bash)).exists() {
        return false;
    }
    completing || windows.contains(['*', '?']) || shell.absolute_path(Path::new(&windows)).exists()
}

/// The top-level syntaxes in which `"` and `'` are literal characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiteralQuotes {
    /// A heredoc body: only `\$`, `` \` `` and `\\` are escapes.
    Heredoc,
    /// A prompt string's second pass (bash's `Q_DOUBLE_QUOTES`): every `\X` reaches the
    /// expander, whose [`UnquotedBackslashHandling::DoubleQuoted`] keeps or drops it.
    Prompt,
}

impl<'a, SE: extensions::ShellExtensions> WordExpander<'a, SE> {
    pub const fn new(shell: &'a mut Shell<SE>, params: &'a ExecutionParameters) -> Self {
        let parser_options = shell.word_parser_options();
        Self {
            shell,
            params,
            parser_options,
            disable_brace_expansion: false,
            disable_command_substitutions: false,
            disable_pathname_expansion: false,
            unquoted_backslash_handling: UnquotedBackslashHandling::Strip,
            in_double_quotes: false,
            literal_quotes: None,
            heredoc: false,
            completing: false,
        }
    }

    pub const fn new_from_options(
        shell: &'a mut Shell<SE>,
        params: &'a ExecutionParameters,
        options: &ExpanderOptions,
    ) -> Self {
        let mut parser_options = shell.word_parser_options();

        if !options.tilde_expand {
            parser_options.tilde_expansion_at_word_start = false;
            parser_options.tilde_expansion_after_colon = false;
        }

        Self {
            shell,
            params,
            parser_options,
            disable_brace_expansion: !options.brace_expand,
            disable_command_substitutions: !options.execute_command_substitutions,
            disable_pathname_expansion: !options.pathname_expand,
            unquoted_backslash_handling: options.unquoted_backslash_handling,
            in_double_quotes: false,
            literal_quotes: None,
            heredoc: false,
            completing: options.completing,
        }
    }

    /// Apply tilde-expansion, parameter expansion, command substitution, and arithmetic expansion.
    pub async fn basic_expand_to_str(&mut self, word: &str) -> Result<String, error::Error> {
        let expansion = self.basic_expand(word).await?;
        Ok(self.fields_to_string(expansion))
    }

    /// [`Self::basic_expand_to_str`] for a pattern replacement, with what was quoted
    /// marked by [`mark_quoted_replacement_text`].
    async fn basic_expand_replacement(&mut self, word: &str) -> Result<String, error::Error> {
        let mut expansion = self.basic_expand(word).await?;
        for field in &mut expansion.fields {
            let pieces = std::mem::take(&mut field.0);
            field.0 = pieces
                .into_iter()
                .map(|piece| ExpansionPiece::Splittable(mark_quoted_replacement_text(piece)))
                .collect();
        }
        Ok(self.fields_to_string(expansion))
    }

    /// Join an [`Expansion`]'s fields into a single string for scalar
    /// (non-field-splitting) contexts, following bash rules: `$*`/`${a[*]}`
    /// (`concatenate=true`) join with the first character of IFS, while
    /// `$@`/`${a[@]}` join with a space. A single field (the common case) is
    /// unaffected. Without this, e.g. `x=${arr[*]}` under `IFS=:` would yield
    /// `a b c` instead of bash's `a:b:c`.
    fn fields_to_string(&self, expansion: Expansion) -> String {
        let joiner = self.fields_joiner(&expansion);
        expansion
            .fields
            .into_iter()
            .map(String::from)
            .join(joiner.as_str())
    }

    /// What an [`Expansion`]'s fields are joined with where they are not split: the first
    /// character of IFS for `$*`/`${a[*]}`, a space for `$@`/`${a[@]}`.
    fn fields_joiner(&self, expansion: &Expansion) -> String {
        if expansion.concatenate {
            self.shell.ifs_joiner()
        } else {
            String::from(' ')
        }
    }

    async fn basic_expand_opt_pattern(
        &mut self,
        word: Option<&str>,
    ) -> Result<Option<patterns::Pattern>, error::Error> {
        if let Some(word) = word {
            let pattern = self
                .basic_expand_pattern(word)
                .await?
                .set_extended_globbing(self.parser_options.enable_extended_globbing);

            Ok(Some(pattern))
        } else {
            Ok(None)
        }
    }

    async fn basic_expand_pattern(
        &mut self,
        word: &str,
    ) -> Result<patterns::Pattern, error::Error> {
        let expansion = self.basic_expand(word).await?;

        // Fields join as in a scalar context: `$*` with IFS's first character, `$@` with a
        // space, as Bash joins them. `$*` joined with a space, so `case aa-bb in $*)` with
        // `IFS=-` did not match.
        let joiner = self.fields_joiner(&expansion);
        #[expect(unstable_name_collisions)]
        let pattern_pieces: Vec<_> = expansion
            .fields
            .into_iter()
            .map(|field| {
                field
                    .0
                    .into_iter()
                    .map(patterns::PatternPiece::from)
                    .collect::<Vec<_>>()
            })
            .intersperse(vec![patterns::PatternPiece::Literal(joiner)])
            .flatten()
            .collect();

        let pattern = patterns::Pattern::from(pattern_pieces);

        Ok(pattern)
    }

    async fn basic_expand_regex(
        &mut self,
        word: &str,
    ) -> Result<crate::regex::Regex, error::Error> {
        let expansion = self.basic_expand(word).await?;

        // Fields join as in a pattern ([`Self::fields_joiner`]).
        let joiner = self.fields_joiner(&expansion);
        #[expect(unstable_name_collisions)]
        let regex_pieces: Vec<_> = expansion
            .fields
            .into_iter()
            .map(|field| {
                field
                    .0
                    .into_iter()
                    .map(crate::regex::RegexPiece::from)
                    .collect::<Vec<_>>()
            })
            .intersperse(vec![crate::regex::RegexPiece::Literal(joiner)])
            .flatten()
            .collect();

        Ok(crate::regex::Regex::from(regex_pieces)
            .set_case_insensitive(self.shell.options().case_insensitive_conditionals))
    }

    /// Apply tilde-expansion, parameter expansion, command substitution, and arithmetic expansion;
    /// yield pieces that could be further processed.
    async fn basic_expand(&mut self, word: &str) -> Result<Expansion, error::Error> {
        tracing::debug!(target: trace_categories::EXPANSION, "Basic expanding: '{word}'");

        // Quick short circuit to avoid more expensive parsing. The characters below are
        // understood to be the *only* ones indicative of *possible* expansion. There's
        // still a possibility no expansion needs to be done, but that's okay; we'll still
        // yield a correct result.
        let expansion_chars: &[char] = if self.literal_quotes.is_some() {
            // Heredoc bodies and prompts treat quotes as literal; only $, `, and \ trigger
            // expansion.
            &['$', '`', '\\']
        } else {
            &['$', '`', '\\', '\'', '\"', '~', '{']
        };
        // A process substitution inside the word (`--file=<(cmd)`) is one too.
        let has_substitution =
            self.literal_quotes.is_none() && (word.contains("<(") || word.contains(">("));
        if !word.contains(expansion_chars) && !has_substitution {
            return Ok(Expansion::from(ExpansionPiece::UnquotedLiteral(
                word.to_owned(),
            )));
        }

        // Apply brace expansion first, before anything else (not applicable to heredoc bodies).
        // Bash performs it before every other expansion and each result is a word of its
        // own; that is what keeps the results separate when IFS lacks a space.
        let Some(brace_words) = self.brace_expand_if_needed(word) else {
            return self.expand_unbraced_word(word).await;
        };

        tracing::debug!(target: trace_categories::EXPANSION, "  => brace expanded to {brace_words:?}");

        // A single result (e.g. `{2..2}`) keeps the inner expansion's properties, such as
        // the `concatenate` flag of "${arr[@]}". With several results each one contributes
        // its fields and array semantics don't propagate.
        if let [only] = brace_words.as_slice() {
            return self.expand_unbraced_word(only).await;
        }

        let mut fields = vec![];
        for brace_word in &brace_words {
            fields.extend(self.expand_unbraced_word(brace_word).await?.fields);
        }

        Ok(Expansion {
            fields,
            ..Expansion::default()
        })
    }

    /// Apply tilde-expansion, parameter expansion, command substitution and arithmetic
    /// expansion to a word that contains no brace expression (or is one result of one).
    async fn expand_unbraced_word(&mut self, word: &str) -> Result<Expansion, error::Error> {
        // Literal quotes only affect top-level parsing; recursive expansion of
        // parameter words (e.g., ${var:-"default"}) uses normal semantics.
        let pieces = match self.literal_quotes.take() {
            Some(LiteralQuotes::Heredoc) => {
                cash_parser::word::parse_heredoc(word, &self.parser_options)?
            }
            Some(LiteralQuotes::Prompt) => {
                cash_parser::word::parse_prompt_word(word, &self.parser_options)?
            }
            None if takes_relative_backslash_path(self.shell, word, self.completing) => {
                let mut options = self.parser_options.clone();
                options.relative_backslash_paths = true;
                cash_parser::word::parse(word, &options)?
            }
            None => cash_parser::word::parse(word, &self.parser_options)?,
        };

        let mut expansions = Vec::with_capacity(pieces.len());
        for piece in pieces {
            expansions.push(self.expand_word_piece(piece.piece).await?);
        }

        Ok(coalesce_expansions(expansions))
    }

    /// Expand a word used inside a parameter expansion (like the word in ${param:+word}).
    /// When we're already inside double-quotes, we preserve literal backslashes and quotes
    /// (except those escaped in ways valid in double-quotes) but still expand parameters,
    /// command substitutions, and arithmetic.
    async fn expand_parameter_word(&mut self, word: &str) -> Result<Expansion, error::Error> {
        let mut expansion = if self.in_double_quotes || self.heredoc {
            // Inside double quotes, and in a here-document, the word is double-quoted text
            // in which `'` and `~` are characters and a `"` opens a nested quoted part, as in
            // Bash (`"${v-"'x'"}"` is `'x'`, `"${v-'"'x}"` is `''x`); a `\}` is a `}`.
            let pieces = cash_parser::word::parse_quoted_parameter_word(
                &unescape_closing_brace(word),
                &self.parser_options,
                self.heredoc,
            )?;
            let mut expansion = self
                .expand_word_piece(cash_parser::word::WordPiece::DoubleQuotedSequence(pieces))
                .await?;
            // A `"$@"` of no parameters in the word leaves the quoted empty string, as in
            // Bash: `"${foo:-$@}"` is one word, empty.
            if expansion.fields.is_empty() {
                expansion
                    .fields
                    .push(WordField::from(ExpansionPiece::Unsplittable(String::new())));
            }
            expansion
        } else {
            // When not inside double-quotes, perform normal expansion with quote removal; a
            // tilde after a `=` or `:` is a character there, as in Bash (`${A:=PATH=~/bin}`).
            let options = self.parser_options.clone();
            self.parser_options.tilde_expansion_in_assignment_words = false;
            self.parser_options.tilde_expansion_after_colon = false;
            let expansion = self.basic_expand(word).await;
            self.parser_options = options;
            expansion?
        };

        // The word becomes part of the parameter expansion's result, which bash
        // field-splits as a whole: `${x:-a:b}` under `IFS=:` is two fields.
        for field in &mut expansion.fields {
            for piece in &mut field.0 {
                if let ExpansionPiece::UnquotedLiteral(s) = piece {
                    *piece = ExpansionPiece::Splittable(std::mem::take(s));
                }
            }
        }

        Ok(expansion)
    }

    /// Performs brace expansion on the word, yielding the resulting words, or `None` if
    /// the word contains no brace expression.
    fn brace_expand_if_needed(&self, word: &str) -> Option<Vec<String>> {
        // We perform a non-authoritative check to see if the string *may* contain braces
        // to expand. There may be false positives, but must be no false negatives.
        if self.disable_brace_expansion
            || !self.shell.options().perform_brace_expansion
            || !may_contain_braces_to_expand(word)
        {
            return None;
        }

        let brace_expansion_pieces =
            match cash_parser::word::parse_brace_expansions(word, &self.parser_options) {
                Ok(Some(pieces)) => pieces,
                Ok(None) => return None,
                Err(err) => {
                    tracing::error!("failed to parse for brace expansion: {err:?}");
                    return None;
                }
            };

        tracing::debug!(target: trace_categories::EXPANSION, "Brace expansion pieces: {brace_expansion_pieces:?}");

        // An alternative that expands to nothing yields no word at all (like any other
        // unquoted empty expansion); `{a,}` is just `a`.
        let words = braceexpansion::generate_and_combine_brace_expansions(brace_expansion_pieces)
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();

        Some(words)
    }

    /// Apply tilde-expansion, parameter expansion, command substitution, and arithmetic expansion;
    /// then perform field splitting and pathname expansion.
    pub async fn full_expand_with_splitting(
        &mut self,
        word: &str,
    ) -> Result<Vec<String>, error::Error> {
        // Perform basic expansion first.
        let basic_expansion = self.basic_expand(word).await?;

        // Then split.
        let fields: Vec<WordField> = fieldsplit::split_fields(&self.shell.ifs(), basic_expansion);

        // Now expand pathnames if necessary. This also unquotes as a side effect.
        // We also know a length that the vector may be at minimally.
        let mut result = Vec::with_capacity(fields.len());
        for field in fields {
            if self.disable_pathname_expansion || self.shell.options().disable_filename_globbing {
                result.push(String::from(field));
            } else {
                result.extend(self.expand_pathnames_in_field(field)?);
            }
        }

        Ok(result)
    }

    fn expand_pathnames_in_field(&mut self, field: WordField) -> Result<Vec<String>, error::Error> {
        let pattern = patterns::Pattern::from(field.clone())
            .set_extended_globbing(self.parser_options.enable_extended_globbing)
            .set_globstar(self.shell.options().enable_star_star_glob)
            .set_case_insensitive(self.shell.options().case_insensitive_pathname_expansion);

        // A GLOBIGNORE that is set and not empty takes the names its patterns match out of
        // what a glob finds, `.` and `..` always, and has dotglob on, as in Bash.
        let ignored: Vec<IgnoredNames> = if pattern.globs() {
            self.shell.follow_globignore();
            self.shell.env_str("GLOBIGNORE").map_or_default(|value| {
                globignore_patterns(&value)
                    .into_iter()
                    .filter(|pattern| !pattern.is_empty())
                    .map(|pattern| {
                        IgnoredNames::new(pattern, |part| {
                            patterns::Pattern::from(part)
                                .set_extended_globbing(self.parser_options.enable_extended_globbing)
                                .set_case_insensitive(
                                    self.shell.options().case_insensitive_pathname_expansion,
                                )
                        })
                    })
                    .collect()
            })
        } else {
            Vec::new()
        };
        let globignore = !ignored.is_empty();

        let options = patterns::FilenameExpansionOptions {
            require_dot_in_pattern_to_match_dot_files: !self.shell.options().glob_matches_dotfiles,
            include_dot_and_dotdot: !self.shell.options().glob_skip_dots && !globignore,
            unix_paths: self.shell.options().unix_paths,
            anchor: cash_win32::path::drive_root(self.shell.working_dir()),
        };

        // On error (e.g. malformed pattern), default to NoGlob so the field
        // passes through as a literal rather than triggering failglob.
        let mut expansion = pattern
            .expand(
                self.shell.working_dir(),
                Some(&patterns::Pattern::accept_all_expand_filter),
                &options,
            )
            .unwrap_or_default();
        if globignore && let patterns::PatternExpansionResult::Expanded(paths) = &mut expansion {
            paths.retain(|path| {
                let name = path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(path);
                name != "." && name != ".." && !ignored.iter().any(|names| names.matches(path))
            });
        }

        if expansion.is_unmatched_glob()
            && self.shell.options().fail_expansion_on_globs_without_match
        {
            let field_str = String::from(field);
            return Err(error::ErrorKind::NoMatch(field_str).into());
        }

        let globbed = matches!(expansion, patterns::PatternExpansionResult::Expanded(_));
        let mut paths = expansion.into_paths();
        if globbed && paths.len() > 1 {
            let globsort = self.shell.env_str("GLOBSORT");
            crate::globsort::sort_results(&mut paths, globsort.as_deref(), |path| {
                self.shell.absolute_path(path)
            });
        }
        if paths.is_empty() {
            if self.shell.options().expand_non_matching_patterns_to_null {
                Ok(vec![])
            } else {
                Ok(vec![String::from(field)])
            }
        } else {
            Ok(paths)
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one match arm per word-piece kind; splitting it would scatter the \
                  grammar across helpers without making any arm easier to read"
    )]
    #[async_recursion::async_recursion]
    async fn expand_word_piece(
        &mut self,
        word_piece: cash_parser::word::WordPiece,
    ) -> Result<Expansion, error::Error> {
        let expansion: Expansion = match word_piece {
            cash_parser::word::WordPiece::Text(s) => {
                Expansion::from(ExpansionPiece::UnquotedLiteral(s))
            }
            cash_parser::word::WordPiece::SingleQuotedText(s) => {
                Expansion::from(ExpansionPiece::Unsplittable(s))
            }
            cash_parser::word::WordPiece::AnsiCQuotedText(s) => {
                let (expanded, _) = escape::expand_backslash_escapes(
                    s.as_str(),
                    escape::EscapeExpansionMode::AnsiCQuotes,
                )?;
                Expansion::from(ExpansionPiece::Unsplittable(
                    String::from_utf8_lossy(expanded.as_slice()).into_owned(),
                ))
            }
            cash_parser::word::WordPiece::DoubleQuotedSequence(pieces)
            | cash_parser::word::WordPiece::GettextDoubleQuotedSequence(pieces) => {
                let pieces_is_empty = pieces.is_empty();

                // Save the previous state and set the flag
                let previously_in_double_quotes = self.in_double_quotes;
                self.in_double_quotes = true;

                // Process pieces; don't inspect the result yet, so we can make
                // sure we restore the previous value of the 'in_double_quotes' flag.
                let result = self.process_double_quoted_pieces(pieces).await;

                // Restore the previous state
                self.in_double_quotes = previously_in_double_quotes;

                // Now we can inspect the result.
                let mut fields = result?;

                // If there were no pieces, then make sure we yield a single field containing an
                // empty, unsplittable string.
                if pieces_is_empty {
                    fields.push(WordField::from(ExpansionPiece::Unsplittable(String::new())));
                }

                Expansion {
                    fields,
                    concatenate: false,
                    undefined: false,
                    kind: ExpansionKind::String,
                }
            }
            cash_parser::word::WordPiece::TildeExpansion(tilde_expr) => {
                Expansion::from(ExpansionPiece::Unsplittable(
                    self.expand_tilde_expression(&tilde_expr)?.to_string(),
                ))
            }
            cash_parser::word::WordPiece::ParameterExpansion(p) => {
                self.expand_parameter_expr(p).await?
            }
            cash_parser::word::WordPiece::ProcessSubstitution { kind, command } => {
                // Its path is one field, never split or matched as a pattern.
                let path = crate::interp::start_word_process_substitution(
                    self.shell,
                    self.params,
                    &kind,
                    &command,
                )
                .await?;
                Expansion::from(ExpansionPiece::Unsplittable(path))
            }
            cash_parser::word::WordPiece::BackquotedCommandSubstitution(s)
            | cash_parser::word::WordPiece::CommandSubstitution(s) => {
                let mut cmd_output = if !self.disable_command_substitutions {
                    commands::invoke_command_in_subshell_and_get_output(self.shell, self.params, s)
                        .await?
                } else {
                    String::new()
                };

                // Strips null bytes from command substitution output for compatibility.
                if cmd_output.contains('\0') {
                    writeln!(
                        self.params.stderr(self.shell),
                        "warning: command substitution: ignored null byte in input",
                    )?;
                    cmd_output.retain(|c| c != '\0');
                }

                // We trim trailing newlines, per spec.
                //
                // cash (D20): on Windows a CRLF terminator must lose its `\r` too.
                // Otherwise `v=$(python get_version.py)` yields "1.2.0\r", and
                // `[ "$v" = "1.2.0" ]` fails while *printing identically*, because the
                // `\r` merely returns the cursor. Python, .NET, classic Win32 tools and
                // cmd.exe all emit CRLF and cannot be fixed at their source.
                let trimmed_len = cash_win32::text::trim_substitution_output(&cmd_output).len();
                cmd_output.truncate(trimmed_len);

                Expansion::from(ExpansionPiece::Splittable(cmd_output))
            }
            cash_parser::word::WordPiece::CurrentShellCommandSubstitution { command, reply } => {
                let mut params = self.params.clone();
                params.process_group_policy = crate::ProcessGroupPolicy::SameProcessGroup;
                let output = if reply {
                    // The REPLY form has a temporary local REPLY and leaves stdout alone.
                    let mut scope = env::ScopeGuard::new(self.shell, env::EnvironmentScope::Local);
                    scope.shell().env_mut().add(
                        "REPLY",
                        crate::variables::ShellVariable::new(String::new()),
                        env::EnvironmentScope::Local,
                    )?;
                    scope.shell().note_current_shell_substitution(true);
                    let result = scope
                        .shell()
                        .run_string(
                            command,
                            &crate::SourceInfo::from("current-shell substitution"),
                            &params,
                        )
                        .await;
                    scope.shell().note_current_shell_substitution(false);
                    let result = result?;
                    scope.shell().set_last_exit_status(result.exit_code.into());
                    if matches!(
                        result.next_control_flow,
                        crate::ExecutionControlFlow::ExitShell
                    ) {
                        return Err(error::ErrorKind::ExitShell(result.exit_code.into()).into());
                    }
                    let shell = scope.shell();
                    shell
                        .env()
                        .get("REPLY")
                        .and_then(|(_, var)| var.value().try_get_cow_str(shell))
                        .unwrap_or_default()
                        .into_owned()
                } else {
                    let (mut reader, writer) = std::io::pipe()?;
                    params.set_fd(crate::openfiles::OpenFiles::STDOUT_FD, writer.into());
                    // Bytes that are not UTF-8 become U+FFFD, as in `$(...)`.
                    let read_task = tokio::task::spawn_blocking(move || {
                        let mut bytes = Vec::new();
                        std::io::Read::read_to_end(&mut reader, &mut bytes)?;
                        Ok::<_, std::io::Error>(match String::from_utf8(bytes) {
                            Ok(text) => text,
                            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
                        })
                    });
                    self.shell.note_current_shell_substitution(true);
                    let run_result = self
                        .shell
                        .run_string(
                            command,
                            &crate::SourceInfo::from("current-shell substitution"),
                            &params,
                        )
                        .await;
                    self.shell.note_current_shell_substitution(false);
                    drop(params);
                    let mut output = read_task.await??;
                    let result = run_result?;
                    self.shell.set_last_exit_status(result.exit_code.into());
                    // It runs in the shell itself: an `exit` in it ends the shell, as in
                    // Bash. It ended the substitution only.
                    if matches!(
                        result.next_control_flow,
                        crate::ExecutionControlFlow::ExitShell
                    ) {
                        return Err(error::ErrorKind::ExitShell(result.exit_code.into()).into());
                    }
                    output.truncate(cash_win32::text::trim_substitution_output(&output).len());
                    output
                };
                Expansion::from(ExpansionPiece::Splittable(output))
            }
            cash_parser::word::WordPiece::EscapeSequence(s) => {
                let Some(escaped) = s.strip_prefix('\\') else {
                    // We don't ever expect this case, as it breaks our invariant--but
                    // we handle it to avoid panicking.
                    return Ok(Expansion::from(ExpansionPiece::Unsplittable(s)));
                };

                // Inside actual double-quoted text, the parser only emits an
                // EscapeSequence for `\X` where X is double-quote-escapable;
                // we always strip the backslash there.
                if self.in_double_quotes {
                    return Ok(Expansion::from(ExpansionPiece::Unsplittable(
                        escaped.to_owned(),
                    )));
                }

                match self.unquoted_backslash_handling {
                    UnquotedBackslashHandling::Strip => {
                        // Default unquoted semantics: consume the backslash.
                        Expansion::from(ExpansionPiece::Unsplittable(escaped.to_owned()))
                    }
                    UnquotedBackslashHandling::Preserve => {
                        // Preserve `\X` verbatim (e.g., for pattern syntax).
                        Expansion::from(ExpansionPiece::Splittable(s))
                    }
                    UnquotedBackslashHandling::DoubleQuoted => {
                        // `\<newline>` is a line continuation: both characters
                        // are consumed.
                        if escaped.starts_with('\n') {
                            Expansion::from(ExpansionPiece::Unsplittable(String::new()))
                        } else if escaped.starts_with(DOUBLE_QUOTED_ESCAPE_CHARS) {
                            // Consume the backslash; preserve the next char.
                            Expansion::from(ExpansionPiece::Unsplittable(escaped.to_owned()))
                        } else {
                            // Preserve both characters.
                            Expansion::from(ExpansionPiece::Unsplittable(s))
                        }
                    }
                }
            }
            cash_parser::word::WordPiece::ArithmeticExpression(e) => Expansion::from(
                ExpansionPiece::Splittable(self.expand_arithmetic_expr(e).await?),
            ),
            cash_parser::word::WordPiece::BadSubstitution(message) => {
                return Err(error::ErrorKind::BadSubstitutionText(message).into());
            }
        };

        Ok(expansion)
    }

    fn expand_tilde_expression(
        &self,
        tilde_expr: &cash_parser::word::TildeExpr,
    ) -> Result<Cow<'_, str>, error::Error> {
        match tilde_expr {
            // The directories a tilde names are spelled as the shell shows paths, `/c/...`
            // under `unixpaths` (D82).
            cash_parser::word::TildeExpr::Home => {
                if let Some(home_dir) = self.shell.home_dir() {
                    Ok(Cow::Owned(self.shell.shown_path(&home_dir)))
                } else {
                    Err(error::ErrorKind::TildeWithoutValidHome.into())
                }
            }
            cash_parser::word::TildeExpr::UserHome(username) => {
                Ok(sys::users::get_user_home_dir(username).map_or_else(
                    || Cow::Owned(std::format!("~{username}")),
                    |p| Cow::Owned(self.shell.shown_path(&p)),
                ))
            }
            cash_parser::word::TildeExpr::WorkingDir => {
                Ok(Cow::Owned(self.shell.shown_working_dir()))
            }
            cash_parser::word::TildeExpr::OldWorkingDir => {
                if let Some(old_pwd) = self.shell.env_str("OLDPWD") {
                    Ok(old_pwd)
                } else {
                    Ok(Cow::Borrowed("~-"))
                }
            }
            cash_parser::word::TildeExpr::NthDirFromBottomOfDirStack { n } => {
                let dir_stack_count = self.shell.directory_stack().len();

                if let Some(dir) = self.shell.directory_stack().get(*n) {
                    Ok(Cow::Owned(self.shell.shown_path(dir)))
                } else if *n == dir_stack_count {
                    Ok(Cow::Owned(self.shell.shown_working_dir()))
                } else {
                    Ok(Cow::Owned(std::format!("~-{n}")))
                }
            }
            cash_parser::word::TildeExpr::NthDirFromTopOfDirStack { n, plus_used } => {
                if *n == 0 {
                    return Ok(Cow::Owned(self.shell.shown_working_dir()));
                }

                let dir_stack_count = self.shell.directory_stack().len();
                if dir_stack_count >= *n
                    && let Some(dir) = self.shell.directory_stack().get(dir_stack_count - *n)
                {
                    return Ok(Cow::Owned(self.shell.shown_path(dir)));
                }

                let plus_or_nothing = if *plus_used { "+" } else { "" };
                Ok(Cow::Owned(std::format!("~{plus_or_nothing}{n}")))
            }
        }
    }

    /// Helper function to process pieces within a double-quoted sequence.
    /// This ensures proper handling of concatenation and field building.
    async fn process_double_quoted_pieces(
        &mut self,
        pieces: Vec<cash_parser::word::WordPieceWithSource>,
    ) -> Result<Vec<WordField>, error::Error> {
        let mut fields: Vec<WordField> = vec![];
        let concatenation_joiner = self.shell.ifs_joiner();
        let mut empty_list = false;

        for piece in pieces {
            let Expansion {
                fields: this_fields,
                concatenate,
                ..
            } = self.expand_word_piece(piece.piece).await?;
            empty_list |= !concatenate && this_fields.is_empty();

            let fields_to_append = if concatenate {
                #[expect(unstable_name_collisions)]
                let mut concatenated: Vec<ExpansionPiece> = this_fields
                    .into_iter()
                    .map(|WordField(pieces)| {
                        pieces
                            .into_iter()
                            .map(|piece| piece.make_unsplittable())
                            .collect()
                    })
                    .intersperse(vec![ExpansionPiece::Unsplittable(
                        concatenation_joiner.clone(),
                    )])
                    .flatten()
                    .collect();

                // If there were no pieces, make sure there's an empty string after
                // concatenation.
                if concatenated.is_empty() {
                    concatenated.push(ExpansionPiece::Splittable(String::new()));
                }

                vec![WordField(concatenated)]
            } else {
                this_fields
            };

            for (i, WordField(next_pieces)) in fields_to_append.into_iter().enumerate() {
                // Flip to unsplittable.
                let mut next_pieces: Vec<_> = next_pieces
                    .into_iter()
                    .map(|piece| piece.make_unsplittable())
                    .collect();

                if i == 0
                    && let Some(WordField(last_pieces)) = fields.last_mut()
                {
                    last_pieces.append(&mut next_pieces);
                    continue;
                }

                fields.push(WordField(next_pieces));
            }
        }

        // A `"$@"` or `"${a[@]}"` of no elements takes away the quoted empty string of the
        // text beside it in the same quotes when that is empty too, as in Bash: `"$x$@"` is
        // no word, `"$x""$@"` one.
        if empty_list
            && let [WordField(pieces)] = fields.as_slice()
            && pieces.iter().all(|piece| piece.as_str().is_empty())
        {
            fields.clear();
        }

        Ok(fields)
    }

    #[expect(clippy::too_many_lines)]
    async fn expand_parameter_expr(
        &mut self,
        expr: cash_parser::word::ParameterExpr,
    ) -> Result<Expansion, error::Error> {
        #[expect(clippy::cast_possible_truncation)]
        match expr {
            cash_parser::word::ParameterExpr::Parameter {
                parameter,
                indirect,
            } => self.expand_parameter(&parameter, indirect).await,
            cash_parser::word::ParameterExpr::UseDefaultValues {
                parameter,
                indirect,
                test_type,
                default_value,
            } => {
                let expanded_parameter = self
                    .expand_parameter_allowing_unset(&parameter, indirect)
                    .await?;
                let default_value = default_value.as_ref().map_or("", |v| v.as_str());

                match (test_type, expanded_parameter.classify()) {
                    (_, ParameterState::NonZeroLength)
                    | (
                        cash_parser::word::ParameterTestType::Unset,
                        ParameterState::DefinedEmptyString,
                    ) => Ok(expanded_parameter),
                    _ => Ok(self.expand_parameter_word(default_value).await?),
                }
            }
            cash_parser::word::ParameterExpr::AssignDefaultValues {
                parameter,
                indirect,
                test_type,
                default_value,
            } => {
                let expanded_parameter = self
                    .expand_parameter_allowing_unset(&parameter, indirect)
                    .await?;
                let default_value = default_value.as_ref().map_or("", |v| v.as_str());

                match (test_type, expanded_parameter.classify()) {
                    (_, ParameterState::NonZeroLength)
                    | (
                        cash_parser::word::ParameterTestType::Unset,
                        ParameterState::DefinedEmptyString,
                    ) => Ok(expanded_parameter),
                    _ => {
                        let expanded_default = self.expand_parameter_word(default_value).await?;
                        let expanded_default_value = self.fields_to_string(expanded_default);
                        let stored = self
                            .assign_to_parameter(&parameter, expanded_default_value)
                            .await?;
                        Ok(Expansion::from(stored))
                    }
                }
            }
            cash_parser::word::ParameterExpr::IndicateErrorIfNullOrUnset {
                parameter,
                indirect,
                test_type,
                error_message,
            } => {
                let expanded_parameter = self
                    .expand_parameter_allowing_unset(&parameter, indirect)
                    .await?;
                let error_message = error_message.as_ref().map_or("", |v| v.as_str());

                match (test_type, expanded_parameter.classify()) {
                    (_, ParameterState::NonZeroLength)
                    | (
                        cash_parser::word::ParameterTestType::Unset,
                        ParameterState::DefinedEmptyString,
                    ) => Ok(expanded_parameter),
                    _ => {
                        let result = self.basic_expand_to_str(error_message).await?;
                        let message = if result.is_empty() {
                            "parameter null or not set"
                        } else {
                            result.as_str()
                        };
                        let err: error::Error = error::ErrorKind::CheckedExpansionError(format!(
                            "{}: {message}",
                            name_for_error(&parameter, false)
                        ))
                        .into();

                        // Expansion errors are fatal per POSIX spec
                        Err(err.into_fatal())
                    }
                }
            }
            cash_parser::word::ParameterExpr::UseAlternativeValue {
                parameter,
                indirect,
                test_type,
                alternative_value,
            } => {
                let expanded_parameter = self
                    .expand_parameter_allowing_unset(&parameter, indirect)
                    .await?;
                let alternative_value = alternative_value.as_ref().map_or("", |v| v.as_str());

                match (test_type, expanded_parameter.classify()) {
                    (_, ParameterState::NonZeroLength)
                    | (
                        cash_parser::word::ParameterTestType::Unset,
                        ParameterState::DefinedEmptyString,
                    ) => Ok(self.expand_parameter_word(alternative_value).await?),
                    // `"${a[@]+word}"` and `"${@+word}"` give no word when the array or
                    // the positional parameters are empty, as `"${a[@]}"` gives none:
                    // bats' `BATS_TEST_TAGS=("${tags[@]+${tags[@]}}")` held one empty tag,
                    // and printed `# tags:` under every failing test.
                    _ if matches!(
                        parameter,
                        cash_parser::word::Parameter::NamedWithAllIndices {
                            concatenate: false,
                            ..
                        } | cash_parser::word::Parameter::Special(
                            cash_parser::word::SpecialParameter::AllPositionalParameters {
                                concatenate: false
                            }
                        )
                    ) =>
                    {
                        Ok(expanded_parameter)
                    }
                    _ => Ok(Expansion::from(String::new())),
                }
            }
            cash_parser::word::ParameterExpr::ParameterLength {
                parameter,
                indirect,
            } => {
                // In bash, ${#arr[i]} returns 0 for unset elements of a
                // declared array even with `set -u`. But ${#unset_var} still
                // errors. Allow unset only for array element/all-indices
                // access on variables that exist.
                let allow_unset = match &parameter {
                    cash_parser::word::Parameter::NamedWithIndex { name, .. }
                    | cash_parser::word::Parameter::NamedWithAllIndices { name, .. } => {
                        self.shell.env().get(name).is_some()
                    }
                    _ => false,
                };
                // An index before the start fails the command, as in Bash: `[-3]: bad
                // array subscript`. Reading the element says so and goes on with nothing.
                if let cash_parser::word::Parameter::NamedWithIndex { name, index } = &parameter
                    && let Some(variable) = self.shell.env().get(name).map(|(_, var)| var.clone())
                    && !variable.is_associative(self.shell)
                {
                    let index = self.expand_array_index(index.as_str(), false).await?;
                    if let Err(e) = variable.value().get_at(&index, self.shell)
                        && matches!(e.kind(), error::ErrorKind::ArrayIndexOutOfRange(_))
                    {
                        return Err(e);
                    }
                }
                let expansion = if allow_unset {
                    self.expand_parameter_allowing_unset(&parameter, indirect)
                        .await?
                } else {
                    self.expand_parameter(&parameter, indirect).await?
                };
                Ok(Expansion::from(expansion.polymorphic_len().to_string()))
            }
            cash_parser::word::ParameterExpr::RemoveSmallestSuffixPattern {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;
                transform_expansion(expanded_parameter, async |s| {
                    patterns::remove_smallest_matching_suffix(s.as_str(), expanded_pattern.as_ref())
                        .map(|s| s.to_owned())
                })
                .await
            }
            cash_parser::word::ParameterExpr::RemoveLargestSuffixPattern {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;
                transform_expansion(expanded_parameter, async |s| {
                    patterns::remove_largest_matching_suffix(s.as_str(), expanded_pattern.as_ref())
                        .map(|s| s.to_owned())
                })
                .await
            }
            cash_parser::word::ParameterExpr::RemoveSmallestPrefixPattern {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;

                transform_expansion(expanded_parameter, async |s| {
                    patterns::remove_smallest_matching_prefix(s.as_str(), expanded_pattern.as_ref())
                        .map(|s| s.to_owned())
                })
                .await
            }
            cash_parser::word::ParameterExpr::RemoveLargestPrefixPattern {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;

                transform_expansion(expanded_parameter, async |s| {
                    patterns::remove_largest_matching_prefix(s.as_str(), expanded_pattern.as_ref())
                        .map(|s| s.to_owned())
                })
                .await
            }
            cash_parser::word::ParameterExpr::Substring {
                parameter,
                indirect,
                offset,
                length,
            } => {
                let mut expanded_parameter = self.expand_parameter(&parameter, indirect).await?;

                // If this is ${@:...} then make sure $0 is in the array being sliced.
                if matches!(
                    parameter,
                    cash_parser::word::Parameter::Special(
                        cash_parser::word::SpecialParameter::AllPositionalParameters {
                            concatenate: _
                        },
                    )
                ) {
                    let shell_name = self.shell.current_shell_name().unwrap_or_else(|| "".into());

                    expanded_parameter.fields.insert(
                        0,
                        WordField::from(ExpansionPiece::Splittable(shell_name.to_string())),
                    );
                }

                #[expect(clippy::cast_possible_wrap)]
                let expanded_parameter_len = expanded_parameter.slice_len() as i64;

                // bash has nothing to slice when the parameter is unset, or when it
                // expanded to no fields at all -- an empty array, say -- and yields an
                // empty slice without validating the offset or the length.
                if matches!(expanded_parameter.classify(), ParameterState::Undefined) {
                    return Ok(expanded_parameter.polymorphic_subslice(0, 0));
                }

                // A negative offset counts back from the end of the offset space: -1
                // addresses the last character or position, or -- for an indexed array --
                // the highest subscript.
                let mut expanded_offset = offset.eval(self.shell, self.params, false).await?;
                if expanded_offset < 0 {
                    expanded_offset += expanded_parameter.kind.offset_space(expanded_parameter_len);
                }

                // bash validates the offset before it looks at the length: an offset that is
                // out of range -- still negative after counting back from the end, or at or
                // past the end -- yields an empty slice, whatever the length says.
                if expanded_offset < 0
                    || expanded_offset
                        >= expanded_parameter.kind.offset_limit(expanded_parameter_len)
                {
                    return Ok(expanded_parameter.polymorphic_subslice(0, 0));
                }

                // Offsets are validated in the space they were written in; from here on we
                // need a position in the element list.
                let expanded_offset = expanded_parameter.kind.offset_to_position(expanded_offset);

                let end_offset = if let Some(length) = length {
                    let expanded_length = length.eval(self.shell, self.params, false).await?;

                    if expanded_length < 0 {
                        // For a string, a negative length says where the slice *ends*,
                        // counting back from the end of the value, instead of how long it
                        // is: `${s:2:-2}` on `abcdefgh` ends at index 6, giving `cdef`. bash
                        // has no such reading for an array, and rejects a negative length
                        // there outright.
                        let end_offset = expanded_parameter_len + expanded_length;
                        if expanded_parameter.kind.is_array() || end_offset < expanded_offset {
                            return Err(error::ErrorKind::CheckedExpansionError(format!(
                                "{expanded_length}: substring expression < 0"
                            ))
                            .into());
                        }
                        end_offset
                    } else {
                        min(
                            expanded_offset.saturating_add(expanded_length),
                            expanded_parameter_len,
                        )
                    }
                } else {
                    expanded_parameter_len
                };

                #[expect(clippy::cast_sign_loss)]
                Ok(expanded_parameter
                    .polymorphic_subslice(expanded_offset as usize, end_offset as usize))
            }
            cash_parser::word::ParameterExpr::Transform {
                parameter,
                indirect,
                op: ParameterTransformOp::ToAttributeFlags,
            } => {
                if let (_, _, Some(var)) = self
                    .try_resolve_parameter_to_variable(&parameter, indirect)
                    .await?
                {
                    Ok(var.attribute_flags(self.shell).into())
                } else {
                    Ok(String::new().into())
                }
            }
            // `${@@A}`: the positional parameters as the `set` that makes them, as Bash
            // gives it: `set -- 'a' 'b c'`, a word each but for `${*@A}`. It was empty.
            cash_parser::word::ParameterExpr::Transform {
                parameter:
                    cash_parser::word::Parameter::Special(
                        cash_parser::word::SpecialParameter::AllPositionalParameters {
                            concatenate,
                        },
                    ),
                indirect: false,
                op: ParameterTransformOp::ToAssignmentLogic,
            } => {
                let args = self.shell.current_shell_args();
                let words = if args.is_empty() {
                    vec![]
                } else {
                    ["set".to_owned(), "--".to_owned()]
                        .into_iter()
                        .chain(
                            args.iter()
                                .map(|arg| escape::single_quote(arg).into_owned()),
                        )
                        .collect()
                };
                Ok(Expansion {
                    fields: list_element_fields(words, true),
                    concatenate,
                    kind: ExpansionKind::ElementList,
                    undefined: false,
                })
            }
            cash_parser::word::ParameterExpr::Transform {
                parameter,
                indirect,
                op: ParameterTransformOp::ToAssignmentLogic,
            } => {
                if let (Some(name), index, Some(var)) = self
                    .try_resolve_parameter_to_variable(&parameter, indirect)
                    .await?
                {
                    let assignable_value_str = var
                        .value()
                        .to_assignable_str(index.as_deref(), self.shell)?;

                    let mut attr_str = var.attribute_flags(self.shell);
                    if attr_str.is_empty() {
                        attr_str.push('-');
                    }

                    match var.value() {
                        ShellValue::IndexedArray(_)
                        | ShellValue::AssociativeArray(_)
                        // TODO(dynamic): confirm this
                        | ShellValue::Dynamic { .. } => {
                            let equals_or_nothing = if assignable_value_str.is_empty() {
                                ""
                            } else {
                                "="
                            };

                            Ok(std::format!(
                            "declare -{attr_str} {name}{equals_or_nothing}{assignable_value_str}"
                        )
                            .into())
                        }
                        // A scalar with attributes (`declare -ir i=3`) keeps them, as in
                        // Bash; a plain one is a bare assignment.
                        ShellValue::String(_) if attr_str != "-" => Ok(std::format!(
                            "declare -{attr_str} {name}={assignable_value_str}"
                        )
                        .into()),
                        ShellValue::String(_) => {
                            Ok(std::format!("{name}={assignable_value_str}").into())
                        }
                        ShellValue::Unset(_) => {
                            Ok(std::format!("declare -{attr_str} {name}").into())
                        }
                    }
                } else {
                    Ok(String::new().into())
                }
            }
            cash_parser::word::ParameterExpr::Transform {
                parameter,
                indirect,
                op,
            } => {
                if matches!(
                    op,
                    ParameterTransformOp::PossiblyQuoteWithArraysExpanded {
                        separate_words: true
                    }
                ) && matches!(
                    parameter,
                    cash_parser::word::Parameter::NamedWithAllIndices { .. }
                ) && let (_, _, Some(variable)) = self
                    .try_resolve_parameter_to_variable(&parameter, indirect)
                    .await?
                {
                    let mut words = Vec::new();
                    match variable.value() {
                        ShellValue::AssociativeArray(elements) => {
                            for (key, value) in elements {
                                words.push(key.clone());
                                words.push(value.clone());
                            }
                        }
                        ShellValue::IndexedArray(elements) => {
                            for (key, value) in elements {
                                words.push(key.to_string());
                                words.push(value.clone());
                            }
                        }
                        _ => (),
                    }
                    return Ok(Expansion {
                        fields: list_element_fields(words, true),
                        concatenate: false,
                        kind: ExpansionKind::ElementList,
                        undefined: false,
                    });
                }

                // `${a[@]@K}` is one word of key and value pairs, each value double
                // quoted, as `declare -p` prints them; an associative array's pairs each
                // end with a space, as in Bash. It gave the values only (LANG-20).
                if matches!(
                    op,
                    ParameterTransformOp::PossiblyQuoteWithArraysExpanded {
                        separate_words: false
                    }
                ) && matches!(
                    parameter,
                    cash_parser::word::Parameter::NamedWithAllIndices { .. }
                ) && let (_, _, Some(variable)) = self
                    .try_resolve_parameter_to_variable(&parameter, indirect)
                    .await?
                {
                    let value = |v: &str| escape::force_quote(v, escape::QuoteMode::DoubleQuote);
                    let pairs = match variable.value() {
                        ShellValue::AssociativeArray(elements) => {
                            let mut pairs = String::new();
                            for (key, v) in elements {
                                pairs.push_str(&escape::quote_if_needed(
                                    key,
                                    escape::QuoteMode::DoubleQuote,
                                ));
                                pairs.push(' ');
                                pairs.push_str(&value(v));
                                pairs.push(' ');
                            }
                            pairs
                        }
                        ShellValue::IndexedArray(elements) => elements
                            .iter()
                            .map(|(key, v)| std::format!("{key} {}", value(v)))
                            .join(" "),
                        _ => String::new(),
                    };
                    return Ok(Expansion::from(ExpansionPiece::Splittable(pairs)));
                }

                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let came_from_undefined = expanded_parameter.undefined;

                // Bash does not diagnose an invalid transformation operator when the
                // parameter is unset: `${unset@}` and `${unset@bogus}` simply expand to
                // the unset value. Once the parameter has a value the same spelling is
                // a fatal bad substitution in a non-interactive shell.
                if came_from_undefined && matches!(op, ParameterTransformOp::Invalid(_)) {
                    return Ok(expanded_parameter);
                }

                //
                // For typing reasons (issues with FnMut and our mut use of self), we can't use
                // transform_expansion. Instead, we inline its logic here.
                //

                let mut transformed_fields = vec![];
                for field in expanded_parameter.fields {
                    let s = String::from(field);
                    let transformed = self
                        .apply_transform_to(&op, &s, came_from_undefined)
                        .await?;
                    transformed_fields.push(WordField::from(transformed));
                }

                Ok(Expansion {
                    fields: transformed_fields,
                    concatenate: expanded_parameter.concatenate,
                    kind: expanded_parameter.kind,
                    undefined: expanded_parameter.undefined,
                })
            }
            cash_parser::word::ParameterExpr::UppercaseFirstChar {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;

                transform_expansion(expanded_parameter, async |s| {
                    Self::pattern_to_first_char(s, expanded_pattern.as_ref(), |c| c.to_uppercase())
                })
                .await
            }
            cash_parser::word::ParameterExpr::UppercasePattern {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;

                transform_expansion(expanded_parameter, async |s| {
                    Self::pattern_to_string(s.as_str(), expanded_pattern.as_ref(), |str| {
                        str.to_uppercase()
                    })
                })
                .await
            }
            cash_parser::word::ParameterExpr::LowercaseFirstChar {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;

                transform_expansion(expanded_parameter, async |s| {
                    Self::pattern_to_first_char(s, expanded_pattern.as_ref(), |c| c.to_lowercase())
                })
                .await
            }
            cash_parser::word::ParameterExpr::LowercasePattern {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;

                transform_expansion(expanded_parameter, async |s| {
                    Self::pattern_to_string(s.as_str(), expanded_pattern.as_ref(), |str| {
                        str.to_lowercase()
                    })
                })
                .await
            }
            cash_parser::word::ParameterExpr::ToggleCaseFirstChar {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;

                transform_expansion(expanded_parameter, async |s| {
                    Self::pattern_to_first_char(
                        s,
                        expanded_pattern.as_ref(),
                        Self::toggle_char_case,
                    )
                })
                .await
            }
            cash_parser::word::ParameterExpr::ToggleCasePattern {
                parameter,
                indirect,
                pattern,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self.basic_expand_opt_pattern(pattern.as_deref()).await?;

                transform_expansion(expanded_parameter, async |s| {
                    Self::pattern_to_string(
                        s.as_str(),
                        expanded_pattern.as_ref(),
                        Self::toggle_str_case,
                    )
                })
                .await
            }
            cash_parser::word::ParameterExpr::ReplaceSubstring {
                parameter,
                indirect,
                pattern,
                replacement,
                match_kind,
            } => {
                let expanded_parameter = self.expand_parameter(&parameter, indirect).await?;
                let expanded_pattern = self
                    .basic_expand_pattern(pattern.as_str())
                    .await?
                    .set_extended_globbing(self.parser_options.enable_extended_globbing)
                    .set_case_insensitive(self.shell.options().case_insensitive_conditionals);

                // If no replacement was provided, then we replace with an empty string.
                let replacement = replacement.unwrap_or(String::new());
                let expanded_replacement = self.basic_expand_replacement(&replacement).await?;
                let expand_match = self.shell.options().patsub_replacement;

                // An empty pattern replaces nothing but at the ends, as Bash's `pat_subst`
                // has it: `/#` puts the replacement first, `/%` last, an empty value too, and
                // `/` and `//` leave the value as it is. `${x//$unset/*}` put `*` between
                // every character, and `${e/#/x}` of an empty `e` gave nothing.
                if expanded_pattern.is_empty() {
                    let mut rendered = String::new();
                    render_replacement(&expanded_replacement, "", expand_match, &mut rendered);
                    return transform_expansion(expanded_parameter, async |s| {
                        Ok(match match_kind {
                            cash_parser::word::SubstringMatchKind::Prefix => rendered.clone() + &s,
                            cash_parser::word::SubstringMatchKind::Suffix => s + &rendered,
                            _ => s,
                        })
                    })
                    .await;
                }

                let finder = expanded_pattern.finder(
                    matches!(match_kind, cash_parser::word::SubstringMatchKind::Prefix),
                    matches!(match_kind, cash_parser::word::SubstringMatchKind::Suffix),
                )?;

                transform_expansion(expanded_parameter, async |s| {
                    Self::replace_substring(
                        s.as_str(),
                        &finder,
                        expanded_replacement.as_str(),
                        &match_kind,
                        expand_match,
                    )
                })
                .await
            }
            cash_parser::word::ParameterExpr::VariableNames {
                prefix,
                concatenate,
            } => {
                if prefix.is_empty() {
                    Ok(Expansion::from(String::new()))
                } else {
                    let matching_names = self
                        .shell
                        .env()
                        .iter()
                        .filter_map(|(name, _)| {
                            if name.starts_with(prefix.as_str()) {
                                Some(name.to_owned())
                            } else {
                                None
                            }
                        })
                        .sorted();

                    Ok(Expansion {
                        fields: matching_names
                            .into_iter()
                            .map(|name| WordField(vec![ExpansionPiece::Splittable(name)]))
                            .collect(),
                        concatenate,
                        kind: ExpansionKind::ElementList,
                        undefined: false,
                    })
                }
            }
            cash_parser::word::ParameterExpr::MemberKeys {
                variable_name,
                concatenate,
            } => {
                let keys = if let Some((_, var)) = self.shell.env().get(variable_name) {
                    var.value().element_keys(self.shell)
                } else {
                    vec![]
                };

                Ok(Expansion {
                    fields: keys
                        .into_iter()
                        .map(|key| WordField(vec![ExpansionPiece::Splittable(key)]))
                        .collect(),
                    concatenate,
                    kind: ExpansionKind::ElementList,
                    undefined: false,
                })
            }
        }
    }

    async fn assign_to_parameter<T: Into<String>>(
        &mut self,
        parameter: &cash_parser::word::Parameter,
        value: T,
    ) -> Result<String, error::Error> {
        let (variable_name, index) = match parameter {
            cash_parser::word::Parameter::Named(name) => (name, None),
            cash_parser::word::Parameter::NamedWithIndex { name, index } => {
                let is_set_assoc_array = self
                    .shell
                    .env()
                    .get(name)
                    .is_some_and(|(_, var)| var.is_associative(self.shell));

                let index_to_use = self
                    .expand_array_index(index.as_str(), is_set_assoc_array)
                    .await?;
                (name, Some(index_to_use))
            }
            cash_parser::word::Parameter::Positional(_)
            | cash_parser::word::Parameter::NamedWithAllIndices {
                name: _,
                concatenate: _,
            }
            | cash_parser::word::Parameter::Special(_) => {
                return Err(
                    error::ErrorKind::CannotAssignToSpecialParameter(name_for_error(
                        parameter, true,
                    ))
                    .into(),
                );
            }
        };

        let value = value.into();
        // A reference that stands for nothing yet is pointed at the value, which is the
        // expansion's, as in Bash: `${r=X}` is `X`. It was `X`'s value.
        let unpointed_reference = index.is_none()
            && self
                .shell
                .env()
                .get_raw(variable_name)
                .is_some_and(|(_, var)| {
                    var.is_treated_as_nameref()
                        && (!var.value().is_set() || var.value().to_cow_str(self.shell).is_empty())
                });
        self.shell.assign_variable(
            variable_name,
            index.clone(),
            variables::ShellValueLiteral::Scalar(value.clone()),
        )?;
        if unpointed_reference {
            return Ok(value);
        }

        // The value stored, after the variable's attributes: `${x:=1+2}` with `-i` is 3
        // and with `-u` upper case, as in Bash; it was the text given (LANG-18). Not read
        // back from a variable the shell keeps: reading `RANDOM` draws the next number.
        let is_dynamic = self
            .shell
            .env()
            .get(variable_name)
            .is_some_and(|(_, var)| matches!(var.value(), ShellValue::Dynamic { .. }));
        if is_dynamic {
            Ok(value)
        } else if let Some(index) = index {
            let stored = self
                .shell
                .env()
                .get(variable_name)
                .map(|(_, var)| var.value().get_at(index.as_str(), self.shell))
                .transpose()?
                .flatten()
                .map(Cow::into_owned);
            Ok(stored.unwrap_or_default())
        } else {
            Ok(self
                .shell
                .env_str(variable_name)
                .map_or_default(Cow::into_owned))
        }
    }

    async fn try_resolve_parameter_to_variable(
        &mut self,
        parameter: &cash_parser::word::Parameter,
        indirect: bool,
    ) -> Result<(Option<String>, Option<String>, Option<ShellVariable>), error::Error> {
        if !indirect {
            let (resolved, _) = self.resolve_nameref_parameter(parameter)?;
            Ok(self.try_resolve_parameter_to_variable_without_indirect(&resolved))
        } else {
            let expansion = self.expand_parameter(parameter, false).await?;
            let parameter_str: String = self.fields_to_string(expansion);
            let inner_parameter =
                cash_parser::word::parse_parameter(parameter_str.as_str(), &self.parser_options)?;
            Ok(self.try_resolve_parameter_to_variable_without_indirect(&inner_parameter))
        }
    }

    fn try_resolve_parameter_to_variable_without_indirect(
        &self,
        parameter: &cash_parser::word::Parameter,
    ) -> (Option<String>, Option<String>, Option<ShellVariable>) {
        let (name, index) = match parameter {
            cash_parser::word::Parameter::Positional(_)
            | cash_parser::word::Parameter::Special(_) => (None, None),
            cash_parser::word::Parameter::Named(name) => (Some(name.to_owned()), Some("0".into())),
            cash_parser::word::Parameter::NamedWithIndex { name, index } => {
                (Some(name.to_owned()), Some(index.to_owned()))
            }
            cash_parser::word::Parameter::NamedWithAllIndices {
                name,
                concatenate: _concatenate,
            } => (Some(name.to_owned()), None),
        };

        let var = name
            .as_ref()
            .and_then(|name| self.shell.env().get(name).map(|(_, var)| var.clone()));

        (name, index, var)
    }

    /// `name: bad array subscript`, said and gone on from, as Bash says it on reading an
    /// element before the start of an indexed array.
    fn report_bad_subscript(&self, name: &str) {
        let warning = error::ErrorKind::ArrayIndexOutOfRange(name.to_owned()).into();
        let _ = self
            .shell
            .display_error(&mut self.params.stderr(self.shell), &warning);
    }

    fn undefined_expansion(
        &self,
        parameter: &cash_parser::word::Parameter,
        allow_unset_vars: bool,
    ) -> Result<Expansion, error::Error> {
        if allow_unset_vars || !self.shell.options().treat_unset_variables_as_error {
            Ok(Expansion::undefined())
        } else {
            let err: error::Error =
                error::ErrorKind::ExpandingUnsetVariable(name_for_error(parameter, true)).into();
            Err(err.into_fatal())
        }
    }

    async fn expand_parameter(
        &mut self,
        parameter: &cash_parser::word::Parameter,
        indirect: bool,
    ) -> Result<Expansion, error::Error> {
        self.expand_parameter_internal(parameter, indirect, false)
            .await
    }

    async fn expand_parameter_allowing_unset(
        &mut self,
        parameter: &cash_parser::word::Parameter,
        indirect: bool,
    ) -> Result<Expansion, error::Error> {
        self.expand_parameter_internal(parameter, indirect, true)
            .await
    }

    async fn expand_parameter_internal(
        &mut self,
        parameter: &cash_parser::word::Parameter,
        indirect: bool,
        allow_unset_vars: bool,
    ) -> Result<Expansion, error::Error> {
        // cash: `${!ref}` on a name reference gives the name it stands for, not a second
        // round of indirection — bash's one exception to what `!` means. Every other
        // lookup now follows the reference, so without this the `!` would be applied to
        // the target's *value* and find nothing.
        if indirect
            && let cash_parser::word::Parameter::Named(name) = parameter
            && let Some((_, var)) = self.shell.env().get_raw(name)
            && let Some(target) = var.nameref_target()
        {
            return Ok(Expansion::from(target.to_string()));
        }

        let (resolved_parameter, circular) = self.resolve_nameref_parameter(parameter)?;
        // A circular chain expands to nothing, with Bash's warning; there was none
        // (LANG-21).
        if circular && let cash_parser::word::Parameter::Named(name) = parameter {
            let warning = error::ErrorKind::CircularNameReference(name.clone()).into();
            let _ = self
                .shell
                .display_error(&mut self.params.stderr(self.shell), &warning);
        }
        let expansion = self
            .expand_parameter_without_indirect(&resolved_parameter, allow_unset_vars)
            .await?;
        if !indirect {
            Ok(expansion)
        } else {
            let parameter_str: String = self.fields_to_string(expansion);
            // An empty name names nothing set, as in Bash: `${!9:-d}` with `$9` unset is
            // `d`. It failed to parse, and the line was abandoned.
            if parameter_str.is_empty() {
                return Ok(Expansion::undefined());
            }
            let inner_parameter =
                cash_parser::word::parse_parameter(parameter_str.as_str(), &self.parser_options)?;

            self.expand_parameter_without_indirect(&inner_parameter, allow_unset_vars)
                .await
        }
    }

    /// Resolves namerefs whose target includes an array subscript. The environment's ordinary
    /// nameref path deliberately resolves plain variable names, but `declare -n r='v[@]'`
    /// names a parameter expression and must preserve its list semantics.
    /// The parameter a chain of name references ends at, and whether the chain came back
    /// to a name it had passed, which names nothing.
    fn resolve_nameref_parameter(
        &self,
        parameter: &cash_parser::word::Parameter,
    ) -> Result<(cash_parser::word::Parameter, bool), error::Error> {
        let mut current = parameter.clone();
        let mut seen = std::collections::HashSet::new();

        loop {
            let cash_parser::word::Parameter::Named(name) = &current else {
                return Ok((current, false));
            };
            let Some((_, variable)) = self.shell.env().get_raw(name) else {
                return Ok((current, false));
            };
            let Some(target) = variable.nameref_target() else {
                return Ok((current, false));
            };
            if target == name.as_str() {
                return Ok((current, false));
            }
            if !seen.insert(name.clone()) {
                return Ok((current, true));
            }

            current = cash_parser::word::parse_parameter(target.as_ref(), &self.parser_options)?;
        }
    }

    async fn expand_parameter_without_indirect(
        &mut self,
        parameter: &cash_parser::word::Parameter,
        allow_unset_vars: bool,
    ) -> Result<Expansion, error::Error> {
        match parameter {
            cash_parser::word::Parameter::Positional(p) => {
                if *p == 0 {
                    Ok(self
                        .expand_special_parameter(&cash_parser::word::SpecialParameter::ShellName))
                } else if let Some(parameter) =
                    self.shell.current_shell_args().get((p - 1) as usize)
                {
                    Ok(Expansion::from(parameter.to_owned()))
                } else {
                    self.undefined_expansion(parameter, allow_unset_vars)
                }
            }
            // `$!` before any job is unset, and `set -u` refuses it as Bash does.
            cash_parser::word::Parameter::Special(s) => match self.expand_special_parameter(s) {
                expansion if expansion.undefined => {
                    self.undefined_expansion(parameter, allow_unset_vars)
                }
                expansion => Ok(expansion),
            },
            cash_parser::word::Parameter::Named(n) => {
                if !env::valid_variable_name(n.as_str()) {
                    Err(error::ErrorKind::BadSubstitution(n.clone()).into())
                } else if let Some((_, var)) = self.shell.env().get(n) {
                    if matches!(var.value(), ShellValue::Unset(_)) {
                        self.undefined_expansion(parameter, allow_unset_vars)
                    } else {
                        let value = var.value().try_get_cow_str(self.shell);
                        if let Some(value) = value {
                            Ok(Expansion::from(value.to_string()))
                        } else {
                            self.undefined_expansion(parameter, allow_unset_vars)
                        }
                    }
                } else {
                    self.undefined_expansion(parameter, allow_unset_vars)
                }
            }
            cash_parser::word::Parameter::NamedWithIndex { name, index } => {
                // First check to see if it's an associative array.
                let is_set_assoc_array = self
                    .shell
                    .env()
                    .get(name)
                    .is_some_and(|(_, var)| var.is_associative(self.shell));

                // Figure out which index to use.
                let index_to_use = self
                    .expand_array_index(index.as_str(), is_set_assoc_array)
                    .await?;

                // Index into the array.
                let found = self
                    .shell
                    .env()
                    .get(name)
                    .map(|(_, var)| var.value().get_at(index_to_use.as_str(), self.shell));
                match found {
                    Some(Ok(Some(value))) => Ok(Expansion::from(value.to_string())),
                    // An index before the start is said, as Bash says it, and the
                    // element is unset; cash said nothing.
                    Some(Err(e))
                        if matches!(e.kind(), error::ErrorKind::ArrayIndexOutOfRange(_)) =>
                    {
                        self.report_bad_subscript(name);
                        self.undefined_expansion(parameter, allow_unset_vars)
                    }
                    _ => self.undefined_expansion(parameter, allow_unset_vars),
                }
            }
            cash_parser::word::Parameter::NamedWithAllIndices { name, concatenate } => {
                if let Some((_, var)) = self.shell.env().get(name) {
                    // Resolve a dynamic value once, so the kind and the element values
                    // can't disagree: a getter like RANDOM's changes on every read.
                    let resolved;
                    let value = match var.value() {
                        ShellValue::Dynamic { getter, .. } => {
                            resolved = getter(self.shell);
                            &resolved
                        }
                        other => other,
                    };
                    let fields =
                        list_element_fields(value.element_values(self.shell), value.is_array());

                    Ok(Expansion {
                        fields,
                        concatenate: *concatenate,
                        kind: match value {
                            // Slicing addresses an indexed array by subscript, so it needs
                            // the subscripts themselves and not just the element count.
                            ShellValue::IndexedArray(array) => {
                                ExpansionKind::IndexedArray(array.keys().copied().collect())
                            }
                            // A scalar written `${x[@]}`: bash slices it as a string.
                            ShellValue::String(_) => ExpansionKind::ScalarAsArray,
                            // Associative arrays land here. bash documents substring
                            // expansion of one as producing undefined results -- it
                            // selects from an offset of 1 rather than 0 -- so we
                            // deliberately address them like any other element list.
                            _ => ExpansionKind::ElementList,
                        },
                        undefined: false,
                    })
                } else {
                    Ok(Expansion {
                        fields: vec![],
                        concatenate: *concatenate,
                        kind: ExpansionKind::ElementList,
                        undefined: false,
                    })
                }
            }
        }
    }

    async fn expand_array_index(
        &mut self,
        index: &str,
        for_set_associative_array: bool,
    ) -> Result<String, error::Error> {
        let index_to_use = if for_set_associative_array {
            self.basic_expand_to_str(index).await?
        } else {
            arithmetic::expand_and_eval(self.shell, self.params, index, false)
                .await?
                .to_string()
        };

        Ok(index_to_use)
    }

    fn expand_special_parameter(
        &self,
        parameter: &cash_parser::word::SpecialParameter,
    ) -> Expansion {
        match parameter {
            cash_parser::word::SpecialParameter::AllPositionalParameters { concatenate } => {
                Expansion {
                    fields: list_element_fields(self.shell.current_shell_args().to_vec(), true),
                    concatenate: *concatenate,
                    kind: ExpansionKind::ElementList,
                    undefined: false,
                }
            }
            cash_parser::word::SpecialParameter::PositionalParameterCount => {
                Expansion::from(self.shell.current_shell_args().len().to_string())
            }
            cash_parser::word::SpecialParameter::LastExitStatus => {
                Expansion::from(self.shell.last_exit_status().to_string())
            }
            cash_parser::word::SpecialParameter::CurrentOptionFlags => {
                Expansion::from(self.shell.options().option_flags())
            }
            cash_parser::word::SpecialParameter::ProcessId => {
                Expansion::from(std::process::id().to_string())
            }
            // cash: `$!` was the current job's pid, so it was empty once the job had been
            // reported, and in every subshell, which has no jobs of its own. Before any
            // job has started it is unset, as in Bash: `${!-none}` is `none`.
            cash_parser::word::SpecialParameter::LastBackgroundProcessId => self
                .shell
                .jobs()
                .last_background_pid()
                .map_or_else(Expansion::undefined, |pid| Expansion::from(pid.to_string())),
            cash_parser::word::SpecialParameter::ShellName => Expansion::from(
                self.shell
                    .current_shell_name()
                    .map_or_else(String::new, |name| name.to_string()),
            ),
        }
    }

    async fn expand_arithmetic_expr(
        &mut self,
        expr: cash_parser::ast::UnexpandedArithmeticExpr,
    ) -> Result<String, error::Error> {
        let value = expr.eval(self.shell, self.params, false).await?;
        Ok(value.to_string())
    }

    fn pattern_to_first_char<F, I>(
        s: String,
        pattern: Option<&patterns::Pattern>,
        transform: F,
    ) -> Result<String, error::Error>
    where
        F: Fn(char) -> I,
        I: Iterator<Item = char>,
    {
        if let Some(first_char) = s.chars().next() {
            let applicable = if let Some(pattern) = pattern {
                pattern.is_empty() || pattern.exactly_matches(first_char.to_string().as_str())?
            } else {
                true
            };

            if applicable {
                let transformed: String = transform(first_char).collect();
                let mut result = transformed;
                result.extend(s.chars().skip(1));
                return Ok(result);
            }
        }

        Ok(s)
    }

    fn toggle_char_case(c: char) -> impl Iterator<Item = char> {
        let mut res = String::new();
        if c.is_uppercase() {
            res.extend(c.to_lowercase());
        } else if c.is_lowercase() {
            res.extend(c.to_uppercase());
        } else {
            res.push(c);
        }
        res.chars().collect::<Vec<_>>().into_iter()
    }

    fn toggle_str_case(s: &str) -> String {
        let mut res = String::with_capacity(s.len());
        for c in s.chars() {
            if c.is_uppercase() {
                res.extend(c.to_lowercase());
            } else if c.is_lowercase() {
                res.extend(c.to_uppercase());
            } else {
                res.push(c);
            }
        }
        res
    }

    fn pattern_to_string<F>(
        s: &str,
        pattern: Option<&patterns::Pattern>,
        transform: F,
    ) -> Result<String, error::Error>
    where
        F: Fn(&str) -> String,
    {
        // Each character is tested against the pattern, as in Bash; a match over several
        // (`${x^^@(ab)}`) changed them.
        if let Some(pattern) = pattern
            && !pattern.is_empty()
        {
            let matcher = pattern.matcher()?;
            let mut result = String::with_capacity(s.len());
            let mut one = [0u8; 4];
            for c in s.chars() {
                let c = c.encode_utf8(&mut one);
                if matcher.is_match(c)? {
                    result.push_str(&transform(c));
                } else {
                    result.push_str(c);
                }
            }
            Ok(result)
        } else {
            Ok(transform(s))
        }
    }

    /// `${x/pattern/replacement}` and its forms, on one value: at the leftmost place the
    /// pattern matches, its longest match, as Bash finds it (see [`patterns::PatternFinder`]).
    /// With `//` each match after it too; after an empty one the next character is kept
    /// and the search goes on past it, and the end of a value that is not empty is not a
    /// place to match, as in Bash. The regex's own replacement put one there: `abc` with
    /// `${x//*(z)/_}` was `_a_b_c_`, Bash `_a_b_c`.
    fn replace_substring(
        s: &str,
        finder: &patterns::PatternFinder,
        replacement: &str,
        match_kind: &SubstringMatchKind,
        expand_match: bool,
    ) -> Result<String, error::Error> {
        let render = |matched: &str, output: &mut String| {
            render_replacement(replacement, matched, expand_match, output);
        };
        let every = matches!(match_kind, cash_parser::word::SubstringMatchKind::Anywhere);
        let to_end = matches!(match_kind, cash_parser::word::SubstringMatchKind::Suffix);

        let mut output = String::with_capacity(s.len());
        let mut copied = 0;
        let mut from = 0;
        while let Some((start, end)) = finder.find(s, from)? {
            // At the end of the value only a pattern that starts with `*` matches, except
            // for `/%`, and `//` does not look there once it has passed something.
            if start == s.len()
                && !to_end
                && ((every && !s.is_empty()) || !finder.may_match_at_end())
            {
                break;
            }
            output.push_str(s.get(copied..start).unwrap_or_default());
            render(s.get(start..end).unwrap_or_default(), &mut output);
            copied = end;
            from = end;
            if end == start {
                // An empty match: keep the next character and go on after it.
                match s.get(start..).and_then(|rest| rest.chars().next()) {
                    Some(next) => {
                        output.push(next);
                        copied = start + next.len_utf8();
                        from = copied;
                    }
                    None => break,
                }
            }
            if !every || from > s.len() {
                break;
            }
        }
        output.push_str(s.get(copied..).unwrap_or_default());
        Ok(output)
    }

    async fn apply_transform_to(
        &mut self,
        op: &ParameterTransformOp,
        s: &str,
        came_from_undefined: bool,
    ) -> Result<String, error::Error> {
        match op {
            cash_parser::word::ParameterTransformOp::Invalid(spelling) => Err(error::Error::from(
                error::ErrorKind::InvalidParameterTransformation(format!("@{spelling}")),
            )
            .into_fatal()),
            cash_parser::word::ParameterTransformOp::PromptExpand => {
                prompt::expand_prompt(self.shell, self.params, s).await
            }
            cash_parser::word::ParameterTransformOp::CapitalizeInitial => Ok(to_initial_capital(s)),
            cash_parser::word::ParameterTransformOp::ExpandEscapeSequences => {
                let (result, _) =
                    escape::expand_backslash_escapes(s, escape::EscapeExpansionMode::AnsiCQuotes)?;
                Ok(String::from_utf8_lossy(result.as_slice()).into_owned())
            }
            cash_parser::word::ParameterTransformOp::PossiblyQuoteWithArraysExpanded {
                separate_words: _separate_words,
            } => {
                if came_from_undefined {
                    Ok(String::new())
                } else {
                    // TODO(expansion): This isn't right for arrays.
                    // TODO(expansion): This doesn't honor 'separate_words'
                    Ok(escape::force_quote(s, escape::QuoteMode::SingleQuote))
                }
            }
            cash_parser::word::ParameterTransformOp::Quoted => {
                if came_from_undefined {
                    Ok(String::new())
                } else {
                    Ok(escape::force_quote(s, escape::QuoteMode::SingleQuote))
                }
            }
            cash_parser::word::ParameterTransformOp::ToLowerCase => Ok(s.to_lowercase()),
            cash_parser::word::ParameterTransformOp::ToUpperCase => Ok(s.to_uppercase()),
            cash_parser::word::ParameterTransformOp::ToAssignmentLogic
            | cash_parser::word::ParameterTransformOp::ToAttributeFlags => {
                unreachable!("covered in caller")
            }
        }
    }
}

/// `parameter` as Bash names it in an error: `u`, `a[3]`, `a[@]`; a positional or
/// special one with its `$` when `dollar` (`$1: unbound variable`), without it otherwise
/// (`1: parameter null or not set`).
fn name_for_error(parameter: &cash_parser::word::Parameter, dollar: bool) -> String {
    use cash_parser::word::Parameter;
    let sigil = if dollar { "$" } else { "" };
    match parameter {
        Parameter::Positional(number) => format!("{sigil}{number}"),
        Parameter::Special(special) => format!("{sigil}{special}"),
        Parameter::Named(name) => name.clone(),
        Parameter::NamedWithIndex { name, index } => format!("{name}[{index}]"),
        Parameter::NamedWithAllIndices { name, concatenate } => {
            format!("{name}[{}]", if *concatenate { '*' } else { '@' })
        }
    }
}

fn list_element_fields(values: Vec<String>, preserve_empty_elements: bool) -> Vec<WordField> {
    let value_count = values.len();
    values
        .into_iter()
        .enumerate()
        .map(|(i, value)| {
            let piece = if preserve_empty_elements {
                ExpansionPiece::list_element(value, i + 1 < value_count)
            } else {
                ExpansionPiece::Splittable(value)
            };
            WordField(vec![piece])
        })
        .collect()
}

fn coalesce_expansions(expansions: Vec<Expansion>) -> Expansion {
    expansions
        .into_iter()
        .fold(Expansion::default(), |mut acc, expansion| {
            for (i, mut field) in expansion.fields.into_iter().enumerate() {
                match acc.fields.last_mut() {
                    Some(last) if i == 0 => {
                        last.0.append(&mut field.0);
                    }
                    _ => acc.fields.push(field),
                }
            }

            // TODO(expansion): What if expansions have different concatenation values?
            acc.concatenate = expansion.concatenate;
            // The last kind wins, like `concatenate` above. An IndexedArray kind's
            // subscripts no longer describe the merged fields; nothing slices a coalesced
            // expansion today, and `polymorphic_subslice` must not until that's fixed.
            acc.kind = expansion.kind;

            acc
        })
}

/// `${x@u}`: the first character in upper case, as in Bash. Every word's was (LANG-19).
fn to_initial_capital(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

async fn transform_expansion<F, FReturn>(
    expansion: Expansion,
    mut f: F,
) -> Result<Expansion, error::Error>
where
    F: FnMut(String) -> FReturn,
    FReturn: Future<Output = Result<String, error::Error>>,
{
    let mut transformed_fields = vec![];
    for field in expansion.fields {
        let transformed_field = WordField::from(f(String::from(field)).await?);
        transformed_fields.push(transformed_field);
    }

    Ok(Expansion {
        fields: transformed_fields,
        concatenate: expansion.concatenate,
        kind: expansion.kind,
        undefined: expansion.undefined,
    })
}

fn may_contain_braces_to_expand(s: &str) -> bool {
    // This is a completely inaccurate but quick heuristic used to see if
    // it's even worth properly parsing the string to find brace expressions.
    // It's mostly used to avoid more expensive parsing just because we've
    // encountered a brace used in a parameter expansion.
    let mut last_was_unescaped_dollar_sign = false;
    let mut last_was_escape = false;
    let mut saw_opening_brace = false;
    let mut saw_closing_brace = false;
    for c in s.chars() {
        if !last_was_unescaped_dollar_sign {
            if c == '{' {
                saw_opening_brace = true;
            } else if c == '}' {
                saw_closing_brace = true;
                if saw_opening_brace {
                    return true;
                }
            }
        }

        last_was_unescaped_dollar_sign = !last_was_escape && c == '$';
        last_was_escape = c == '\\';
    }

    saw_opening_brace && saw_closing_brace
}

/// `GLOBIGNORE`'s patterns, split at the `:`s between them as Bash splits them
/// (`split_ignorespec`): not at one inside a bracket expression, an extended group, quotes
/// or after a `\`. Every `:` split it, so `[[:alpha:]]1` was three patterns of nothing.
fn globignore_patterns(value: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = value.char_indices().collect();
    let mut patterns = Vec::new();
    let (mut start, mut at, mut depth) = (0, 0, 0usize);
    while let Some(&(offset, c)) = chars.get(at) {
        match c {
            '\\' => at += 1,
            '\'' | '"' => {
                at += 1;
                while chars.get(at).is_some_and(|&(_, d)| d != c) {
                    at += 1;
                }
            }
            // A bracket with no end runs to the end of the value, as Bash's does.
            '[' => at = bracket_end(&chars, at).unwrap_or(chars.len()),
            '(' if at > 0
                && matches!(chars.get(at - 1), Some((_, '?' | '*' | '+' | '@' | '!'))) =>
            {
                depth += 1;
            }
            ')' if depth > 0 => depth -= 1,
            ':' if depth == 0 => {
                patterns.extend(value.get(start..offset));
                start = offset + 1;
            }
            _ => {}
        }
        at += 1;
    }
    patterns.extend(value.get(start..));
    patterns
}

/// Where the bracket expression opened at `open` ends, its `]`: a `]` first (after any
/// `!` or `^`) is a member, and so is a `[:class:]`. `None` when it has no end.
fn bracket_end(chars: &[(usize, char)], open: usize) -> Option<usize> {
    let mut at = open + 1;
    if matches!(chars.get(at), Some((_, '!' | '^'))) {
        at += 1;
    }
    if matches!(chars.get(at), Some((_, ']'))) {
        at += 1;
    }
    while let Some(&(_, c)) = chars.get(at) {
        match c {
            ']' => return Some(at),
            '[' if matches!(chars.get(at + 1), Some((_, ':' | '.' | '='))) => {
                let kind = chars.get(at + 1).map(|&(_, kind)| kind);
                at += 2;
                while let Some(&(_, d)) = chars.get(at) {
                    if Some(d) == kind && matches!(chars.get(at + 1), Some((_, ']'))) {
                        at += 1;
                        break;
                    }
                    at += 1;
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// One of `GLOBIGNORE`'s patterns, matched as Bash matches it against what a glob found: a
/// part of the pattern for each part of the path, `*` and `?` never a `/`, but a pattern
/// that ends in `*` takes any parts after its own too. So `*.log` leaves `sub/x.log`, and
/// `s*` takes `s/b` with `s`.
struct IgnoredNames {
    parts: Vec<patterns::Pattern>,
    takes_further_parts: bool,
}

impl IgnoredNames {
    fn new(pattern: &str, make: impl Fn(&str) -> patterns::Pattern) -> Self {
        let takes_further_parts = pattern.ends_with('*') && !pattern.ends_with("\\*");
        Self {
            parts: pattern.split('/').map(make).collect(),
            takes_further_parts,
        }
    }

    fn matches(&self, path: &str) -> bool {
        let names: Vec<&str> = path.trim_end_matches('/').split('/').collect();
        let parts_fit = if self.takes_further_parts {
            names.len() >= self.parts.len()
        } else {
            names.len() == self.parts.len()
        };
        parts_fit
            && self
                .parts
                .iter()
                .zip(&names)
                .all(|(part, name)| part.exactly_matches(name).unwrap_or(false))
    }
}

#[expect(clippy::panic_in_result_fn)]
#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[tokio::test]
    async fn test_full_expansion() -> Result<()> {
        let mut shell = crate::shell::Shell::builder().build().await?;
        let params = shell.default_exec_params();

        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, "\"\"").await?,
            vec![""]
        );
        // Literal text is never field-split (the parser would not produce such a word).
        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, "a b").await?,
            vec!["a b"]
        );
        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, "ab").await?,
            vec!["ab"]
        );
        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, r#""a b""#).await?,
            vec!["a b"]
        );
        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, "").await?,
            Vec::<String>::new()
        );
        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, "$@").await?,
            Vec::<String>::new()
        );
        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, "$*").await?,
            Vec::<String>::new()
        );

        Ok(())
    }

    #[test]
    fn a_subscript_that_would_run_a_command_is_recognised() {
        for text in [
            "$(cmd)",
            "`cmd`",
            "$((cmd) )",
            "$((touch x) )",
            "${ cmd; }",
            "${| cmd; }",
            "${\tcmd; }",
            "1+$(( $(cmd) ))",
            "${a[0]:-$((cmd) )}",
            "${a[0]:-${ cmd; }}",
            "$((",
        ] {
            assert!(runs_a_command(text), "{text}");
        }
        for text in [
            "",
            "1",
            "$i",
            "i+1",
            "$((i+1))",
            "$(( (1+2)*3 ))",
            "${a[0]:-1}",
            "${#a[@]}",
            "key with spaces",
            "${x}",
        ] {
            assert!(!runs_a_command(text), "{text}");
        }
    }

    /// Regression test: a quoted empty string `""` must survive word expansion
    /// even when `nullglob` is enabled.  Previously, `Pattern::expand()` would
    /// return `NoGlob` for an all-empty pattern, which with nullglob set caused
    /// `expand_pathnames_in_field` to silently discard the empty-string field.
    #[tokio::test]
    async fn test_quoted_empty_string_with_nullglob() -> Result<()> {
        let mut shell = crate::shell::Shell::builder().build().await?;
        shell.options_mut().expand_non_matching_patterns_to_null = true; // shopt -s nullglob
        let params = shell.default_exec_params();

        // Quoted empty string must always produce exactly one empty-string field.
        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, "\"\"").await?,
            vec![""]
        );
        // Unquoted empty string (no characters at all) should still produce no fields.
        assert_eq!(
            full_expand_and_split_word(&mut shell, &params, "").await?,
            Vec::<String>::new()
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_brace_expansion() -> Result<()> {
        let mut shell = crate::shell::Shell::builder().build().await?;
        let params = shell.default_exec_params();
        let expander = WordExpander::new(&mut shell, &params);

        let expand = |w| expander.brace_expand_if_needed(w);
        assert_eq!(expand("abc"), None);
        assert_eq!(expand("a{,b}d"), Some(vec!["ad".into(), "abd".into()]));
        assert_eq!(expand("a{b,c}d"), Some(vec!["abd".into(), "acd".into()]));
        assert_eq!(
            expand("a{1..3}d"),
            Some(vec!["a1d".into(), "a2d".into(), "a3d".into()])
        );
        assert_eq!(expand(r#""{a,b}""#), Some(vec![r#""{a,b}""#.into()]));
        assert_eq!(expand("a{}b"), Some(vec!["a{}b".into()]));
        assert_eq!(expand("a{ }b"), Some(vec!["a{ }b".into()]));
        assert_eq!(
            expand("{a,b{1,2}}"),
            Some(vec!["a".into(), "b1".into(), "b2".into()])
        );

        Ok(())
    }

    #[test]
    fn test_to_initial_capital() {
        assert_eq!(to_initial_capital("ab bc cd"), String::from("Ab bc cd"));
        assert_eq!(to_initial_capital(" a "), String::from(" a "));
        assert_eq!(to_initial_capital("éa"), String::from("Éa"));
        assert_eq!(to_initial_capital(""), String::new());
    }
}
