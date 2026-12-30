//! `cash --claude-code` and `cash --remove-claude-code`: cash as Claude Code's Bash.
//!
//! Claude Code on Windows runs its commands in the Bash that `CLAUDE_CODE_GIT_BASH_PATH`
//! names, which it reads from the environment or from the `env` object of its user
//! settings file, `settings.json` in `%CLAUDE_CONFIG_DIR%` or `~/.claude`. `--claude-code`
//! makes `agent\bash.exe` ([`crate::agent_bash`]) and sets the variable in that file to the
//! link through `current`, which follows upgrades; the setup's task, Scoop's manifest
//! (with `--if-installed`) and the portable offer run it, and `--install-finish` writes it
//! again when an earlier install made it. `--remove-claude-code` takes the variable out,
//! only when it names a cash link, and `env` with it when that leaves `env` empty.
//!
//! The file is the user's, and strict JSON: the edit is made in its text, so the rest
//! stays as it was to the byte, and it is written whole or not at all, through a link, as
//! [`crate::terminal_profile::replace_file`] writes. A file that is not strict JSON, or
//! whose top level is not an object, is refused with the line to add by hand. A
//! `CLAUDE_CODE_GIT_BASH_PATH` in Windows' own environment wins over the file for the
//! Claude desktop app: it is reported and left, as taking it out is the user's to do.

use std::path::{Path, PathBuf};

use crate::terminal_profile::json_string;

/// The variable Claude Code takes its Bash from.
const VARIABLE: &str = "CLAUDE_CODE_GIT_BASH_PATH";

/// The settings file's object of variables.
const ENV: &str = "env";

const USAGE: &str = "usage: cash --claude-code [--if-installed]\n       \
                     cash --remove-claude-code\n\
                     Sets CLAUDE_CODE_GIT_BASH_PATH in Claude Code's settings.json to cash's \
                     agent\\bash.exe, or takes it out again.\n\
                     --if-installed: only when Claude Code is on this machine.";

/// `cash --claude-code` or `cash --remove-claude-code`: the process exit status, or `None`
/// when the command line is neither.
pub fn command(args: &[String]) -> Option<u8> {
    let remove = match args.get(1).map(String::as_str) {
        Some("--claude-code") => false,
        Some("--remove-claude-code") => true,
        _ => return None,
    };
    let mut if_installed = false;
    for arg in args.get(2..).unwrap_or_default() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Some(0);
            }
            "--if-installed" if !remove => if_installed = true,
            other => {
                eprintln!("cash: unexpected argument `{other}`\n{USAGE}");
                return Some(2);
            }
        }
    }
    Some(if remove {
        remove_command()
    } else {
        write_command(if_installed)
    })
}

fn write_command(if_installed: bool) -> u8 {
    if if_installed && !claude_code_detected() {
        return 0;
    }
    let exe = match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("cash: cannot find cash.exe: {e}");
            return 1;
        }
    };
    let link = match crate::agent_bash::make_and_say(&exe) {
        Ok(link) => link,
        Err(message) => {
            eprintln!("cash: {message}");
            return 1;
        }
    };
    let status = match write_for(&link) {
        Ok(written) => {
            println!("cash: {}", written.line());
            0
        }
        Err(message) => {
            eprintln!("cash: {message}");
            1
        }
    };
    report_windows_variable();
    status
}

/// One line for each of Windows' environments that sets the variable: for the Claude
/// desktop app it wins over the settings file.
fn report_windows_variable() {
    let found = [
        ("user", cash_win32::userpath::user_variable(VARIABLE)),
        ("machine", cash_win32::userpath::machine_variable(VARIABLE)),
    ];
    for (place, value) in found {
        if let Some(value) = value {
            println!(
                "cash: {VARIABLE} is set in Windows' {place} environment, to {value}; for the \
                 Claude desktop app it wins over settings.json, and it is left as it is"
            );
        }
    }
}

fn remove_command() -> u8 {
    match remove() {
        Ok((file, removal)) => {
            let file = render(&file);
            match removal {
                Removal::NoFile | Removal::NoVariable => {
                    println!("cash: {file}: no {VARIABLE} to remove");
                }
                Removal::NotCash(value) => {
                    println!("cash: {file}: {VARIABLE} is {value}, not a cash link; left as it is");
                }
                Removal::Removed => println!(
                    "cash: {file}: {VARIABLE} removed; Claude Code runs Git Bash from its \
                     next start"
                ),
            }
            0
        }
        Err(message) => {
            eprintln!("cash: {message}");
            1
        }
    }
}

