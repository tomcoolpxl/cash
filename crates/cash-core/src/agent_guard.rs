//! `agentguard`: what cash refuses in a command an AI agent typed.
//!
//! An agent's shell tool hands cash one `-c` string a command (Claude Code wraps the
//! agent's text in an `eval '...'` inside it). Three things go wrong there that no written
//! rule has stopped the agents from doing, each reported on Claude Code's issue tracker:
//! a here-document whose body holds a quote breaks the quoting around it; a PowerShell
//! here-string (`@'` ... `'@`) is Bash to Bash, so the `@` lines go into the text in
//! silence and the command exits 0; and a long command cut off by the transport ends inside
//! a quote, where Bash's message names the quote and nothing says the command is not whole.
//!
//! With the option on, the `-c` string and each `eval` string called from it are checked
//! before anything of them runs: a here-document or a PowerShell here-string is refused with
//! one line that says what to do instead (write the text to a file, pass its path), and a
//! text that ends inside a quote or a compound command is refused whole, so no command
//! before the break runs. A script file, a sourced file and a function's body are never
//! checked: the option guards the line the agent typed, not the user's code.

use cash_parser::word::{WordPiece, WordPieceWithSource};
use cash_parser::{ParseError, ParserOptions, Token, TokenizerError};

/// The status a refused command exits with, a syntax error's.
pub const STATUS: u8 = 2;

/// Where to put the text instead, said in every refusal.
const INSTEAD: &str = "write the text to a file with your file tool and pass its path, as in `git commit -F \
     message.txt` or `python script.py`";

/// Why a command was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The text holds a here-document (`<<` or `<<-`).
    HereDocument,
    /// The text holds a PowerShell here-string, `@'` or `@"` ending a line and `'@` or
    /// `"@` starting a later one.
    PowerShellHereString,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HereDocument => write!(
                f,
                "a here-document (<<) is not allowed in an agent's command: {INSTEAD}"
            ),
            Self::PowerShellHereString => write!(
                f,
                "a PowerShell here-string (@' ... '@) is not Bash and would put stray @ lines \
                 in the text: {INSTEAD}"
            ),
        }
    }
}

/// The line said after Bash's own message when a text ends inside a quote or a command.
pub const CUT_OFF: &str = "the command ends before that is closed, so it may have arrived \
                           cut off: nothing of it was run";

/// Why `text`, the command an agent typed, is refused; `None` when it may run.
///
/// A PowerShell here-string is looked for first, by its lines: it is one however Bash
/// would read it. Then the text is tokenized as the shell would tokenize it, so a `<<`
/// inside quotes, in `$((1 << 2))` or in a `[[ ]]` is left alone, and a here-document still
/// open at the end of the text is one too; the command of a `$(...)`, a backquote or a
/// `<(...)` in a word is looked at the same way, `"$(cat <<'EOF' ...)"` being how the
/// agents write a commit message. A here-string (`<<<`) is allowed: it is one word on the
/// line, with no end tag to find, and `read`'s and `grep`'s one-liners use it.
#[must_use]
pub fn refusal(text: &str, options: &ParserOptions) -> Option<Refusal> {
    if has_powershell_here_string(text) {
        return Some(Refusal::PowerShellHereString);
    }
    has_here_document(text, options).then_some(Refusal::HereDocument)
}

/// Whether `text`, a command, holds a here-document, in it or in a substitution's command.
fn has_here_document(text: &str, options: &ParserOptions) -> bool {
    match cash_parser::tokenize_str_with_options(text, &options.tokenizer_options()) {
        Ok(tokens) => tokens.iter().any(|token| match token {
            Token::Operator(op, _) => op == "<<" || op == "<<-",
            Token::Word(word, _) => cash_parser::word::parse(word, options)
                .is_ok_and(|pieces| substitutions_hold_a_here_document(&pieces, options)),
        }),
        // Still open at the end, with no body yet, or with no tag: a here-document begun.
        Err(
            TokenizerError::UnterminatedHereDocuments(..)
            | TokenizerError::MissingHereTagForDocumentBody
            | TokenizerError::MissingHereTag(_),
        ) => true,
        Err(_) => false,
    }
}

/// Whether a command substitution or process substitution among `pieces`, a word's,
/// holds a here-document; a double-quoted sequence is looked through.
fn substitutions_hold_a_here_document(
    pieces: &[WordPieceWithSource],
    options: &ParserOptions,
) -> bool {
    pieces.iter().any(|piece| match &piece.piece {
        WordPiece::CommandSubstitution(command)
        | WordPiece::BackquotedCommandSubstitution(command)
        | WordPiece::CurrentShellCommandSubstitution { command, .. }
        | WordPiece::ProcessSubstitution { command, .. } => has_here_document(command, options),
        WordPiece::DoubleQuotedSequence(inner) | WordPiece::GettextDoubleQuotedSequence(inner) => {
            substitutions_hold_a_here_document(inner, options)
        }
        _ => false,
    })
}

