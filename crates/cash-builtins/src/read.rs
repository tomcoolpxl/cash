use clap::{FromArgMatches as _, Parser};
use itertools::Itertools;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use cash_core::{ErrorKind, builtins, variables};
use cash_win32::conin::{CTRL_C, CTRL_D};

use std::io::{Read, Write};
use utf8_chars::BufReadCharsExt;

/// Exit code returned when `read` times out.
/// This is 128 + SIGALRM (14) = 142, matching bash behavior.
const TIMEOUT_EXIT_CODE: u8 = 142;

/// Backslash character used for escape processing.
const BACKSLASH: char = '\\';
/// Default line delimiter (newline).
const DEFAULT_DELIMITER: char = '\n';
/// NUL character used as delimiter when `-d ''` is specified.
const NUL_DELIMITER: char = '\0';
/// Put before a character a backslash escaped, as Bash puts its `CTLESC`, so that splitting
/// by IFS keeps it in its field; and before itself where the input holds it, with or without
/// `-r`. It is taken out of every value ([`unmarked`]). The escape was taken out as the line was read, and `read x
/// y <<< 'a\ b c'` split at the escaped space.
const ESCAPED: char = '\u{1}';

/// Parse standard input.
#[derive(Parser, Clone)]
pub(crate) struct ReadCommand {
    /// Optionally, name of an array variable to receive read words
    /// of input.
    #[clap(short = 'a', value_name = "VAR_NAME")]
    array_variable: Option<String>,

    /// Optionally, a delimiter to use other than a newline character.
    #[clap(short = 'd')]
    delimiter: Option<String>,

    /// Use readline-like input.
    #[clap(short = 'e')]
    use_readline: bool,

    /// Use readline-like input with Bash completion.
    ///
    /// Cash's compact editor does not yet provide completion, so `-E` currently
    /// differs from `-e` only in accepting Bash's documented spelling.
    #[clap(short = 'E')]
    use_readline_with_bash_completion: bool,

    /// Provide text to use as initial input for readline.
    #[clap(short = 'i', value_name = "STR")]
    initial_text: Option<String>,

    /// Read only the first N characters or until a specified
    /// delimiter is reached, whichever happens first.
    ///
    /// Taken as text, so that what is no count is said as Bash says it, `-1: invalid
    /// number`, status 1; clap refused `-1` as an option, status 2.
    #[clap(short = 'n', value_name = "COUNT", allow_hyphen_values = true)]
    return_after_n_chars: Vec<String>,

    /// Read exactly N characters, ignoring any specified delimiter.
    #[clap(short = 'N', value_name = "COUNT", allow_hyphen_values = true)]
    return_after_n_chars_no_delimiter: Vec<String>,

    /// The first `-n`/`-N` value that is no count, populated by `Command::new`.
    #[clap(skip)]
    invalid_count: Option<String>,

    /// Last `-n`/`-N` value in command-line order, populated by `Command::new`.
    #[clap(skip)]
    ordered_char_limit: Option<usize>,

    /// Whether any `-N` occurred. Bash keeps delimiter suppression enabled even
    /// when a later `-n` replaces the count.
    #[clap(skip)]
    saw_capital_n: bool,

    /// Prompt to display before reading.
    #[clap(short = 'p')]
    prompt: Option<String>,

    /// Read input in raw mode; no escape sequences.
    #[clap(short = 'r')]
    raw_mode: bool,

    /// Do not echo input.
    #[clap(short = 's')]
    silent: bool,

    /// Specify timeout in seconds; fail if the timeout elapses before
    /// input is completed.
    #[clap(short = 't', value_name = "SECONDS", allow_hyphen_values = true)]
    timeout_in_seconds: Option<String>,

    /// File descriptor to read from instead of stdin.
    ///
    /// Taken as text, so that what is none is said as Bash says it, status 1.
    #[clap(short = 'u', name = "FD", allow_hyphen_values = true)]
    fd_text: Option<String>,

    /// The `-u` descriptor, populated by `Command::new`.
    #[clap(skip)]
    fd_num_to_read: Option<u8>,

    /// Optionally, names of variables to receive read input.
    variable_names: Vec<String>,
}

impl builtins::Command for ReadCommand {
    type Error = cash_core::Error;

    /// The command line as clap parsed it the last time it was the same, as it is for each
    /// line of `while read -r line`: clap's parse of read's thirteen options was a large
    /// part of each line's time.
    fn new<I>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = String>,
    {
        builtins::parse_remembered(args.into_iter().collect(), Self::parse_line)
    }

    async fn execute<SE: cash_core::ShellExtensions>(
        &self,
        context: cash_core::ExecutionContext<'_, SE>,
    ) -> Result<cash_core::ExecutionResult, Self::Error> {
        self.run(context).await
    }
}

impl ReadCommand {
    /// The command line, as clap parses it, with which of `-n` and `-N` came last.
    fn parse_line(args: Vec<String>) -> Result<Self, clap::Error> {
        let matches = builtins::clap_command::<Self>().try_get_matches_from(args)?;
        let lower_n = last_indexed_value(&matches, "return_after_n_chars");
        let capital_n = last_indexed_value(&matches, "return_after_n_chars_no_delimiter");
        let ordered_char_limit = match (lower_n, capital_n) {
            (Some(lower), Some(capital)) => Some(if lower.0 > capital.0 {
                lower.1
            } else {
                capital.1
            }),
            (Some(lower), None) => Some(lower.1),
            (None, Some(capital)) => Some(capital.1),
            (None, None) => None,
        };
        let saw_capital_n = capital_n.is_some();
        let mut command = Self::from_arg_matches(&matches)?;
        command.ordered_char_limit = ordered_char_limit;
        command.saw_capital_n = saw_capital_n;
        command.invalid_count = first_invalid_count(&matches);
        command.fd_num_to_read = command
            .fd_text
            .as_deref()
            .and_then(|text| text.trim().parse::<u8>().ok());
        Ok(command)
    }

    /// `-n`, `-N`, `-u` or `-t` given what is none, said as Bash says it, status 1.
    fn validate_numbers(
        &self,
        context: &cash_core::ExecutionContext<'_, impl cash_core::ShellExtensions>,
    ) -> Result<Option<cash_core::ExecutionResult>, cash_core::Error> {
        let problem = if let Some(text) = &self.invalid_count {
            format!("{text}: invalid number")
        } else if let Some(text) = &self.fd_text
            && self.fd_num_to_read.is_none()
        {
            match text.trim().parse::<i64>() {
                Ok(fd) if fd >= 0 => {
                    format!("{text}: invalid file descriptor: Bad file descriptor")
                }
                _ => format!("{text}: invalid file descriptor specification"),
            }
        } else {
            return self.validate_timeout(context);
        };
        writeln!(
            context.error_stream(),
            "{}: {problem}",
            context.command_name
        )?;
        Ok(Some(cash_core::ExecutionResult::general_error()))
    }