/// What [`write_for`] did to the settings file.
pub enum Change {
    /// There was no file; it was written with the variable alone.
    Created,
    /// The variable was added to the file.
    Added,
    /// The variable named another Bash, given here, and names the link now.
    Replaced(String),
    /// The variable named the link already; nothing was written.
    Already,
}

/// The settings file [`write_for`] set the variable in, and what it did.
pub struct Written {
    /// The settings file.
    pub file: PathBuf,
    /// The link the variable names, as written.
    pub link: String,
    /// What changed.
    pub change: Change,
}

impl Written {
    /// What was done, in one line.
    pub fn line(&self) -> String {
        let file = render(&self.file);
        let link = &self.link;
        match &self.change {
            Change::Created => {
                format!("{file} written: Claude Code runs {link} as its Bash from its next start")
            }
            Change::Added => {
                format!("{file}: Claude Code runs {link} as its Bash from its next start")
            }
            Change::Replaced(old) => format!(
                "{file}: Claude Code runs {link} as its Bash from its next start, in place of \
                 {old}"
            ),
            Change::Already => format!("{file}: Claude Code runs {link} as its Bash already"),
        }
    }
}

/// Set the variable in Claude Code's user settings file to `link`. The installer gives
/// the `current\agent\bash.exe` that follows its upgrades.
///
/// # Errors
///
/// No settings file can be named, a file that could not be read or written, or one that is
/// not strict JSON: that message ends in the line to add by hand.
pub fn write_for(link: &Path) -> Result<Written, String> {
    let file = settings_file()?;
    let value = cash_win32::path::to_backslash(link);
    let change = match std::fs::read(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", render(dir)))?;
            }
            write_new(&file, &new_file(&value)).map_err(|e| format!("{}: {e}", render(&file)))?;
            Change::Created
        }
        Err(e) => return Err(format!("{}: {e}", render(&file))),
        Ok(bytes) => {
            let refused = |why: &str| {
                format!(
                    "{} is not strict JSON ({why}); nothing changed. For Claude Code, add this \
                     to its top-level object by hand:\n  \"{ENV}\": {{ \"{VARIABLE}\": {} }}",
                    render(&file),
                    json_string(&value)
                )
            };
            let text = String::from_utf8(bytes).map_err(|_| refused("it is not UTF-8 text"))?;
            match set_in(&text, &value).map_err(|why| refused(&why))? {
                Set::Already => Change::Already,
                Set::Added(new) => {
                    crate::terminal_profile::replace_file(&file, &new)
                        .map_err(|e| format!("{}: {e}", render(&file)))?;
                    Change::Added
                }
                Set::Replaced { text: new, old } => {
                    crate::terminal_profile::replace_file(&file, &new)
                        .map_err(|e| format!("{}: {e}", render(&file)))?;
                    Change::Replaced(old)
                }
            }
        }
    };
    Ok(Written {
        file,
        link: value,
        change,
    })
}

/// Take the variable out of the settings file when it names a cash link, without a word:
/// whether it did. For the installer's uninstall step.
///
/// # Errors
///
/// A file that could not be read or written, or one that is not strict JSON, named.
pub fn remove_quietly() -> Result<bool, String> {
    remove().map(|(_, removal)| matches!(removal, Removal::Removed))
}

/// Whether the variable in the settings file names a cash link, so an install writes it
/// again for itself.
pub fn is_set() -> bool {
    settings_file()
        .ok()
        .and_then(|file| std::fs::read_to_string(file).ok())
        .and_then(|text| variable_in(&text))
        .is_some_and(|value| is_cash_link(&value))
}

/// Whether Claude Code is on this machine.
pub fn claude_code_detected() -> bool {
    cash_win32::claude_code::detected()
}

/// What [`remove`] found.
enum Removal {
    NoFile,
    NoVariable,
    /// The variable names something else, given here, and was left.
    NotCash(String),
    Removed,
}

fn remove() -> Result<(PathBuf, Removal), String> {
    let file = settings_file()?;
    let text = match std::fs::read(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((file, Removal::NoFile)),
        Err(e) => return Err(format!("{}: {e}", render(&file))),
        Ok(bytes) => String::from_utf8(bytes)
            .map_err(|_| format!("{} is not UTF-8 text; left as it is", render(&file)))?,
    };
    let removal = match remove_in(&text).map_err(|why| {
        format!(
            "{} is not strict JSON ({why}); left as it is",
            render(&file)
        )
    })? {
        Remove::NoVariable => Removal::NoVariable,
        Remove::NotCash(value) => Removal::NotCash(value),
        Remove::Removed(new) => {
            crate::terminal_profile::replace_file(&file, &new)
                .map_err(|e| format!("{}: {e}", render(&file)))?;
            Removal::Removed
        }
    };
    Ok((file, removal))
}