/// Whether a text ends inside a quote, a `$(`, a here-document or a compound command, as
/// `err`, the error of parsing it whole, says: the shape a command cut off has.
///
/// The plain "unexpected end of file" is not one: the whole text's parse says it for a
/// stray `(` too, where reading a line at a time names the token, as Bash does.
#[must_use]
pub const fn ends_early(err: &ParseError) -> bool {
    match err {
        ParseError::UnterminatedCompound { .. } | ParseError::UnterminatedArray { .. } => true,
        ParseError::Tokenizing { inner, .. } => matches!(
            inner,
            TokenizerError::UnterminatedSingleQuote(_)
                | TokenizerError::UnterminatedAnsiCQuote(_)
                | TokenizerError::UnterminatedDoubleQuote(_)
                | TokenizerError::UnterminatedBackquote(_)
                | TokenizerError::UnterminatedCommandSubstitution
                | TokenizerError::UnterminatedExpansion
                | TokenizerError::UnterminatedVariable
                | TokenizerError::UnterminatedEscapeSequence
                | TokenizerError::UnterminatedHereDocuments(..)
        ),
        ParseError::ParsingNear(..) | ParseError::ParsingAtEndOfInput => false,
    }
}

/// Whether a line of `text` ends with PowerShell's here-string opener, `@'` or `@"`, and a
/// later line starts with the matching closer, `'@` or `"@`. The full-width `＠` counts as
/// `@`: it is what some agents type.
fn has_powershell_here_string(text: &str) -> bool {
    let mut open: Option<char> = None;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        match open {
            None => {
                let trimmed = line.trim_end();
                let mut chars = trimmed.chars().rev();
                if let (Some(quote), Some(at)) = (chars.next(), chars.next())
                    && is_quote(quote)
                    && is_at(at)
                {
                    open = Some(quote);
                }
            }
            Some(quote) => {
                let mut chars = line.trim_start().chars();
                if let (Some(first), Some(second)) = (chars.next(), chars.next())
                    && first == quote
                    && is_at(second)
                {
                    return true;
                }
            }
        }
    }
    false
}

const fn is_quote(c: char) -> bool {
    matches!(c, '\'' | '"')
}

const fn is_at(c: char) -> bool {
    matches!(c, '@' | '＠')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &str) -> Option<Refusal> {
        refusal(text, &ParserOptions::default())
    }

    #[test]
    fn a_here_document_is_refused() {
        assert_eq!(
            check("cat <<EOF\nhello\nEOF\n"),
            Some(Refusal::HereDocument)
        );
        assert_eq!(
            check("cat <<-'EOF'\n\thello\n\tEOF\n"),
            Some(Refusal::HereDocument)
        );
        assert_eq!(
            check("git commit -m \"$(cat <<'EOF'\nfix: it's done\nEOF\n)\""),
            Some(Refusal::HereDocument)
        );
        // In a backquote, a `$(...)` deeper down, a process substitution.
        assert_eq!(check("x=`cat <<EOF\nhi\nEOF`"), Some(Refusal::HereDocument));
        assert_eq!(
            check("echo \"$(echo \"$(cat <<EOF\nhi\nEOF\n)\")\""),
            Some(Refusal::HereDocument)
        );
        assert_eq!(
            check("diff <(cat <<EOF\nhi\nEOF\n) file"),
            Some(Refusal::HereDocument)
        );
        // Still open at the end: a here-document all the same.
        assert_eq!(check("cat <<EOF\nhello"), Some(Refusal::HereDocument));
        assert_eq!(check("echo first; cat <<EOF"), Some(Refusal::HereDocument));
    }

    #[test]
    fn what_only_looks_like_one_is_not() {
        assert_eq!(check("cat <<< \"$var\""), None);
        assert_eq!(check("echo $((1 << 2))"), None);
        assert_eq!(check("echo '<<EOF'"), None);
        assert_eq!(check("git commit -m \"see <<notes>>\""), None);
        assert_eq!(check("[[ a < b ]] && echo yes"), None);
        assert_eq!(check("git commit -F message.txt && python script.py"), None);
        // Inside a quoted word for a nested shell: that shell's own business.
        assert_eq!(check("bash -c 'cat <<EOF\nx\nEOF'"), None);
    }

    #[test]
    fn a_powershell_here_string_is_refused() {
        assert_eq!(
            check("git commit -m @'\nfix: the thing\n\nbody\n'@"),
            Some(Refusal::PowerShellHereString)
        );
        assert_eq!(
            check("git commit -m @\"\nfix: the thing\n\"@\n"),
            Some(Refusal::PowerShellHereString)
        );
        assert_eq!(
            check("git commit -m ＠'\nfix\n'＠"),
            Some(Refusal::PowerShellHereString)
        );
        // Windows line endings, and the closer indented.
        assert_eq!(
            check("git commit -m @'\r\nfix\r\n  '@\r\n"),
            Some(Refusal::PowerShellHereString)
        );
        // One quote kind opened, the other closed: no here-string.
        assert_eq!(check("echo @'\nx\n\"@"), None);
        // An `@` before a quote in the middle of a line is an ordinary word.
        assert_eq!(check("echo user@'host' && echo '@'"), None);
        assert_eq!(check("echo \"a@\"; echo \"@b\""), None);
    }

    #[test]
    fn a_text_that_ends_early_is_known() {
        let parse = |text: &str| {
            let options = cash_parser::ParserOptions::default();
            cash_parser::Parser::new(std::io::BufReader::new(text.as_bytes()), &options)
                .parse_program()
                .unwrap_err()
        };
        assert!(ends_early(&parse("echo first; echo \"abc")));
        assert!(ends_early(&parse("echo first; echo 'abc")));
        assert!(ends_early(&parse("echo first; x=$(echo hi")));
        assert!(ends_early(&parse("echo first; if true; then echo hi")));
        assert!(ends_early(&parse("echo first; { echo hi;")));
        assert!(!ends_early(&parse("echo (")));
        assert!(!ends_early(&parse("echo a (")));
        assert!(!ends_early(&parse("echo first\necho (")));
    }
}