    async fn run<SE: cash_core::ShellExtensions>(
        &self,
        mut context: cash_core::ExecutionContext<'_, SE>,
    ) -> Result<cash_core::ExecutionResult, cash_core::Error> {
        // Validate the counts, the descriptor and the timeout, if given.
        if let Some(result) = self.validate_numbers(&context)? {
            return Ok(result);
        }

        // Find the input stream to use.
        let fd_num = self.fd_num_to_read.map_or(
            cash_core::openfiles::OpenFiles::STDIN_FD,
            cash_core::ShellFd::from,
        );

        // Retrieve effective value of IFS for splitting.
        // We convert to owned String to release the borrow before the mutable borrow
        // needed for variable assignment.
        let ifs = context.shell.ifs().into_owned();

        // An explicit -t wins. Otherwise Bash uses a positive, valid TMOUT value;
        // invalid or zero TMOUT values simply mean no default timeout.
        let timeout_seconds = self.timeout_seconds().or_else(|| {
            context
                .shell
                .env()
                .get_str("TMOUT", context.shell)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
        });
        let timeout = timeout_seconds.map(Duration::from_secs_f64);

        // Perform the read operation (potentially with timeout).
        let history: Vec<String> = context.shell.history().map_or_default(|history| {
            history
                .iter()
                .map(|item| item.command_line.clone())
                .collect()
        });

        // Ctrl-C ends the wait for input. With a trap on INT, the trap runs and the read
        // goes on with what it had, as in Bash; without one the read is over, and so is
        // the script, or the line typed at the prompt.
        let mut progress = Progress::new();
        let read_result = loop {
            // A descriptor `-u` names must be open; standard input closed (`<&-`) is read,
            // as Bash reads it, and fails as a read. `-t 0` only asks whether input waits,
            // and on a closed standard input none does: status 1 and no message, as Bash.
            let Some(input_stream) = context.try_fd(fd_num) else {
                if self.fd_num_to_read.is_some() {
                    return Err(ErrorKind::InvalidFileDescriptor(fd_num).into());
                }
                if timeout == Some(Duration::ZERO) {
                    return Ok(cash_core::ExecutionResult::general_error());
                }
                return Err(ErrorKind::ClosedDescriptorRead(fd_num).into());
            };
            let attempt = self.read_line(
                input_stream,
                context.error_stream(),
                timeout,
                &mut progress,
                &history,
                context.shell,
            )?;
            match attempt {
                Attempt::Done(read_result) => break read_result,
                Attempt::Interrupted => {
                    if let Some(result) = run_interrupt_trap(&mut context).await? {
                        return Ok(result);
                    }
                }
            }
        };

        // Determine whether to skip IFS splitting (for -N option).
        let skip_ifs_splitting = self.ignores_delimiter();

        // Extract the input line and determine exit code based on result.
        let (input_line, result) = match &read_result {
            ReadResult::Line(line) => (Some(line.clone()), cash_core::ExecutionResult::success()),
            ReadResult::Eof(Some(line)) => (
                Some(line.clone()),
                cash_core::ExecutionResult::general_error(),
            ),
            ReadResult::Eof(None) | ReadResult::InputNotReady => {
                (None, cash_core::ExecutionResult::general_error())
            }
            ReadResult::TimedOut(partial) => (
                partial.clone(),
                cash_core::ExecutionResult::new(TIMEOUT_EXIT_CODE),
            ),
            ReadResult::InputReady => (None, cash_core::ExecutionResult::success()),
        };

        // Bash consumes the record before diagnosing that `read -a` cannot replace an
        // associative array. Preserve the old array and return failure after the read.
        if let Some(array_variable) = &self.array_variable
            && context
                .shell
                .env()
                .get(array_variable)
                .is_some_and(|(_, var)| var.value().is_associative_array())
        {
            writeln!(
                context.error_stream(),
                "{}: {array_variable}: not an indexed array",
                context.command_name
            )?;
            return Ok(cash_core::ExecutionResult::general_error());
        }

        // Assign input to variables based on options.
        assign_input_to_variables(
            context.shell,
            &context.params,
            input_line.as_deref(),
            &ifs,
            skip_ifs_splitting,
            self.array_variable.as_deref(),
            &self.variable_names,
        )
        .await?;

        Ok(result)
    }
}

/// Runs the trap on `INT` for a Ctrl-C that ended the wait for input.
///
/// With a trap set, the read goes on once it has run (`None`), as Bash's does, unless the
/// trap itself ends the shell or returns: then that is the read's result. With none, the
/// read ends as an interrupt, which is cash-core's to act on: it ends a script with
/// status 130, and abandons the line at the interactive prompt.
async fn run_interrupt_trap(
    context: &mut cash_core::ExecutionContext<'_, impl cash_core::ShellExtensions>,
) -> Result<Option<cash_core::ExecutionResult>, cash_core::Error> {
    let trap_result = context.shell.interrupt(&context.params).await?;
    Ok((!trap_result.is_normal_flow()).then_some(trap_result))
}

/// Assigns read input to shell variables based on the specified options.
///
/// This handles three modes:
/// - Array mode (`-a`): Split input by IFS and assign to array elements
/// - Named variables: Split input by IFS and assign to each variable, with remainder to last
/// - Default (`REPLY`): Assign entire input line to the `REPLY` variable
async fn assign_input_to_variables(
    shell: &mut cash_core::Shell<impl cash_core::ShellExtensions>,
    params: &cash_core::ExecutionParameters,
    input_line: Option<&str>,
    ifs: &str,
    skip_ifs_splitting: bool,
    array_variable: Option<&str>,
    variable_names: &[String],
) -> Result<(), cash_core::Error> {
    if let Some(array_variable) = array_variable {
        let literal_fields = build_array_fields(input_line, ifs, skip_ifs_splitting);
        shell.assign_variable(
            array_variable,
            None,
            variables::ShellValueLiteral::Array(variables::ArrayLiteral(literal_fields)),
        )?;
    } else if !variable_names.is_empty() {
        assign_to_named_variables(
            shell,
            params,
            input_line,
            ifs,
            skip_ifs_splitting,
            variable_names,
        )
        .await?;
    } else {
        shell.assign_variable(
            "REPLY",
            None,
            variables::ShellValueLiteral::Scalar(unmarked(input_line.unwrap_or_default())),
        )?;
    }
    Ok(())
}

/// Assigns split fields to named variables.
///
/// Fields are assigned one per variable, with any remaining fields joined by space
/// and assigned to the last variable. If there are more variables than fields,
/// the extra variables are set to empty strings.
async fn assign_to_named_variables(
    shell: &mut cash_core::Shell<impl cash_core::ShellExtensions>,
    params: &cash_core::ExecutionParameters,
    input_line: Option<&str>,
    ifs: &str,
    skip_ifs_splitting: bool,
    variable_names: &[String],
) -> Result<(), cash_core::Error> {
    let mut fields =
        build_variable_fields(input_line, ifs, skip_ifs_splitting, variable_names.len());

    for (i, name) in variable_names.iter().enumerate() {
        let is_last = i == variable_names.len() - 1;

        let value = if fields.is_empty() {
            String::new()
        } else if is_last {
            // Last variable gets all remaining fields joined by space.
            std::mem::take(&mut fields).into_iter().join(" ")
        } else {
            fields.pop_front().unwrap_or_default()
        };

        assign_read_value(shell, params, name, value).await?;

        if is_last {
            break;
        }
    }
    Ok(())
}

/// A `-t` timeout as Bash reads one: digits, and a fraction after a `.`, nothing else
/// (`1x`, `1e1`, `inf` and `-1` are invalid). Clap's float parser took `inf` and `1e1`,
/// and refused `1x` with its own words.
fn bash_timeout(text: &str) -> Option<f64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if !(digits(whole) && digits(fraction)) {
        return None;
    }
    if whole.is_empty() && fraction.is_empty() {
        return Some(0.0);
    }
    format!(
        "{}.{}",
        if whole.is_empty() { "0" } else { whole },
        fraction
    )
    .trim_end_matches('.')
    .parse()
    .ok()
}

/// Assign one `read` result, including Bash's `read 'array[subscript]'` form.
async fn assign_read_value(
    shell: &mut cash_core::Shell<impl cash_core::ShellExtensions>,
    params: &cash_core::ExecutionParameters,
    target: &str,
    value: String,
) -> Result<(), cash_core::Error> {
    match cash_parser::word::parse_parameter(target, &shell.parser_options())? {
        cash_parser::word::Parameter::Named(name) => {
            shell.assign_variable(&name, None, variables::ShellValueLiteral::Scalar(value))
        }
        cash_parser::word::Parameter::NamedWithIndex { name, index } => {
            let expand_once = shell.options().assoc_expand_once;
            let index = cash_core::expansion::resolve_subscript(
                shell,
                params,
                &name,
                &index,
                false,
                expand_once,
            )
            .await?;
            shell.assign_variable(
                &name,
                Some(index),
                variables::ShellValueLiteral::Scalar(value),
            )
        }
        cash_parser::word::Parameter::Positional(_)
        | cash_parser::word::Parameter::Special(_)
        | cash_parser::word::Parameter::NamedWithAllIndices { .. } => {
            Err(ErrorKind::CannotAssignToSpecialParameter(target.to_owned()).into())
        }
    }
}