fn settings_file() -> Result<PathBuf, String> {
    cash_win32::claude_code::settings_file()
        .ok_or_else(|| "neither CLAUDE_CONFIG_DIR nor USERPROFILE is set".to_owned())
}

/// Write a new file whole or not at all: a file beside it, renamed to its name.
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    let temporary = path.with_extension("json.cash-new");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

fn render(path: &Path) -> String {
    cash_win32::path::render(path)
}

/// Whether a value of the variable names a cash link: a path ending in
/// `\agent\bash.exe`, in any case, with either slash.
fn is_cash_link(value: &str) -> bool {
    value
        .replace('/', "\\")
        .to_ascii_lowercase()
        .ends_with(r"\agent\bash.exe")
}

/// A settings file holding the variable alone.
fn new_file(value: &str) -> String {
    format!(
        "{{\n  \"{ENV}\": {{\n    \"{VARIABLE}\": {}\n  }}\n}}\n",
        json_string(value)
    )
}

// ---- the edit, on the text ------------------------------------------------------------

/// What [`set_in`] makes of a file.
#[derive(Debug, PartialEq, Eq)]
enum Set {
    /// The variable holds the value already.
    Already,
    /// The file with the variable added.
    Added(String),
    /// The file with the variable's value replaced, and the old value.
    Replaced { text: String, old: String },
}

/// What [`remove_in`] makes of a file.
#[derive(Debug, PartialEq, Eq)]
enum Remove {
    NoVariable,
    NotCash(String),
    /// The file without the variable.
    Removed(String),
}

/// The variable's value in a settings file's text, when it is a string there.
fn variable_in(text: &str) -> Option<String> {
    let root = json::parse(text).ok()?;
    let json::Kind::Object(members) = &root.kind else {
        return None;
    };
    let env = last(members, ENV)?;
    let json::Kind::Object(variables) = &env.value.kind else {
        return None;
    };
    match &last(variables, VARIABLE)?.value.kind {
        json::Kind::String(value) => Some(value.clone()),
        _ => None,
    }
}

/// The last member named `key`, the one a JSON reader keeps.
fn last<'a>(members: &'a [json::Member], key: &str) -> Option<&'a json::Member> {
    members.iter().rev().find(|member| member.key == key)
}

/// The last member named `key` and where it is.
fn last_at<'a>(members: &'a [json::Member], key: &str) -> Option<(usize, &'a json::Member)> {
    members
        .iter()
        .enumerate()
        .rev()
        .find(|(_, member)| member.key == key)
}

/// How a value is shown to the user: a string as its text, anything else as written.
fn shown_value(text: &str, node: &json::Node) -> String {
    match &node.kind {
        json::Kind::String(value) => value.clone(),
        _ => text
            .get(node.start..node.end)
            .unwrap_or_default()
            .to_owned(),
    }
}

/// `text` with the variable set to `value`; `Err` says why the file is refused.
fn set_in(text: &str, value: &str) -> Result<Set, String> {
    let root = json::parse(text)?;
    let json::Kind::Object(members) = &root.kind else {
        return Err("its top level is not an object".to_owned());
    };
    let new_value = json_string(value);
    let layout = Layout::of(text, &root, members);
    let Some(env) = last(members, ENV) else {
        let added = put_first(text, &root, members, &layout, |indent| match indent {
            Some(indent) => format!(
                "\"{ENV}\": {{{nl}{indent}{unit}\"{VARIABLE}\": {new_value}{nl}{indent}}}",
                nl = layout.newline,
                unit = layout.unit
            ),
            None => format!("\"{ENV}\": {{ \"{VARIABLE}\": {new_value} }}"),
        });
        return Ok(Set::Added(added));
    };
    let json::Kind::Object(variables) = &env.value.kind else {
        return Err(format!("its \"{ENV}\" is not an object"));
    };
    if let Some(variable) = last(variables, VARIABLE) {
        if matches!(&variable.value.kind, json::Kind::String(old) if old == value) {
            return Ok(Set::Already);
        }
        return Ok(Set::Replaced {
            text: splice(text, variable.value.start, variable.value.end, &new_value),
            old: shown_value(text, &variable.value),
        });
    }
    Ok(Set::Added(put_first(
        text,
        &env.value,
        variables,
        &layout,
        |_| format!("\"{VARIABLE}\": {new_value}"),
    )))
}

