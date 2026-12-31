//! Implements a tokenizer and parsers for POSIX / bash shell syntax.

pub mod alias;
pub mod arithmetic;
pub mod ast;
pub mod memo;
pub mod pattern;
pub mod prompt;
pub mod readline_binding;
pub mod test_command;
pub mod word;

mod command_scan;
mod error;
mod parser;
mod source;
mod tokenizer;

#[cfg(test)]
mod property_tests;
#[cfg(test)]
mod snapshot_tests;

pub use error::{
    BindingParseError, ParseError, ParseErrorLocation, TestCommandParseError, WordParseError,
};

#[cfg(feature = "diagnostics")]
pub use error::miette::PrettyError;

pub use parser::{Parser, ParserBuilder, ParserOptions, SourceInfo, parse_tokens};

pub use source::{CharByteOffsets, SourcePosition, SourcePositionOffset, SourceSpan};
pub use tokenizer::{
    Token, TokenLocation, TokenizerError, TokenizerOptions, here_documents_closed_by_parenthesis,
    tokenize_str, tokenize_str_with_options, uncached_tokenize_str, unquote_str,
};