/// Builds array field values from input, optionally splitting by IFS.
fn build_array_fields(
    input_line: Option<&str>,
    ifs: &str,
    skip_ifs_splitting: bool,
) -> Vec<(Option<String>, String)> {
    match input_line {
        Some(line) if skip_ifs_splitting => {
            // With -N, don't split - put entire input as single element.
            vec![(None, unmarked(line))]
        }
        Some(line) => {
            let fields: VecDeque<_> = split_line_by_ifs(ifs, line, None /* max_fields */);
            fields.into_iter().map(|f| (None, f)).collect()
        }
        None => vec![],
    }
}

/// Builds field values from input for assignment to named variables.
fn build_variable_fields(
    input_line: Option<&str>,
    ifs: &str,
    skip_ifs_splitting: bool,
    num_variables: usize,
) -> VecDeque<String> {
    match input_line {
        Some(line) if skip_ifs_splitting => {
            // With -N, don't split - put entire input in first variable.
            VecDeque::from([unmarked(line)])
        }
        Some(line) => split_line_by_ifs(ifs, line, Some(num_variables)),
        None => VecDeque::new(),
    }
}

/// Result of a `read` operation.
///
/// This enum clearly represents all possible outcomes of `read_line()`,
/// making the contract with callers explicit.
enum ReadResult {
    /// Successfully read a complete line (delimiter or char limit reached).
    Line(String),
    /// Reached end of input. Contains any partial content read before EOF.
    Eof(Option<String>),
    /// The operation timed out. Contains any partial content read before timeout.
    TimedOut(Option<String>),
    /// For `-t 0`: input is immediately available (exit 0).
    InputReady,
    /// For `-t 0`: no input immediately available (exit 1).
    InputNotReady,
}

/// How a wait for input ended.
enum Attempt {
    /// With the read's result.
    Done(ReadResult),
    /// With Ctrl-C. What the read had taken in is in its [`Progress`].
    Interrupted,
}

/// What a read has taken in so far. It is kept while a trap on `INT` runs, and the read
/// then goes on from it, as Bash's does: `read -n 5` interrupted after `ab` still ends
/// three characters later.
///
/// A line the terminal was still collecting is not part of it: Ctrl-C drops that line, as
/// a terminal driver does, and the read starts a new one.
struct Progress {
    /// When the read began. The time `-t` allows is counted from here, however often a
    /// trap interrupts the wait.
    started: Instant,
    /// Whether the read has shown its prompt, which it does once.
    prompted: bool,
    /// The characters read, after backslash processing.
    line: String,
    /// How many characters `line` holds. The limit of `-n` counts characters, and
    /// recounting a growing string on every one of them is quadratic.
    output_chars: usize,
    /// Whether the last character read was a backslash that quotes the next one.
    pending_backslash: bool,
    /// The line being edited under `-e`, which the editor shows again.
    editing: Option<String>,
}

impl Progress {
    /// Of a read that begins now.
    fn new() -> Self {
        Self {
            started: Instant::now(),
            prompted: false,
            line: String::new(),
            output_chars: 0,
            pending_backslash: false,
            editing: None,
        }
    }
}

/// Helper struct that encapsulates the state for reading input character by character.
///
/// This separates the concerns of character-level I/O with timeout handling from the
/// higher-level logic of line building and escape processing.
struct InputReader {
    /// The input source.
    input: std::io::BufReader<PolledInput>,
    /// The console's keys, when the input is a console and the read asks of it what a
    /// console collecting a line cannot do. Characters then come from here.
    console: Option<cash_win32::conin::Terminal>,
    /// Bytes from a malformed UTF-8 sequence, still owed to the caller one at a time.
    pending: VecDeque<char>,
    /// How many bytes of input the last character given was: its UTF-8 length, or 1 for
    /// a byte of a malformed sequence (`pending`), for `-n` and `-N` in a locale of a
    /// byte a character.
    last_width: usize,
    /// Whether control bytes should have terminal meanings instead of being data.
    input_is_terminal: bool,
    /// Whether the input is a file on a disk, read a block at a time, what was read ahead
    /// of the line given back when the read ends (`Drop`).
    reads_ahead: bool,
}

/// How much of a file on a disk `read` takes at a time, as Bash's does.
const READ_AHEAD: usize = 4096;

/// Events that can occur when reading input.
enum InputEvent {
    /// A regular character was read.
    Char(char),
    /// End of file was reached.
    Eof,
    /// The read operation timed out.
    Timeout,
    /// Ctrl+C was pressed.
    CtrlC,
    /// Ctrl+D was pressed.
    CtrlD,
}

/// A key understood by the small Readline-compatible editor used by `read -e`.
enum EditingKey {
    Char(char),
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Tab,
    PreviousHistory,
    NextHistory,
    KillBefore,
    KillAfter,
    KillWordBefore,
    CtrlD,
    Timeout,
    Interrupt,
    Ignore,
}

impl InputReader {
    /// Creates a new input reader, which waits for input until `deadline` if there is one.
    fn new(input: cash_core::openfiles::OpenFile, deadline: Option<Instant>) -> Self {
        // A file on a disk is read a block at a time and what was read past the line given
        // back, as Bash's `read` does with `lseek`: a byte at a time it cost a system call a
        // byte, `while read` over a file twice Bash's time. A pipe or a console is still
        // read a byte at a time, which is all `read` may take of what others read next. A
        // file on a disk is no console, which is then not asked.
        let reads_ahead = input.is_disk_file();
        let input_is_terminal = !reads_ahead && input.is_terminal();
        let capacity = if reads_ahead { READ_AHEAD } else { 1 };
        Self {
            input: std::io::BufReader::with_capacity(capacity, PolledInput { input, deadline }),
            console: None,
            pending: VecDeque::new(),
            last_width: 1,
            input_is_terminal,
            reads_ahead,
        }
    }

    /// Reads the console's keys from here on rather than the lines it collects, if the
    /// input is a console. See [`cash_win32::conin::Terminal`].
    fn read_console_keys(&mut self, collects_lines: bool, shows_keys: bool) {
        self.console = self
            .input
            .get_ref()
            .input
            .console(collects_lines, shows_keys);
    }

    /// Checks if input is immediately available (for `-t 0`). Returns `false` if an error
    /// occurs while checking for available input.
    fn check_input_available(&self) -> bool {
        cash_core::sys::poll::poll_for_input(&self.input.get_ref().input, Duration::ZERO)
            .unwrap_or(false)
    }

    /// Reads the next input event, handling timeout and control characters.
    fn read_event(&mut self) -> Result<InputEvent, cash_core::Error> {
        let ch = loop {
            if let Some(console) = &mut self.console {
                match console.next(self.input.get_ref().deadline)? {
                    Some(ch) => {
                        self.last_width = ch.len_utf8();
                        break ch;
                    }
                    None => return Ok(InputEvent::Timeout),
                }
            }

            if let Some(ch) = self.pending.pop_front() {
                self.last_width = 1;
                break ch;
            }

            match self.input.read_char_raw() {
                Ok(Some(ch)) => {
                    self.last_width = ch.len_utf8();
                    break ch;
                }
                Ok(None) => return Ok(InputEvent::Eof),
                Err(e) => {
                    // Hand back the bytes it consumed, one at a time; the byte that broke
                    // the sequence was left unconsumed, for the next call to re-read.
                    //
                    // TODO(utf-8): `line` is a `String`, so an invalid byte can't
                    // round-trip; bash preserves it verbatim, we re-encode it.
                    if e.as_bytes().is_empty() {
                        if e.as_io_error().kind() == std::io::ErrorKind::TimedOut {
                            return Ok(InputEvent::Timeout);
                        }
                        return Err(e.into_io_error().into());
                    }
                    self.pending
                        .extend(e.as_bytes().iter().copied().map(char::from));
                }
            }
        };

        // Map control characters to events.
        Ok(match ch {
            CTRL_C if self.input_is_terminal => InputEvent::CtrlC,
            CTRL_D if self.input_is_terminal => InputEvent::CtrlD,
            _ => InputEvent::Char(ch),
        })
    }