/// `text` without the variable, when it names a cash link; `Err` says why the file is
/// not read.
fn remove_in(text: &str) -> Result<Remove, String> {
    let root = json::parse(text)?;
    let json::Kind::Object(members) = &root.kind else {
        return Err("its top level is not an object".to_owned());
    };
    let Some((env_at, env)) = last_at(members, ENV) else {
        return Ok(Remove::NoVariable);
    };
    let json::Kind::Object(variables) = &env.value.kind else {
        return Ok(Remove::NoVariable);
    };
    let Some((at, variable)) = last_at(variables, VARIABLE) else {
        return Ok(Remove::NoVariable);
    };
    match &variable.value.kind {
        json::Kind::String(value) if is_cash_link(value) => {}
        _ => return Ok(Remove::NotCash(shown_value(text, &variable.value))),
    }
    Ok(Remove::Removed(if variables.len() == 1 {
        without_member(text, &root, members, env_at)
    } else {
        without_member(text, &env.value, variables, at)
    }))
}

/// How the file is laid out: its line ending and one level of indent.
struct Layout {
    newline: &'static str,
    unit: String,
}

impl Layout {
    fn of(text: &str, root: &json::Node, members: &[json::Member]) -> Self {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let unit = members
            .first()
            .and_then(|first| {
                let before = text.get(root.start + 1..first.key_start)?;
                let indent = before.get(before.rfind('\n')? + 1..)?;
                indent
                    .strip_prefix(line_indent(text, root.start))
                    .filter(|unit| !unit.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "  ".to_owned());
        Self { newline, unit }
    }
}

/// The spaces and tabs that begin the line holding `at`.
fn line_indent(text: &str, at: usize) -> &str {
    let start = text
        .get(..at)
        .and_then(|before| before.rfind('\n'))
        .map_or(0, |newline| newline + 1);
    let line = text.get(start..).unwrap_or_default();
    let width = line.len() - line.trim_start_matches([' ', '\t']).len();
    line.get(..width).unwrap_or_default()
}

/// `text` with `start..end` replaced by `with`.
fn splice(text: &str, start: usize, end: usize, with: &str) -> String {
    let mut out = String::with_capacity(text.len() + with.len());
    out.push_str(text.get(..start).unwrap_or_default());
    out.push_str(with);
    out.push_str(text.get(end..).unwrap_or_default());
    out
}

/// `text` with a member put first in the object `node`, laid out as its other members
/// are. `member` gives the member's text: given the indent of its line when the object
/// has a member a line, `None` when the object is on one line.
fn put_first(
    text: &str,
    node: &json::Node,
    members: &[json::Member],
    layout: &Layout,
    member: impl Fn(Option<&str>) -> String,
) -> String {
    if let Some(first) = members.first() {
        let before = text
            .get(node.start + 1..first.key_start)
            .unwrap_or_default();
        // The member goes where the first one starts, followed by what came before that
        // one, so the first one keeps its line and indent.
        let inserted = match before.rfind('\n') {
            Some(newline) => {
                let indent = before.get(newline + 1..).unwrap_or_default();
                format!("{},{before}", member(Some(indent)))
            }
            None => format!("{}, ", member(None)),
        };
        return splice(text, first.key_start, first.key_start, &inserted);
    }
    let inside = if text.contains('\n') {
        let outer = line_indent(text, node.start);
        let indent = format!("{outer}{}", layout.unit);
        format!(
            "{nl}{indent}{}{nl}{outer}",
            member(Some(&indent)),
            nl = layout.newline
        )
    } else {
        format!(" {} ", member(None))
    };
    splice(text, node.start + 1, node.end - 1, &inside)
}

/// `text` without the member at `index` of the object `node`: the inverse of
/// [`put_first`], so that adding and removing gives back the file to the byte.
fn without_member(text: &str, node: &json::Node, members: &[json::Member], index: usize) -> String {
    let (start, end) = match (members.get(index), members.get(index + 1)) {
        _ if members.len() == 1 => (node.start + 1, node.end - 1),
        // Up to the next member: its comma, and the space before the next one, which
        // keeps this one's line and indent.
        (Some(this), Some(next)) => (this.key_start, next.key_start),
        // The last: from the end of the one before, its comma included.
        (Some(this), None) => (
            members
                .get(index.wrapping_sub(1))
                .map_or(node.start + 1, |before| before.value.end),
            this.value.end,
        ),
        (None, _) => return text.to_owned(),
    };
    splice(text, start, end, "")
}

/// A strict JSON reader that keeps where each member and value is in the text: no
/// comments, no trailing commas, as Claude Code's settings files are read.
mod json {
    /// A value and where it is: `start..end` in the text.
    pub struct Node {
        pub start: usize,
        pub end: usize,
        pub kind: Kind,
    }

    pub enum Kind {
        /// An object's members, in order.
        Object(Vec<Member>),
        /// A string, unescaped.
        String(String),
        /// Anything else: an array, a number, `true`, `false` or `null`.
        Other,
    }

    /// A member of an object: its key unescaped, where the key's opening quote is, and
    /// its value.
    pub struct Member {
        pub key: String,
        pub key_start: usize,
        pub value: Node,
    }

    /// How deep values may nest, so no file can exhaust the stack.
    const DEEPEST: usize = 256;

    /// The one value of `text`, a UTF-8 byte order mark before it allowed; `Err` says
    /// what is wrong and on which line.
    pub fn parse(text: &str) -> Result<Node, String> {
        let mut reader = Reader {
            text,
            bytes: text.as_bytes(),
            at: 0,
            depth: 0,
        };
        if text.starts_with('\u{feff}') {
            reader.at = '\u{feff}'.len_utf8();
        }
        reader.space();
        let node = reader.value()?;
        reader.space();
        if reader.at < reader.bytes.len() {
            return Err(reader.unexpected());
        }
        Ok(node)
    }

    struct Reader<'a> {
        text: &'a str,
        bytes: &'a [u8],
        at: usize,
        depth: usize,
    }

    impl Reader<'_> {
        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.at).copied()
        }

        fn line(&self) -> usize {
            self.text
                .get(..self.at)
                .unwrap_or_default()
                .matches('\n')
                .count()
                + 1
        }

        fn unexpected(&self) -> String {
            let line = self.line();
            match self
                .text
                .get(self.at..)
                .and_then(|rest| rest.chars().next())
            {
                None => "it ends too early".to_owned(),
                Some('/') => format!("a comment on line {line}"),
                Some(c) => format!("`{c}` on line {line}"),
            }
        }

        fn space(&mut self) {
            while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                self.at += 1;
            }
        }

        fn expect(&mut self, byte: u8) -> Result<(), String> {
            if self.peek() == Some(byte) {
                self.at += 1;
                Ok(())
            } else {
                Err(self.unexpected())
            }
        }

        fn value(&mut self) -> Result<Node, String> {
            self.depth += 1;
            if self.depth > DEEPEST {
                return Err(format!("values nested too deep on line {}", self.line()));
            }
            let start = self.at;
            let kind = match self.peek() {
                Some(b'{') => Kind::Object(self.object()?),
                Some(b'[') => {
                    self.array()?;
                    Kind::Other
                }
                Some(b'"') => Kind::String(self.string()?),
                Some(b't') => self.word("true")?,
                Some(b'f') => self.word("false")?,
                Some(b'n') => self.word("null")?,
                Some(b'-' | b'0'..=b'9') => self.number()?,
                _ => return Err(self.unexpected()),
            };
            self.depth -= 1;
            Ok(Node {
                start,
                end: self.at,
                kind,
            })
        }

        fn object(&mut self) -> Result<Vec<Member>, String> {
            self.at += 1;
            self.space();
            let mut members = Vec::new();
            if self.peek() == Some(b'}') {
                self.at += 1;
                return Ok(members);
            }
            loop {
                self.space();
                if self.peek() != Some(b'"') {
                    if !members.is_empty() && self.peek() == Some(b'}') {
                        return Err(format!("a comma before `}}` on line {}", self.line()));
                    }
                    return Err(self.unexpected());
                }
                let key_start = self.at;
                let key = self.string()?;
                self.space();
                self.expect(b':')?;
                self.space();
                let value = self.value()?;
                members.push(Member {
                    key,
                    key_start,
                    value,
                });
                self.space();
                match self.peek() {
                    Some(b',') => self.at += 1,
                    Some(b'}') => {
                        self.at += 1;
                        return Ok(members);
                    }
                    _ => return Err(self.unexpected()),
                }
            }
        }

        fn array(&mut self) -> Result<(), String> {
            self.at += 1;
            self.space();
            if self.peek() == Some(b']') {
                self.at += 1;
                return Ok(());
            }
            loop {
                self.space();
                if self.peek() == Some(b']') {
                    return Err(format!("a comma before `]` on line {}", self.line()));
                }
                self.value()?;
                self.space();
                match self.peek() {
                    Some(b',') => self.at += 1,
                    Some(b']') => {
                        self.at += 1;
                        return Ok(());
                    }
                    _ => return Err(self.unexpected()),
                }
            }
        }

        fn word(&mut self, word: &str) -> Result<Kind, String> {
            if self
                .bytes
                .get(self.at..)
                .is_some_and(|rest| rest.starts_with(word.as_bytes()))
            {
                self.at += word.len();
                Ok(Kind::Other)
            } else {
                Err(self.unexpected())
            }
        }

        fn digits(&mut self) -> Result<(), String> {
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.unexpected());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
            Ok(())
        }

        fn number(&mut self) -> Result<Kind, String> {
            if self.peek() == Some(b'-') {
                self.at += 1;
            }
            if self.peek() == Some(b'0') {
                self.at += 1;
            } else {
                self.digits()?;
            }
            if self.peek() == Some(b'.') {
                self.at += 1;
                self.digits()?;
            }
            if matches!(self.peek(), Some(b'e' | b'E')) {
                self.at += 1;
                if matches!(self.peek(), Some(b'+' | b'-')) {
                    self.at += 1;
                }
                self.digits()?;
            }
            Ok(Kind::Other)
        }

        fn hex4(&mut self) -> Result<u32, String> {
            let digits = self
                .text
                .get(self.at..self.at + 4)
                .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .ok_or_else(|| format!("a bad \\u escape on line {}", self.line()))?;
            let code = u32::from_str_radix(digits, 16)
                .map_err(|_| format!("a bad \\u escape on line {}", self.line()))?;
            self.at += 4;
            Ok(code)
        }

        fn string(&mut self) -> Result<String, String> {
            self.at += 1;
            let mut out = String::new();
            loop {
                let run = self.at;
                while matches!(self.peek(), Some(byte) if byte != b'"' && byte != b'\\' && byte >= 0x20)
                {
                    self.at += 1;
                }
                // Only ASCII ends a run, so the run is whole characters.
                out.push_str(self.text.get(run..self.at).unwrap_or_default());
                match self.peek() {
                    Some(b'"') => {
                        self.at += 1;
                        return Ok(out);
                    }
                    Some(b'\\') => {
                        self.at += 1;
                        let escaped = self.peek();
                        self.at += 1;
                        match escaped {
                            Some(b'"') => out.push('"'),
                            Some(b'\\') => out.push('\\'),
                            Some(b'/') => out.push('/'),
                            Some(b'b') => out.push('\u{8}'),
                            Some(b'f') => out.push('\u{c}'),
                            Some(b'n') => out.push('\n'),
                            Some(b'r') => out.push('\r'),
                            Some(b't') => out.push('\t'),
                            Some(b'u') => {
                                let mut code = self.hex4()?;
                                if (0xD800..0xDC00).contains(&code)
                                    && self.bytes.get(self.at..self.at + 2) == Some(b"\\u")
                                {
                                    let back = self.at;
                                    self.at += 2;
                                    let low = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&low) {
                                        code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                    } else {
                                        self.at = back;
                                    }
                                }
                                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                            }
                            _ => {
                                self.at -= 1;
                                return Err(format!("a bad escape on line {}", self.line()));
                            }
                        }
                    }
                    None => return Err("it ends inside a string".to_owned()),
                    Some(_) => {
                        return Err(format!(
                            "a control character in a string on line {}",
                            self.line()
                        ));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = r"C:\Users\me\scoop\apps\cash\current\agent\bash.exe";
    const GIT_BASH: &str = r"C:\Program Files\Git\bin\bash.exe";

    fn added(text: &str) -> String {
        match set_in(text, LINK) {
            Ok(Set::Added(new)) => new,
            other => panic!("not added: {other:?}"),
        }
    }

    fn removed(text: &str) -> String {
        match remove_in(text) {
            Ok(Remove::Removed(new)) => new,
            other => panic!("not removed: {other:?}"),
        }
    }

    /// Every edit is strict JSON, holds the link, and the removal gives the file back.
    fn round_trip(before: &str, expected: &str) {
        let after = added(before);
        assert_eq!(after, expected);
        assert!(json::parse(&after).is_ok(), "{after}");
        assert_eq!(variable_in(&after).as_deref(), Some(LINK));
        assert_eq!(set_in(&after, LINK), Ok(Set::Already));
        assert_eq!(removed(&after), before);
    }

    #[test]
    fn a_new_file_holds_the_variable_alone() {
        let text = new_file(LINK);
        assert_eq!(
            text,
            "{\n  \"env\": {\n    \"CLAUDE_CODE_GIT_BASH_PATH\": \
             \"C:\\\\Users\\\\me\\\\scoop\\\\apps\\\\cash\\\\current\\\\agent\\\\bash.exe\"\n  \
             }\n}\n"
        );
        assert_eq!(variable_in(&text).as_deref(), Some(LINK));
        assert_eq!(removed(&text), "{}\n");
    }

    #[test]
    fn a_file_without_env_gets_it_first_and_keeps_the_rest_to_the_byte() {
        round_trip(
            "{\n  \"$schema\": \"https://json.schemastore.org/claude-code-settings.json\",\n  \
             \"model\": \"opus\"\n}\n",
            "{\n  \"env\": {\n    \"CLAUDE_CODE_GIT_BASH_PATH\": \
             \"C:\\\\Users\\\\me\\\\scoop\\\\apps\\\\cash\\\\current\\\\agent\\\\bash.exe\"\n  \
             },\n  \"$schema\": \"https://json.schemastore.org/claude-code-settings.json\",\n  \
             \"model\": \"opus\"\n}\n",
        );
    }

    #[test]
    fn crlf_and_a_four_space_indent_are_kept() {
        let before = "{\r\n    \"permissions\": {\r\n        \"allow\": [\"Bash(ls:*)\"]\r\n    \
                      }\r\n}\r\n";
        let after = added(before);
        assert!(
            after.starts_with("{\r\n    \"env\": {\r\n        \"CLAUDE_CODE_GIT_BASH_PATH\": \"C:"),
            "{after:?}"
        );
        assert!(
            after.contains("bash.exe\"\r\n    },\r\n    \"permissions\": {\r\n"),
            "{after:?}"
        );
        assert!(!after.replace("\r\n", "").contains('\n'), "{after:?}");
        assert_eq!(removed(&after), before);
    }

    #[test]
    fn nested_objects_before_env_are_left_and_the_key_goes_first_in_env() {
        let before = "{\n  \"permissions\": { \"deny\": [], \"env\": {} },\n  \"hooks\": {\n    \
                      \"Stop\": [{ \"hooks\": [] }]\n  },\n  \"env\": {\n    \"FOO\": \"1\",\n    \
                      \"BAR\": \"2\"\n  }\n}\n";
        let after = added(before);
        assert!(
            after.contains(
                "\"env\": {\n    \"CLAUDE_CODE_GIT_BASH_PATH\": \"C:\\\\Users\\\\me\\\\scoop\\\\apps\\\\cash\\\\current\\\\agent\\\\bash.exe\",\n    \"FOO\": \"1\""
            ),
            "{after}"
        );
        // The `env` inside `permissions` is not the settings' one.
        assert!(after.contains("\"permissions\": { \"deny\": [], \"env\": {} },"));
        assert_eq!(variable_in(&after).as_deref(), Some(LINK));
        assert_eq!(removed(&after), before);
    }

    #[test]
    fn the_key_last_in_env_comes_out_with_its_comma() {
        let before = "{\n  \"env\": {\n    \"FOO\": \"1\",\n    \"CLAUDE_CODE_GIT_BASH_PATH\": \
                      \"D:/cash/agent/bash.exe\"\n  }\n}\n";
        assert_eq!(
            removed(before),
            "{\n  \"env\": {\n    \"FOO\": \"1\"\n  }\n}\n"
        );
    }

    #[test]
    fn env_alone_goes_with_its_last_variable() {
        let before = "{\n  \"model\": \"opus\",\n  \"env\": {\n    \"CLAUDE_CODE_GIT_BASH_PATH\": \
                      \"C:\\\\x\\\\Agent\\\\Bash.EXE\"\n  }\n}\n";
        assert_eq!(removed(before), "{\n  \"model\": \"opus\"\n}\n");
    }

    #[test]
    fn an_empty_object_and_an_empty_env_are_filled() {
        assert_eq!(
            added("{}\n"),
            format!(
                "{{\n  \"env\": {{\n    \"{VARIABLE}\": {}\n  }}\n}}\n",
                json_string(LINK)
            )
        );
        assert_eq!(
            added("{}"),
            format!("{{ \"env\": {{ \"{VARIABLE}\": {} }} }}", json_string(LINK))
        );
        let after = added("{\n  \"env\": {}\n}\n");
        assert_eq!(
            after,
            format!(
                "{{\n  \"env\": {{\n    \"{VARIABLE}\": {}\n  }}\n}}\n",
                json_string(LINK)
            )
        );
    }

    #[test]
    fn a_file_on_one_line_stays_on_one_line() {
        round_trip(
            "{\"model\":\"opus\"}",
            &format!(
                "{{\"env\": {{ \"{VARIABLE}\": {} }}, \"model\":\"opus\"}}",
                json_string(LINK)
            ),
        );
    }

    #[test]
    fn another_bash_is_replaced_and_named() {
        let before = format!(
            "{{\n  \"env\": {{\n    \"{VARIABLE}\": {},\n    \"X\": \"y\"\n  }}\n}}\n",
            json_string(GIT_BASH)
        );
        let Ok(Set::Replaced { text, old }) = set_in(&before, LINK) else {
            panic!("not replaced");
        };
        assert_eq!(old, GIT_BASH);
        assert_eq!(
            text,
            before.replace(&json_string(GIT_BASH), &json_string(LINK))
        );
        // Git Bash is not cash's to take out.
        assert_eq!(remove_in(&before), Ok(Remove::NotCash(GIT_BASH.to_owned())));
        // A value that is not a string is named as written.
        let number = format!("{{ \"env\": {{ \"{VARIABLE}\": 12 }} }}");
        assert!(matches!(set_in(&number, LINK), Ok(Set::Replaced { old, .. }) if old == "12"));
    }

    #[test]
    fn the_same_value_changes_nothing() {
        let text = new_file(LINK);
        assert_eq!(set_in(&text, LINK), Ok(Set::Already));
    }

    #[test]
    fn nothing_to_remove_is_said() {
        assert_eq!(remove_in("{}"), Ok(Remove::NoVariable));
        assert_eq!(
            remove_in("{ \"env\": { \"A\": \"b\" } }"),
            Ok(Remove::NoVariable)
        );
        assert_eq!(remove_in("{ \"env\": 3 }"), Ok(Remove::NoVariable));
    }

    #[test]
    fn a_file_that_is_not_strict_json_is_refused() {
        for (text, why) in [
            ("{\n  // mine\n  \"a\": 1\n}", "a comment on line 2"),
            ("{\n  \"a\": 1,\n}", "a comma before `}` on line 3"),
            ("{ \"a\": [1, 2,] }", "a comma before `]` on line 1"),
            ("{ \"a\": 1 } x", "`x` on line 1"),
            ("{ \"a\": 01 }", "`1` on line 1"),
            ("{ \"a\": 'b' }", "`'` on line 1"),
            ("{ \"a\": \"b", "it ends inside a string"),
            ("", "it ends too early"),
            ("{ \"a\": \"\\q\" }", "a bad escape on line 1"),
        ] {
            assert_eq!(set_in(text, LINK), Err(why.to_owned()), "{text}");
            assert_eq!(remove_in(text), Err(why.to_owned()), "{text}");
        }
        assert_eq!(
            set_in("[1, 2]", LINK),
            Err("its top level is not an object".to_owned())
        );
        assert_eq!(
            set_in("{ \"env\": [] }", LINK),
            Err("its \"env\" is not an object".to_owned())
        );
        assert_eq!(
            set_in(&"[".repeat(1000), LINK),
            Err("values nested too deep on line 1".to_owned())
        );
    }

    #[test]
    fn strings_numbers_and_a_byte_order_mark_are_read() {
        let text = "\u{feff}{ \"a\": -1.5e+3, \"b\": [true, false, null], \"c\": \"\\u00e9\\ud83d\\ude00\\\"\" }";
        let root = json::parse(text).unwrap();
        let json::Kind::Object(members) = root.kind else {
            panic!("not an object");
        };
        assert_eq!(members.len(), 3);
        assert!(
            matches!(&members[2].value.kind, json::Kind::String(s) if s == "\u{e9}\u{1f600}\"")
        );
        let after = added(text);
        assert!(
            after.starts_with("\u{feff}{\"env\"") || after.starts_with("\u{feff}{ \"env\""),
            "{after}"
        );
    }

    #[test]
    fn only_a_cash_agent_link_counts_as_cash() {
        assert!(is_cash_link(LINK));
        assert!(is_cash_link("D:/Tools/CASH/Agent/bash.exe"));
        assert!(!is_cash_link(GIT_BASH));
        assert!(!is_cash_link(r"C:\agent\bash.exe.bak"));
    }
}