    /// Decode native Windows console key events. Crossterm enables this code to see
    /// navigation keys before the console's cooked input layer consumes them.
    #[expect(
        clippy::needless_pass_by_ref_mut,
        reason = "the Unix implementation consumes buffered bytes through the same API"
    )]
    fn read_editing_key(&mut self) -> Result<EditingKey, cash_core::Error> {
        use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

        loop {
            let event_available = if let Some(deadline) = self.input.get_ref().deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                !remaining.is_zero() && crossterm::event::poll(remaining)?
            } else {
                true
            };
            if !event_available {
                return Ok(EditingKey::Timeout);
            }

            let event = crossterm::event::read()?;
            let Event::Key(event) = event else {
                continue;
            };
            if !matches!(event.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                continue;
            }

            return Ok(match (event.modifiers, event.code) {
                (modifiers, KeyCode::Char('c')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::Interrupt
                }
                (modifiers, KeyCode::Char('d')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::CtrlD
                }
                (modifiers, KeyCode::Char('a')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::Home
                }
                (modifiers, KeyCode::Char('e')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::End
                }
                (modifiers, KeyCode::Char('k')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::KillAfter
                }
                (modifiers, KeyCode::Char('u')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::KillBefore
                }
                (modifiers, KeyCode::Char('w')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::KillWordBefore
                }
                (modifiers, KeyCode::Char('p')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::PreviousHistory
                }
                (modifiers, KeyCode::Char('n')) if modifiers.contains(KeyModifiers::CONTROL) => {
                    EditingKey::NextHistory
                }
                (_, KeyCode::Enter) => EditingKey::Enter,
                (_, KeyCode::Backspace) => EditingKey::Backspace,
                (_, KeyCode::Delete) => EditingKey::Delete,
                (_, KeyCode::Left) => EditingKey::Left,
                (_, KeyCode::Right) => EditingKey::Right,
                (_, KeyCode::Home) => EditingKey::Home,
                (_, KeyCode::End) => EditingKey::End,
                (_, KeyCode::Tab) => EditingKey::Tab,
                (_, KeyCode::Up) => EditingKey::PreviousHistory,
                (_, KeyCode::Down) => EditingKey::NextHistory,
                (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char(ch)) => {
                    EditingKey::Char(ch)
                }
                _ => EditingKey::Ignore,
            });
        }
    }
}

impl Drop for InputReader {
    /// Gives back what was read ahead of the line in a file on a disk, the bytes of a
    /// broken sequence still owed among them, so that whatever reads next goes on from
    /// the end of the line: `{ read -r a; cat; } < file`.
    fn drop(&mut self) {
        let ahead = self.input.buffer().len() + self.pending.len();
        if self.reads_ahead && ahead > 0 {
            let _ = self.input.get_ref().input.move_back(ahead);
        }
    }
}

/// Reads the input file, enforcing the deadline on every read.
///
/// Wrapped in a `BufReader`, which gives us the pushback a byte that turns out not to
/// belong to the current UTF-8 sequence needs. Of a pipe or a console it holds one byte,
/// the guarantee that `read` never consumes more of the descriptor than it asked for --
/// whatever runs next may want the rest; of a file on a disk a block, given back
/// ([`InputReader`]'s `Drop`).
struct PolledInput {
    /// The input source.
    input: cash_core::openfiles::OpenFile,
    /// Optional deadline for timeout.
    deadline: Option<Instant>,
}

impl Read for PolledInput {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(deadline) = self.deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || !cash_core::sys::poll::poll_for_input(&self.input, remaining)?
            {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
        }
        self.input.read(buf)
    }
}

/// Configuration for line reading behavior.
struct LineReaderConfig {
    /// Character that terminates input (None for -N mode).
    delimiter: Option<char>,
    /// Maximum characters to read (for -n or -N).
    char_limit: Option<usize>,
    /// Whether the limit counts bytes, as Bash's does in a locale of a byte a character
    /// (`LC_ALL=C`): Claude Code's Bash tool sends each command as its length in bytes and
    /// reads it with `LC_ALL=C read -r -N`, so counted in characters a command with an
    /// `é` in it read on into what came next. A character the limit falls inside is read
    /// whole, as a `String` cannot hold half of one; Bash would leave its other bytes.
    counts_bytes: bool,
    /// Whether to process backslash escapes (false for -r mode).
    process_escapes: bool,
}

/// Reads a complete line of input using the given reader and configuration, going on
/// from `progress`.
///
/// Returns the read's result (a line, EOF or a timeout), or that Ctrl-C interrupted it,
/// with what it had read left in `progress`.
///
/// Note on character counting for `-n` limit:
/// Bash counts OUTPUT characters (after escape processing) toward the limit.
/// For example, with `-n 3` and input `a\bc` (4 bytes):
/// - Bash processes: 'a' (output 1), '\b' → 'b' (output 2), 'c' (output 3) → "abc"
/// - The backslash is consumed but doesn't count toward the limit
fn read_line_with_reader(
    reader: &mut InputReader,
    config: &LineReaderConfig,
    progress: &mut Progress,
) -> Result<Attempt, cash_core::Error> {
    let Progress {
        line,
        output_chars,
        pending_backslash,
        ..
    } = progress;
    let if_any = |line: String| (!line.is_empty()).then_some(line);

    loop {
        let event = reader.read_event()?;

        match event {
            InputEvent::Eof => {
                // Bash discards pending backslash on EOF.
                let line = std::mem::take(line);
                return Ok(Attempt::Done(ReadResult::Eof(if_any(line))));
            }

            InputEvent::Timeout => {
                // Include pending backslash on timeout (different from EOF).
                if *pending_backslash {
                    line.push(BACKSLASH);
                }
                let line = std::mem::take(line);
                return Ok(Attempt::Done(ReadResult::TimedOut(if_any(line))));
            }

            InputEvent::CtrlC => {
                return Ok(Attempt::Interrupted);
            }

            InputEvent::CtrlD => {
                // At line start = EOF, mid-input = flush current input.
                // Bash discards pending backslash here too.
                return Ok(Attempt::Done(if line.is_empty() && !*pending_backslash {
                    ReadResult::Eof(None)
                } else {
                    ReadResult::Line(std::mem::take(line))
                }));
            }

            InputEvent::Char(ch) => {
                // Handle backslash escape processing (when enabled).
                if config.process_escapes {
                    if *pending_backslash {
                        *pending_backslash = false;

                        // Bash removes backslash-newline and backslash-NUL pairs.
                        // Other escaped delimiters are retained as literal data.
                        if ch == DEFAULT_DELIMITER || ch == NUL_DELIMITER {
                            continue;
                        }

                        // For other chars, add char literally (backslash consumed), marked
                        // as escaped for the splitting by IFS.
                        line.push(ESCAPED);
                        line.push(ch);
                        *output_chars += if config.counts_bytes {
                            reader.last_width
                        } else {
                            1
                        };

                        // Check character limit (based on output length).
                        if let Some(limit) = config.char_limit
                            && *output_chars >= limit
                        {
                            return Ok(Attempt::Done(ReadResult::Line(std::mem::take(line))));
                        }
                        continue;
                    }

                    if ch == BACKSLASH {
                        *pending_backslash = true;
                        continue;
                    }
                }

                // Check for delimiter.
                if let Some(delim) = config.delimiter
                    && ch == delim
                {
                    // cash (D20): a CRLF terminator loses its `\r` as well, so
                    // `while read -r l` over a CRLF file yields the same values it
                    // would on Linux. Only when the delimiter is the default newline —
                    // an explicit `-d` means the caller has its own framing, and a lone
                    // `\r` with no `\n` is data, not a terminator.
                    if delim == DEFAULT_DELIMITER
                        && let Some(stripped) = line.strip_suffix('\r')
                    {
                        let stripped_len = stripped.len();
                        line.truncate(stripped_len);
                    }

                    return Ok(Attempt::Done(ReadResult::Line(std::mem::take(line))));
                }

                // Bash discards NUL unless it is the requested delimiter. Other
                // control bytes from redirected input are ordinary data.
                if ch == NUL_DELIMITER && config.delimiter != Some(NUL_DELIMITER) {
                    continue;
                }

                if ch == ESCAPED {
                    line.push(ESCAPED);
                }
                line.push(ch);
                *output_chars += if config.counts_bytes {
                    reader.last_width
                } else {
                    1
                };

                // Check character limit (based on output length).
                if let Some(limit) = config.char_limit
                    && *output_chars >= limit
                {
                    return Ok(Attempt::Done(ReadResult::Line(std::mem::take(line))));
                }
            }
        }
    }
}

/// Read a line with the editing behavior users expect from `read -e`.
///
/// This intentionally implements the portable, high-value part of Readline rather
/// than importing the interactive shell editor into the builtin layer. Unix uses ANSI
/// key sequences; Windows uses native console events through crossterm.
///
/// Ctrl-C interrupts it, leaving the line as it stood in `progress`. Called again, it
/// shows that line and goes on editing it, as Readline does once a trap on `INT` has run.
#[expect(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "the exhaustive key dispatch is clearer when kept in one editor loop, which \
              needs the reader, its configuration and the completion shell together"
)]
fn read_line_with_editor<SE: cash_core::ShellExtensions>(
    reader: &mut InputReader,
    config: &LineReaderConfig,
    prompt: &str,
    initial_text: &str,
    silent: bool,
    output: &mut impl Write,
    history: &[String],
    completion_shell: Option<&mut cash_core::Shell<SE>>,
    progress: &mut Progress,
) -> Result<Attempt, cash_core::Error> {
    let _editor_mode = EditorModeGuard::new()?;
    let mut committed = std::mem::take(&mut progress.line);
    let interrupted = progress.editing.take();
    let mut line: Vec<char> = interrupted
        .as_deref()
        .unwrap_or(initial_text)
        .chars()
        .collect();
    let mut cursor = line.len();
    let scratch = line.clone();
    let mut history_index = history.len();
    let mut completion_shell = completion_shell;

    if interrupted.is_some() {
        repaint_editor(output, prompt, &line, cursor, silent)?;
    } else {
        write!(output, "{prompt}")?;
        if !silent {
            write!(output, "{}", line.iter().collect::<String>())?;
        }
        output.flush()?;
    }

    loop {
        match reader.read_editing_key()? {
            EditingKey::Timeout => {
                finish_editor_output(output)?;
                committed.push_str(&edited_line(&line, config));
                return Ok(Attempt::Done(ReadResult::TimedOut(
                    (!committed.is_empty()).then_some(committed),
                )));
            }
            EditingKey::Interrupt => {
                if !silent {
                    write!(output, "^C")?;
                }
                finish_editor_output(output)?;
                progress.line = committed;
                progress.editing = Some(line.into_iter().collect());
                return Ok(Attempt::Interrupted);
            }
            EditingKey::Enter => {
                if config.delimiter != Some(DEFAULT_DELIMITER) {
                    line.insert(cursor, DEFAULT_DELIMITER);
                    cursor += 1;
                    repaint_editor(output, prompt, &line, cursor, silent)?;
                    if editor_limit_reached(&committed, &line, config) {
                        committed.push_str(&edited_line(&line, config));
                        finish_editor_output(output)?;
                        return Ok(Attempt::Done(ReadResult::Line(committed)));
                    }
                } else if accept_editor_segment(
                    &mut committed,
                    &mut line,
                    &mut cursor,
                    DEFAULT_DELIMITER,
                    config,
                    prompt,
                    silent,
                    output,
                )? {
                    return Ok(Attempt::Done(ReadResult::Line(committed)));
                }
            }
            EditingKey::CtrlD => {
                if line.is_empty() {
                    finish_editor_output(output)?;
                    return Ok(Attempt::Done(ReadResult::Eof(
                        (!committed.is_empty()).then_some(committed),
                    )));
                }
                if cursor < line.len() {
                    line.remove(cursor);
                    repaint_editor(output, prompt, &line, cursor, silent)?;
                }
            }
            EditingKey::Char(ch) => {
                if config.delimiter == Some(ch) {
                    if accept_editor_segment(
                        &mut committed,
                        &mut line,
                        &mut cursor,
                        ch,
                        config,
                        prompt,
                        silent,
                        output,
                    )? {
                        return Ok(Attempt::Done(ReadResult::Line(committed)));
                    }
                    continue;
                }
                line.insert(cursor, ch);
                cursor += 1;
                repaint_editor(output, prompt, &line, cursor, silent)?;

                if editor_limit_reached(&committed, &line, config) {
                    committed.push_str(&edited_line(&line, config));
                    finish_editor_output(output)?;
                    return Ok(Attempt::Done(ReadResult::Line(committed)));
                }
            }
            EditingKey::Backspace if cursor > 0 => {
                cursor -= 1;
                line.remove(cursor);
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::Delete if cursor < line.len() => {
                line.remove(cursor);
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::Left if cursor > 0 => {
                cursor -= 1;
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::Right if cursor < line.len() => {
                cursor += 1;
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::Home => {
                cursor = 0;
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::End => {
                cursor = line.len();
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::PreviousHistory if !history.is_empty() && history_index > 0 => {
                history_index -= 1;
                line = history[history_index].chars().collect();
                cursor = line.len();
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::NextHistory if history_index < history.len() => {
                history_index += 1;
                line = if history_index == history.len() {
                    scratch.clone()
                } else {
                    history[history_index].chars().collect()
                };
                cursor = line.len();
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::Tab => {
                if let Some(shell) = completion_shell.as_deref_mut() {
                    apply_editor_completion(shell, &mut line, &mut cursor)?;
                    repaint_editor(output, prompt, &line, cursor, silent)?;
                }
            }
            EditingKey::KillBefore if cursor > 0 => {
                line.drain(..cursor);
                cursor = 0;
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::KillAfter if cursor < line.len() => {
                line.truncate(cursor);
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::KillWordBefore if cursor > 0 => {
                let mut start = cursor;
                while start > 0 && line[start - 1].is_whitespace() {
                    start -= 1;
                }
                while start > 0 && !line[start - 1].is_whitespace() {
                    start -= 1;
                }
                line.drain(start..cursor);
                cursor = start;
                repaint_editor(output, prompt, &line, cursor, silent)?;
            }
            EditingKey::Backspace
            | EditingKey::Delete
            | EditingKey::Left
            | EditingKey::Right
            | EditingKey::KillBefore
            | EditingKey::KillAfter
            | EditingKey::KillWordBefore
            | EditingKey::PreviousHistory
            | EditingKey::NextHistory
            | EditingKey::Ignore => {}
        }
    }
}

fn apply_editor_completion(
    shell: &mut cash_core::Shell<impl cash_core::ShellExtensions>,
    line: &mut Vec<char>,
    cursor: &mut usize,
) -> Result<(), cash_core::Error> {
    let input: String = line.iter().collect();
    let cursor_byte = input
        .char_indices()
        .nth(*cursor)
        .map_or(input.len(), |(index, _)| index);
    // A current-thread runtime, a process substitution's among them, has no
    // `block_in_place`: it panicked there (XC-19).
    let completions =
        cash_core::runtime::block_on_from_sync(|| shell.complete(&input, cursor_byte))??;
    if completions.candidates.is_empty() {
        return Ok(());
    }

    let replacement = if completions.candidates.len() == 1 {
        let mut candidate = completions.candidates[0].clone();
        if cursor_byte == input.len()
            && !completions.options.no_trailing_space_at_end_of_line
            && !candidate.ends_with(['/', '\\'])
        {
            candidate.push(' ');
        }
        candidate
    } else {
        common_completion_prefix(&completions.candidates)
    };
    if replacement.is_empty() {
        return Ok(());
    }

    let start_byte = completions.insertion_index;
    let end_byte = start_byte.saturating_add(completions.delete_count);
    if !input.is_char_boundary(start_byte) || !input.is_char_boundary(end_byte) {
        return Ok(());
    }
    let (Some(before_start), Some(before_end)) = (input.get(..start_byte), input.get(..end_byte))
    else {
        return Ok(());
    };
    let start_char = before_start.chars().count();
    let end_char = before_end.chars().count();
    line.splice(start_char..end_char, replacement.chars());
    *cursor = start_char + replacement.chars().count();
    Ok(())
}

fn common_completion_prefix(candidates: &[String]) -> String {
    let Some(first) = candidates.first() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for candidate in &candidates[1..] {
        let common = prefix
            .iter()
            .zip(candidate.chars())
            .take_while(|(left, right)| **left == *right)
            .count();
        prefix.truncate(common);
    }
    prefix.into_iter().collect()
}

/// Process an editor buffer when Readline accepts it. Returns `true` when the
/// delimiter completed the read, or `false` when a trailing backslash escaped
/// that delimiter and another edited line is required.
#[expect(
    clippy::too_many_arguments,
    reason = "keeps editor state and display continuation in one operation"
)]
fn accept_editor_segment(
    committed: &mut String,
    line: &mut Vec<char>,
    cursor: &mut usize,
    delimiter: char,
    config: &LineReaderConfig,
    prompt: &str,
    silent: bool,
    output: &mut impl Write,
) -> Result<bool, cash_core::Error> {
    let trailing_backslashes = line.iter().rev().take_while(|ch| **ch == BACKSLASH).count();
    let delimiter_was_escaped = config.process_escapes && trailing_backslashes % 2 == 1;

    committed.push_str(&edited_line(line, config));
    if delimiter_was_escaped && delimiter != DEFAULT_DELIMITER && delimiter != NUL_DELIMITER {
        committed.push(delimiter);
    }

    finish_editor_output(output)?;
    if !delimiter_was_escaped {
        return Ok(true);
    }

    line.clear();
    *cursor = 0;
    if !silent {
        write!(output, "{prompt}")?;
        output.flush()?;
    }
    Ok(false)
}

fn editor_limit_reached(committed: &str, line: &[char], config: &LineReaderConfig) -> bool {
    config.char_limit.is_some_and(|limit| {
        unmarked(committed).chars().count() + unmarked(&edited_line(line, config)).chars().count()
            >= limit
    })
}

/// The console in raw mode for as long as the editor reads its key events.
struct EditorModeGuard;

impl EditorModeGuard {
    fn new() -> Result<Self, cash_core::Error> {
        crossterm::terminal::enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for EditorModeGuard {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

// Kept as a tiny helper so the editor's conversion rules can be unit tested without
// a terminal. Backslashes quote the following character unless `read -r` was used.
fn edited_line(chars: &[char], config: &LineReaderConfig) -> String {
    if !config.process_escapes {
        return chars
            .iter()
            .flat_map(|&ch| {
                let doubled = (ch == ESCAPED).then_some(ESCAPED);
                doubled.into_iter().chain(std::iter::once(ch))
            })
            .collect();
    }

    let mut result = String::new();
    let mut quoted = false;
    for &ch in chars {
        if quoted {
            if ch != DEFAULT_DELIMITER && ch != NUL_DELIMITER {
                result.push(ESCAPED);
                result.push(ch);
            }
            quoted = false;
        } else if ch == BACKSLASH {
            quoted = true;
        } else {
            if ch == ESCAPED {
                result.push(ESCAPED);
            }
            result.push(ch);
        }
    }
    result
}

/// `text` without the marks [`ESCAPED`] put in it: each mark goes, and the character after
/// it stays.
fn unmarked(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == ESCAPED {
            result.extend(chars.next());
        } else {
            result.push(ch);
        }
    }
    result
}

fn repaint_editor(
    output: &mut impl Write,
    prompt: &str,
    line: &[char],
    cursor: usize,
    silent: bool,
) -> Result<(), cash_core::Error> {
    if silent {
        return Ok(());
    }

    write!(
        output,
        "\r\x1b[2K{prompt}{}",
        line.iter().collect::<String>()
    )?;
    let chars_after_cursor = line.len().saturating_sub(cursor);
    if chars_after_cursor > 0 {
        write!(output, "\x1b[{chars_after_cursor}D")?;
    }
    output.flush()?;
    Ok(())
}

fn finish_editor_output(output: &mut impl Write) -> Result<(), cash_core::Error> {
    write!(output, "\r\n")?;
    output.flush()?;
    Ok(())
}

impl ReadCommand {
    /// Reads a line of input, optionally with a timeout.
    ///
    /// Handles backslash escape processing:
    /// - Without `-r`: backslash-newline is line continuation, other backslashes escape the next
    ///   char
    /// - With `-r`: backslash is treated as a literal character
    ///
    /// Ctrl-C interrupts it, and a second call with the same `progress` goes on with the
    /// read, for the time that is left of `timeout`.
    fn read_line<SE: cash_core::ShellExtensions>(
        &self,
        input_file: cash_core::openfiles::OpenFile,
        mut stderr_file: impl std::io::Write,
        mut timeout: Option<Duration>,
        progress: &mut Progress,
        history: &[String],
        shell: &mut cash_core::Shell<SE>,
    ) -> Result<Attempt, cash_core::Error> {
        let input_file_is_terminal = input_file.is_terminal();
        let input_file_is_file = matches!(&input_file, cash_core::openfiles::OpenFile::File(_));

        // Like Bash, a positive timeout has no effect on regular files. Keep
        // explicit `-t 0`, which is a readiness query even for a file. A console is not
        // a regular file, however it was opened.
        if input_file_is_file && !input_file_is_terminal && timeout != Some(Duration::ZERO) {
            timeout = None;
        }

        // Determine delimiter based on options.
        let delimiter = if self.ignores_delimiter() {
            None
        } else if let Some(delimiter_str) = &self.delimiter {
            if delimiter_str.is_empty() {
                Some(NUL_DELIMITER)
            } else {
                delimiter_str.chars().next()
            }
        } else {
            Some(DEFAULT_DELIMITER)
        };

        let char_limit = self.character_limit();

        // Create the input reader.
        let deadline = timeout.map(|timeout| progress.started + timeout);
        let mut reader = InputReader::new(input_file, deadline);

        // Handle -t 0 special case: just check if input is available without reading.
        if timeout == Some(Duration::ZERO) {
            return Ok(Attempt::Done(if reader.check_input_available() {
                ReadResult::InputReady
            } else {
                ReadResult::InputNotReady
            }));
        }

        // Bash treats both `read -n 0` and `read -N 0` as successful empty
        // reads and does not consume input or display a prompt.
        if char_limit == Some(0) {
            return Ok(Attempt::Done(ReadResult::Line(String::new())));
        }

        // Configure and perform the read.
        let config = LineReaderConfig {
            delimiter,
            char_limit,
            counts_bytes: !crate::locale::charset_is_utf8(shell),
            process_escapes: !self.raw_mode,
        };

        // The prompt, which is shown only if input is from a terminal (per bash
        // behavior). It is shown once the keys are this read's to take: what is typed at
        // the sight of it, Ctrl-C included, then reaches the read.
        let prompt = self
            .prompt
            .as_deref()
            .filter(|_| input_file_is_terminal)
            .unwrap_or_default();

        if input_file_is_terminal && self.editing_requested() {
            return read_line_with_editor(
                &mut reader,
                &config,
                prompt,
                self.initial_text.as_deref().unwrap_or_default(),
                self.silent,
                &mut stderr_file,
                history,
                self.use_readline_with_bash_completion.then_some(shell),
                progress,
            );
        }

        // Bash has the terminal hand over characters as they are typed for `-n`, `-N` and
        // a delimiter other than newline, and lines otherwise. At a console this does
        // either, reading its keys: see `conin::Terminal`. That serves a console opened by
        // name as well, as `< /dev/tty` opens it, whose line would arrive as bytes in the
        // console's code page, none at all from an older console host for a character
        // outside ASCII. The keys are UTF-16 whatever the handle.
        let as_typed = char_limit.is_some() || delimiter != Some(DEFAULT_DELIMITER);
        if input_file_is_terminal {
            reader.read_console_keys(!as_typed, !self.silent);
        }

        // Display the prompt on stderr, once: not again when the read goes on after a trap.
        if !prompt.is_empty() && !std::mem::replace(&mut progress.prompted, true) {
            write!(stderr_file, "{prompt}")?;
            stderr_file.flush()?;
        }

        read_line_with_reader(&mut reader, &config, progress)
    }

    /// Validates the timeout value and returns an error result if invalid.
    ///
    /// Returns `Ok(Some(result))` if the timeout is invalid (caller should return early),
    /// `Ok(None)` if the timeout is valid or not specified.
    ///
    /// TODO(read): Bash uses $TMOUT as a default timeout for `read` when -t is not specified.
    fn validate_timeout(
        &self,
        context: &cash_core::ExecutionContext<'_, impl cash_core::ShellExtensions>,
    ) -> Result<Option<cash_core::ExecutionResult>, cash_core::Error> {
        if let Some(text) = &self.timeout_in_seconds
            && bash_timeout(text).is_none()
        {
            writeln!(
                context.error_stream(),
                "{}: {text}: invalid timeout specification",
                context.command_name
            )?;
            return Ok(Some(cash_core::ExecutionResult::general_error()));
        }
        Ok(None)
    }

    /// The `-t` timeout, in seconds, once [`Self::validate_timeout`] let it pass.
    fn timeout_seconds(&self) -> Option<f64> {
        self.timeout_in_seconds.as_deref().and_then(bash_timeout)
    }

    const fn editing_requested(&self) -> bool {
        self.use_readline || self.use_readline_with_bash_completion
    }

    fn character_limit(&self) -> Option<usize> {
        if self.ordered_char_limit.is_some() {
            self.ordered_char_limit
        } else {
            self.return_after_n_chars_no_delimiter
                .last()
                .and_then(|text| count(text))
                .or_else(|| {
                    self.return_after_n_chars
                        .last()
                        .and_then(|text| count(text))
                })
        }
    }

    const fn ignores_delimiter(&self) -> bool {
        self.saw_capital_n || !self.return_after_n_chars_no_delimiter.is_empty()
    }
}

/// Return the final value for an option together with Clap's command-line index.
/// Comparing these indices preserves Bash's sequential `-n`/`-N` semantics.
/// Values that are no count are left out; [`first_invalid_count`] finds them.
fn last_indexed_value(matches: &clap::ArgMatches, id: &str) -> Option<(usize, usize)> {
    matches
        .indices_of(id)?
        .zip(matches.get_many::<String>(id)?)
        .filter_map(|(index, value)| Some((index, count(value)?)))
        .max_by_key(|(index, _)| *index)
}

/// A `-n` or `-N` value as a count: digits, blanks around them allowed.
fn count(text: &str) -> Option<usize> {
    text.trim().parse::<usize>().ok()
}

/// The first `-n` or `-N` value, in command-line order, that is no count.
fn first_invalid_count(matches: &clap::ArgMatches) -> Option<String> {
    ["return_after_n_chars", "return_after_n_chars_no_delimiter"]
        .into_iter()
        .filter_map(|id| Some(matches.indices_of(id)?.zip(matches.get_many::<String>(id)?)))
        .flatten()
        .filter(|(_, value)| count(value).is_none())
        .min_by_key(|(index, _)| *index)
        .map(|(_, value)| value.clone())
}

/// Splits a line by IFS (Internal Field Separator) according to shell rules.
///
/// Shell IFS splitting has special rules:
/// - Whitespace IFS chars (space, tab, newline) are "IFS whitespace"
/// - Leading/trailing IFS whitespace is trimmed from the input
/// - Consecutive IFS whitespace chars act as a single delimiter
/// - Non-whitespace IFS chars each act as individual delimiters
/// - Trailing non-whitespace delimiter does NOT create an empty final field
///
/// # Arguments
/// * `ifs` - The IFS string (typically " \t\n")
/// * `line` - The input line to split
/// * `max_fields` - Optional limit on number of fields (for `read var1 var2`)
fn split_line_by_ifs(ifs: &str, line: &str, max_fields: Option<usize>) -> VecDeque<String> {
    // Each character, and whether a backslash escaped it ([`ESCAPED`]): an escaped one is
    // never a delimiter.
    let mut marked = Vec::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch == ESCAPED {
            marked.extend(chars.next().map(|escaped| (escaped, true)));
        } else {
            marked.push((ch, false));
        }
    }
    let splitter = IfsSplitter { ifs };
    let max_fields = max_fields.unwrap_or(usize::MAX);
    let mut rest = splitter.skip_white(&marked);
    let mut fields = VecDeque::new();
    while !rest.is_empty() {
        let (word, after) = splitter.word(rest);
        // The last variable takes the rest of the line, as Bash's `read` gives it: the
        // word alone when it is the only one left, the delimiter after it dropped (IFS=:
        // `foo:bar:` gives `bar`), else the rest less its trailing IFS whitespace (`x:y:z:`
        // keeps `y:z:`).
        if fields.len() + 1 == max_fields && !after.is_empty() {
            let end = rest
                .iter()
                .rposition(|&item| !splitter.is_white(item))
                .map_or(0, |last| last + 1);
            fields.push_back(rest.iter().take(end).map(|&(ch, _)| ch).collect());
            break;
        }
        fields.push_back(word);
        rest = after;
    }
    fields
}

/// Splitting by IFS as Bash's `read` does it: a delimiter is IFS whitespace, at most one
/// other IFS character, and IFS whitespace again. `IFS=": "` read `a :b` as `a`, `:b`:
/// the blank and the colon were two delimiters.
struct IfsSplitter<'a> {
    ifs: &'a str,
}

impl IfsSplitter<'_> {
    /// Whether the character ends a field: in IFS, and not escaped.
    fn is_delimiter(&self, (ch, escaped): (char, bool)) -> bool {
        !escaped && self.ifs.contains(ch)
    }

    /// Whether the character is IFS whitespace: a delimiter that is white space, which
    /// Bash 5.3 takes as any `isspace` character, `\r`, `\f` and `\v` too.
    fn is_white(&self, item: (char, bool)) -> bool {
        self.is_delimiter(item) && matches!(item.0, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
    }

    /// `text` from its first character that is no IFS whitespace.
    fn skip_white<'t>(&self, text: &'t [(char, bool)]) -> &'t [(char, bool)] {
        let start = text
            .iter()
            .position(|&item| !self.is_white(item))
            .unwrap_or(text.len());
        text.get(start..).unwrap_or_default()
    }

    /// The word `text` starts with, and what follows the delimiter that ends it.
    fn word<'t>(&self, text: &'t [(char, bool)]) -> (String, &'t [(char, bool)]) {
        let end = text
            .iter()
            .position(|&item| self.is_delimiter(item))
            .unwrap_or(text.len());
        let word = text.iter().take(end).map(|&(ch, _)| ch).collect();
        let mut after = self.skip_white(text.get(end..).unwrap_or_default());
        if let Some((&first, behind)) = after.split_first()
            && self.is_delimiter(first)
            && !self.is_white(first)
        {
            after = self.skip_white(behind);
        }
        (word, after)
    }
}

#[cfg(test)]
mod tests {
    use itertools::assert_equal;

    use super::*;

    // ==================== UTF-8 decoding tests ====================

    #[test]
    fn test_edited_line_applies_read_backslash_rules() {
        let escaped: Vec<char> = r"one\ two\\three".chars().collect();
        let cooked = LineReaderConfig {
            delimiter: Some(DEFAULT_DELIMITER),
            char_limit: None,
            counts_bytes: false,
            process_escapes: true,
        };
        let raw = LineReaderConfig {
            delimiter: Some(DEFAULT_DELIMITER),
            char_limit: None,
            counts_bytes: false,
            process_escapes: false,
        };

        assert_eq!(unmarked(&edited_line(&escaped, &cooked)), r"one two\three");
        assert_eq!(edited_line(&escaped, &cooked), "one\u{1} two\u{1}\\three");
        assert_eq!(edited_line(&escaped, &raw), r"one\ two\\three");
    }

    #[test]
    fn test_common_completion_prefix_handles_unicode_and_empty_inputs() {
        assert_eq!(
            common_completion_prefix(&["alpha".into(), "alpine".into(), "alps".into()]),
            "alp"
        );
        assert_eq!(
            common_completion_prefix(&["café".into(), "caféine".into()]),
            "café"
        );
        assert_eq!(common_completion_prefix(&[]), "");
    }

    // ==================== split_line_by_ifs tests ====================

    #[test]
    fn test_split_line_by_ifs_basic() {
        let result = split_line_by_ifs(",", "a,b,c", None);
        assert_equal(result, VecDeque::from(vec!["a", "b", "c"]));
    }

    #[test]
    fn test_split_line_by_ifs_leading_or_trailing_space() {
        let result = split_line_by_ifs(" ", "  a b c ", None);
        assert_equal(result, VecDeque::from(vec!["a", "b", "c"]));
    }

    #[test]
    fn test_split_line_by_ifs_extra_interior_space() {
        let result = split_line_by_ifs(" ", "a  b c", None);
        assert_equal(result, VecDeque::from(vec!["a", "b", "c"]));
    }

    #[test]
    fn test_split_line_by_ifs_leading_non_space_delimiter() {
        let result = split_line_by_ifs(",", ",a,b,c", None);
        assert_equal(result, VecDeque::from(vec!["", "a", "b", "c"]));
    }

    #[test]
    fn test_split_line_by_ifs_trailing_non_space_delimiter() {
        // Bash does NOT include empty trailing field when input ends with non-ws delimiter.
        let result = split_line_by_ifs(",", "a,b,c,", None);
        assert_equal(result, VecDeque::from(vec!["a", "b", "c"]));
    }

    #[test]
    fn test_split_line_by_ifs_max_fields() {
        // With max_fields=2, remainder goes into second field.
        let result = split_line_by_ifs(" ", "a b c d", Some(2));
        assert_equal(result, VecDeque::from(vec!["a", "b c d"]));
    }

    #[test]
    fn test_split_line_by_ifs_max_fields_with_non_ws_delimiter() {
        // With max_fields and non-whitespace delimiter.
        let result = split_line_by_ifs(",", "a,b,c,d", Some(2));
        assert_equal(result, VecDeque::from(vec!["a", "b,c,d"]));
    }

    #[test]
    fn test_split_line_by_ifs_consecutive_delimiters_at_boundary() {
        // Consecutive non-whitespace delimiters at field boundary should be preserved.
        // e.g., "x::y" with IFS=":" and 2 vars gives ["x", ":y"]
        let result = split_line_by_ifs(":", "x::y", Some(2));
        assert_equal(result, VecDeque::from(vec!["x", ":y"]));

        // Triple delimiter at boundary.
        let result = split_line_by_ifs(":", "x:::y", Some(2));
        assert_equal(result, VecDeque::from(vec!["x", "::y"]));

        // Delimiter in middle of remainder is also preserved.
        let result = split_line_by_ifs(":", "x:y:z:w", Some(2));
        assert_equal(result, VecDeque::from(vec!["x", "y:z:w"]));
    }

    #[test]
    fn test_split_line_by_ifs_last_variable_drops_a_lone_trailing_delimiter() {
        // Observed with Bash 5.3: one word left over loses the delimiter that ended it;
        // more than one keeps the rest verbatim.
        for (line, max, expected) in [
            ("foo:bar:", 2, vec!["foo", "bar"]),
            ("x:y:z:", 2, vec!["x", "y:z:"]),
            ("x:y::", 2, vec!["x", "y::"]),
            ("x::", 2, vec!["x", ""]),
            ("x:", 1, vec!["x"]),
            ("x::", 1, vec!["x::"]),
        ] {
            let result = split_line_by_ifs(":", line, Some(max));
            assert_equal(result, VecDeque::from(expected));
        }
        let result = split_line_by_ifs(": ", "x:y: ", Some(2));
        assert_equal(result, VecDeque::from(vec!["x", "y"]));
    }

    #[test]
    fn test_split_line_by_ifs_whitespace_around_a_delimiter_is_part_of_it() {
        // As Bash's read: `IFS=": " read x y` of `a :b` is `a` and `b`; it was `:b`, 832
        // of Bash's 6856 generated IFS cases.
        for (line, expected) in [
            ("a :b", vec!["a", "b"]),
            ("a ::", vec!["a", ""]),
            ("a : b : ", vec!["a", "b"]),
        ] {
            assert_equal(
                split_line_by_ifs(": ", line, Some(2)),
                VecDeque::from(expected),
            );
        }
        // A character a backslash escaped is no delimiter, nor trailing whitespace.
        assert_equal(
            split_line_by_ifs(" ", "a\u{1} b c", Some(2)),
            VecDeque::from(vec!["a b", "c"]),
        );
        assert_equal(
            split_line_by_ifs(" ", " a  b\u{1} ", Some(2)),
            VecDeque::from(vec!["a", "b "]),
        );
        // Bash 5.3's IFS whitespace is every `isspace` character in IFS (its read9.sub).
        assert_equal(
            split_line_by_ifs("\t\r\x0c\x0b", "  line\tb \t\r\x0c\x0b", Some(2)),
            VecDeque::from(vec!["  line", "b "]),
        );
    }

    #[test]
    fn test_split_line_by_ifs_mixed_delimiters() {
        // Mixed whitespace and non-whitespace in IFS.
        let result = split_line_by_ifs(": ", "a:b  c:d", None);
        assert_equal(result, VecDeque::from(vec!["a", "b", "c", "d"]));
    }

    #[test]
    fn test_split_line_by_ifs_empty_input() {
        let result = split_line_by_ifs(" ", "", None);
        assert_equal(result, VecDeque::<String>::new());
    }

    #[test]
    fn test_split_line_by_ifs_whitespace_only() {
        let result = split_line_by_ifs(" ", "   ", None);
        assert_equal(result, VecDeque::<String>::new());
    }

    #[test]
    fn test_split_line_by_ifs_consecutive_non_ws_delimiters() {
        // Consecutive non-whitespace delimiters create empty fields.
        let result = split_line_by_ifs(",", "a,,b", None);
        assert_equal(result, VecDeque::from(vec!["a", "", "b"]));
    }

    // ==================== build_array_fields tests ====================

    #[test]
    fn test_build_array_fields_basic() {
        let result = build_array_fields(Some("a b c"), " ", false);
        assert_eq!(
            result,
            vec![
                (None, "a".to_string()),
                (None, "b".to_string()),
                (None, "c".to_string())
            ]
        );
    }

    #[test]
    fn test_build_array_fields_skip_splitting() {
        // With -N option, entire input goes as single element.
        let result = build_array_fields(Some("a b c"), " ", true);
        assert_eq!(result, vec![(None, "a b c".to_string())]);
    }

    #[test]
    fn test_build_array_fields_none_input() {
        let result = build_array_fields(None, " ", false);
        assert!(result.is_empty(), "{result:?}");
    }

    // ==================== build_variable_fields tests ====================

    #[test]
    fn test_build_variable_fields_basic() {
        let result = build_variable_fields(Some("a b c"), " ", false, 3);
        assert_equal(result, VecDeque::from(vec!["a", "b", "c"]));
    }

    #[test]
    fn test_build_variable_fields_fewer_vars_than_fields() {
        // Last variable gets remainder.
        let result = build_variable_fields(Some("a b c d"), " ", false, 2);
        assert_equal(result, VecDeque::from(vec!["a", "b c d"]));
    }

    #[test]
    fn test_build_variable_fields_skip_splitting() {
        // With -N option, entire input goes to first variable.
        let result = build_variable_fields(Some("a b c"), " ", true, 3);
        assert_equal(result, VecDeque::from(vec!["a b c"]));
    }

    #[test]
    fn test_build_variable_fields_none_input() {
        let result = build_variable_fields(None, " ", false, 3);
        assert!(result.is_empty());
    }
}
