//! Execution support for shell.

use std::io::{Read, Write as _};
use std::path::Path;

use super::parsing::Prefix;
use crate::{
    ExecutionControlFlow, ExecutionParameters, ExecutionResult, ProcessGroupPolicy, SourceInfo,
    arithmetic::Evaluatable as _, callstack, error, interp::Execute as _, openfiles,
    trace_categories, traps::TrapSignal,
};

impl<SE: crate::extensions::ShellExtensions> crate::Shell<SE> {
    /// Returns the default execution parameters for this shell.
    pub fn default_exec_params(&self) -> ExecutionParameters {
        let mut params = ExecutionParameters::default();

        params.process_group_policy = if self.options.enable_job_control {
            ProcessGroupPolicy::NewProcessGroup
        } else {
            ProcessGroupPolicy::SameProcessGroup
        };

        params
    }

    pub(super) async fn source_if_exists(
        &mut self,
        path: impl AsRef<Path>,
        params: &ExecutionParameters,
    ) -> Result<bool, error::Error> {
        let path = path.as_ref();
        if path.exists() {
            // cash: `$0` stays the shell's name while a startup file runs, as Git Bash
            // 5.3.15 keeps it for `~/.bashrc`, `~/.bash_profile` and `$BASH_ENV` alike
            // (checked 2026-09-29). It named the file, from a reading of Bash 5.2's notes
            // that bash does not bear out, and `coolfetch` in `~/.bashrc` then called the
            // shell `.bashrc`. The file is named as cash spells paths (D3): joined onto
            // the home directory it was `C:/Users/me\.bashrc` in `BASH_SOURCE` and in error
            // messages; `/c/Users/me/.bashrc` under `unixpaths` (D82), as in Git Bash.
            let path = std::path::PathBuf::from(self.shown_path(path));
            self.source_script(&path, std::iter::empty::<String>(), params)
                .await?;
            Ok(true)
        } else {
            tracing::debug!("skipping non-existent file: {}", path.display());
            Ok(false)
        }
    }

    /// Source the given file as a shell script, returning the execution result.
    ///
    /// # Arguments
    ///
    /// * `path` - The path to the file to source.
    /// * `args` - The arguments to pass to the script as positional parameters.
    /// * `params` - Execution parameters.
    pub async fn source_script<S: Into<String>, P: AsRef<Path>, I: Iterator<Item = S>>(
        &mut self,
        path: P,
        args: I,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        self.parse_and_execute_script_file(
            path.as_ref(),
            args,
            params,
            callstack::ScriptCallType::Source,
        )
        .await
    }

    /// Parse and execute the given file as a shell script, returning the execution result.
    ///
    /// # Arguments
    ///
    /// * `path` - The path to the file to source.
    /// * `args` - The arguments to pass to the script as positional parameters.
    /// * `params` - Execution parameters.
    /// * `call_type` - The type of script call being made.
    async fn parse_and_execute_script_file<
        S: Into<String>,
        P: AsRef<Path>,
        I: Iterator<Item = S>,
    >(
        &mut self,
        path: P,
        args: I,
        params: &ExecutionParameters,
        call_type: callstack::ScriptCallType,
    ) -> Result<ExecutionResult, error::Error> {
        let path = path.as_ref();
        tracing::debug!("sourcing: {}", path.display());

        let mut options = std::fs::File::options();
        options.read(true);

        let opened_file: openfiles::OpenFile = self
            .open_file(&options, crate::sys::fs::Access::Read, path, params)
            .map_err(|e| error::ErrorKind::FailedSourcingFile(path.to_owned(), e))?;

        if opened_file.is_dir() {
            return Err(error::ErrorKind::FailedSourcingFile(
                path.to_owned(),
                std::io::Error::from(std::io::ErrorKind::IsADirectory),
            )
            .into());
        }

        // Bash 5.3 `bash_source_fullpath`: `BASH_SOURCE` records the file's real path
        // rather than the name it was invoked by, when that path can be resolved.
        let source_path = if self.options().bash_source_full_path {
            std::fs::canonicalize(self.absolute_path(path)).map_or_else(
                |_| path.to_owned(),
                |real| std::path::PathBuf::from(cash_win32::path::render(&real)),
            )
        } else {
            path.to_owned()
        };
        let source_info = crate::SourceInfo::from(source_path);

        let mut contents = Vec::new();
        let mut opened_file = opened_file;
        opened_file
            .read_to_end(&mut contents)
            .map_err(|e| error::ErrorKind::FailedSourcingFile(path.to_owned(), e))?;

        // Bash refuses to run a script that looks binary (Bash 5.3 NEWS 1a): an ELF
        // header, or a NUL in the first line of the first 80 bytes — the first two
        // lines when it starts with `#!`. `source` does not check.
        if matches!(call_type, callstack::ScriptCallType::Run) && looks_binary(&contents) {
            return Err(error::ErrorKind::CannotExecuteBinaryFile(path.to_owned()).into());
        }

        // Like Bash, the shell's input reader discards NUL bytes.
        contents.retain(|&byte| byte != 0);

        let mut result = self
            .source_file(
                std::io::Cursor::new(contents),
                &source_info,
                args,
                params,
                call_type,
            )
            .await?;

        // Handle control flow at script execution boundary. If execution completed
        // with a `return`, we need to clear it since it's already been "used". All
        // other control flow types are preserved.
        if matches!(
            result.next_control_flow,
            ExecutionControlFlow::ReturnFromFunctionOrScript
        ) {
            result.next_control_flow = ExecutionControlFlow::Normal;
        }

        Ok(result)
    }

    /// Source the given file as a shell script, returning the execution result.
    ///
    /// # Arguments
    ///
    /// * `file` - The file to source.
    /// * `source_info` - Information about the source of the script.
    /// * `args` - The arguments to pass to the script as positional parameters.
    /// * `params` - Execution parameters.
    /// * `call_type` - The type of script call being made.
    async fn source_file<F: Read, S: Into<String>, I: Iterator<Item = S>>(
        &mut self,
        file: F,
        source_info: &crate::SourceInfo,
        args: I,
        params: &ExecutionParameters,
        call_type: callstack::ScriptCallType,
    ) -> Result<ExecutionResult, error::Error> {
        use std::io::BufRead;

        let mut reader = std::io::BufReader::new(file);

        // cash (D41): strip a leading UTF-8 BOM before parsing.
        //
        // Windows editors write one, and it is otherwise invisible while breaking the
        // script completely: the shebang is not recognised and the first token carries
        // three phantom bytes, producing `command not found: ﻿echo`.
        let bom_len = match reader.fill_buf() {
            Ok(buffer) if buffer.starts_with(cash_win32::text::BOM) => cash_win32::text::BOM.len(),
            _ => 0,
        };
        if bom_len > 0 {
            reader.consume(bom_len);
        }

        // Read whole, so that a file that does not parse can be run a command at a time
        // ([`Self::run_text`]). CRLF script source parses as if it had LF endings (D7,
        // in `Shell::parse`): `core.autocrlf` is on by default in Git for Windows, so
        // every script in a checked-out repository has them, and `fi\r` is not `fi`.
        let mut text = Vec::new();
        reader.read_to_end(&mut text)?;

        tracing::debug!(target: trace_categories::PARSE, "Parsing sourced file: {}", source_info.source);
        let whole = self.parse(text.as_slice());

        let script_positional_args: Vec<String> = args.map(Into::into).collect();
        let source_was_given_args = matches!(call_type, callstack::ScriptCallType::Source)
            && !script_positional_args.is_empty();

        // `source` outside a function puts the positional parameters on `BASH_ARGV`'s stack
        // the first time, as Bash's reaching for the variable to push the file's name does
        // (`get_bashargcv`): bashdb's backtrace takes the script's arguments from there.
        if matches!(call_type, callstack::ScriptCallType::Source) && !self.call_stack.in_function()
        {
            self.call_stack.init_bash_args(self.positional_args());
        }
        let extdebug = self.options.enable_debugger;
        self.call_stack
            .push_script(call_type, source_info, script_positional_args, extdebug);

        // Without `set -T` a sourced file runs without the DEBUG trap, as in Bash
        // (`source.def`): one it sets itself fires in it and stays after it; otherwise the
        // caller's comes back when it ends. It was hidden whoever set it, so bashdb, which
        // sets its trap again from inside it, stopped stepping in the file it debugs.
        let set_aside_debug = if matches!(call_type, callstack::ScriptCallType::Source)
            && !self.options.shell_functions_inherit_debug_and_return_traps
            && let Some(handler) = self.traps.get_handler(TrapSignal::Debug).cloned()
        {
            self.traps.remove_handlers(TrapSignal::Debug);
            Some(handler)
        } else {
            None
        };

        // A sourced file that does not parse fails `source` with 2, as in Bash, and the
        // script goes on, in POSIX mode too; a script that is run ends.
        let fatal = !matches!(call_type, callstack::ScriptCallType::Source);
        let mut result = self
            .run_text(&text, whole, TextOrigin::Whole, source_info, params, fatal)
            .await
            .map_err(|e| e.located_at(self.error_prefix()));

        if let Some(handler) = set_aside_debug
            && !self.traps.handles(TrapSignal::Debug)
        {
            self.traps.restore_handler(TrapSignal::Debug, handler);
        }

        let return_trap = matches!(call_type, callstack::ScriptCallType::Source) && result.is_ok();
        if !return_trap {
            self.take_status_before_return();
        }

        // The script's `EXIT` trap runs while it is still the script, as in Bash: its
        // positional parameters, `BASH_SOURCE` and `$0`. Run after the frame was gone, the
        // trap saw no `$@`. An `exit` in the trap gives the script its status.
        if matches!(call_type, callstack::ScriptCallType::Run)
            && let Ok(script_result) = result.as_mut()
            && let Ok(Some(status)) = self.on_exit().await
        {
            script_result.exit_code = crate::ExecutionExitCode::from(status);
        }

        let exited_frame = self.call_stack.pop();

        // Jobs that finished while the file was sourced are reported now that it is done
        // (Bash 5.3), when this was the outermost one.
        if matches!(call_type, callstack::ScriptCallType::Source) && self.may_report_jobs_now() {
            let _ = self.check_for_completed_jobs(params).await;
        }

        // Bash restores arguments temporarily supplied to `source` unless the sourced
        // file itself changes them with `set --`/`shift` at top level. In that case the
        // changed values become the caller's positional parameters. A function remains
        // its own argument scope, so sourced changes made inside one are restored.
        if source_was_given_args
            && !self.call_stack.in_function()
            && let Some(frame) = exited_frame
            && frame.positional_args_changed
        {
            self.mark_current_shell_args_set();
            *self.current_shell_args_mut() = frame.args;
        }

        // The `RETURN` trap of a sourced file runs once the file's frame is gone, as in
        // Bash: `LINENO` is the line of the `.`, and `caller` names the frame that ran it.
        if return_trap {
            crate::commands::run_return_trap(self, params).await;
        }

        result
    }

    /// Executes the given string as a shell program, returning the resulting exit status.
    ///
    /// # Arguments
    ///
    /// * `command` - The command to execute.
    /// * `source_info` - Information about the source of the command text.
    /// * `params` - Execution parameters.
    pub async fn run_string<S: Into<String>>(
        &mut self,
        command: S,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let command: String = command.into();
        let whole = self.parse_string(command.as_str());
        self.run_text(
            command.as_bytes(),
            whole,
            TextOrigin::Whole,
            source_info,
            params,
            true,
        )
        .await
    }

    /// Executes the given command, provided to a shell executable on the command
    /// line (i.e., via `-c`).
    ///
    /// It is expected that the shell will not be used for any further execution
    /// after this command; this function will perform any necessary shell exit
    /// handling.
    ///
    /// # Arguments
    ///
    /// * `command` - The command to execute.
    pub async fn run_dash_c_command<S: Into<String>>(
        &mut self,
        command: S,
    ) -> Result<ExecutionResult, error::Error> {
        self.start_command_string_mode();

        // Execute the command string.
        let params = self.default_exec_params();
        let source_info = SourceInfo::from("-c");
        let command: String = command.into();
        let whole = self.parse_string(command.as_str());
        let mut result =
            match self.agent_guard(&command, whole, TextOrigin::Whole, &source_info, &params) {
                Ok(whole) => {
                    self.run_text(
                        command.as_bytes(),
                        whole,
                        TextOrigin::Whole,
                        &source_info,
                        &params,
                        true,
                    )
                    .await?
                }
                Err(refused) => refused,
            };

        self.end_command_string_mode()?;

        // The `EXIT` trap runs; an `exit` in it gives the command string its status, and
        // its errors are let go, as before.
        if let Ok(Some(status)) = self.on_exit().await {
            result.exit_code = crate::ExecutionExitCode::from(status);
        }

        Ok(result)
    }

    /// `agentguard`'s look at `text`, an agent's command, before anything of it runs
    /// ([`crate::agent_guard`]): `whole`, its parse, when it may run; the result to return
    /// when it is refused, said on standard error. With the option off, `whole` as it is.
    ///
    /// A text that ends inside a quote or a command gets Bash's own message, as a
    /// syntax error is reported, and a line saying that it may have arrived cut off and
    /// that nothing ran: without the option, the commands before the break run.
    pub(crate) fn agent_guard(
        &mut self,
        text: &str,
        whole: Result<cash_parser::ast::Program, cash_parser::ParseError>,
        origin: TextOrigin,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> Result<Result<cash_parser::ast::Program, cash_parser::ParseError>, ExecutionResult> {
        if !self.options.agent_guard {
            return Ok(whole);
        }
        if let Some(refusal) = crate::agent_guard::refusal(text, &self.parser_options()) {
            let _ = writeln!(params.stderr(self), "cash: {refusal}");
            let result = ExecutionResult::new(crate::agent_guard::STATUS);
            self.set_last_exit_status(result.exit_code.into());
            return Err(result);
        }
        match whole {
            Err(err) if crate::agent_guard::ends_early(&err) => {
                let fatal = matches!(origin, TextOrigin::Whole);
                let result = self.report_syntax_error(
                    err,
                    text.as_bytes(),
                    origin,
                    source_info,
                    params,
                    fatal,
                );
                let _ = writeln!(params.stderr(self), "cash: {}", crate::agent_guard::CUT_OFF);
                Err(result)
            }
            whole => Ok(whole),
        }
    }

    /// Whether `agentguard` looks at an `eval` string here: one the agent's `-c` string
    /// runs itself, not one a function or a sourced file runs, which is the user's code.
    pub(crate) fn agent_guard_looks_at_eval(&self) -> bool {
        self.options.agent_guard
            && !self.call_stack.in_function()
            && !self.call_stack.in_sourced_script()
            && !self.call_stack.is_any_trap_active()
    }

    /// Executes the given script file, returning the resulting exit status.
    ///
    /// It is expected that the shell will not be used for any further execution
    /// after this command; this function will perform any necessary shell exit
    /// handling.
    ///
    /// # Arguments
    ///
    /// * `script_path` - The path to the script file to execute.
    /// * `args` - The arguments to pass to the script as positional parameters.
    pub async fn run_script<S: Into<String>, P: AsRef<Path>, I: Iterator<Item = S>>(
        &mut self,
        script_path: P,
        args: I,
    ) -> Result<ExecutionResult, error::Error> {
        // `$0` is the script for as long as the shell runs, as in Bash: an `EXIT` trap
        // run once the script is done said cash's own path.
        self.name = Some(script_path.as_ref().to_string_lossy().into_owned());

        let params = self.default_exec_params();
        let found = self.script_on_path(script_path.as_ref());
        if found.is_some() {
            // `$0` is the name given, as in Bash, the frame naming the file found.
            self.renamed_zero.clone_from(&self.name);
        }
        let result = self
            .parse_and_execute_script_file(
                found.as_deref().unwrap_or_else(|| script_path.as_ref()),
                args,
                &params,
                callstack::ScriptCallType::Run,
            )
            .await?;

        // The on-exit tasks, the `EXIT` trap, ran inside the script's frame.
        Ok(result)
    }

    /// `--pretty-print`, as Bash has it: `text`, the script `source_info` names, written back
    /// as cash prints commands, each complete command on lines of its own and an empty line
    /// at the end, and nothing run. A syntax error is said as running the script says it,
    /// status 1.
    pub fn pretty_print(
        &mut self,
        text: &[u8],
        source_info: &crate::SourceInfo,
    ) -> ExecutionResult {
        let params = self.default_exec_params();
        match self.parse(text) {
            Ok(program) => {
                let mut stdout = params.stdout(self);
                for command in &program.complete_commands {
                    let _ = writeln!(stdout, "{}", cash_parser::ast::TopLevel(command));
                }
                let _ = writeln!(stdout);
                ExecutionResult::success()
            }
            Err(err) => {
                self.report_syntax_error(err, text, TextOrigin::Whole, source_info, &params, false);
                ExecutionResult::general_error()
            }
        }
    }

    /// The file a script operand names that is not in the current directory and has no
    /// directory in it, looked for in `$PATH` as Bash looks for it: the first readable one.
    /// `$0` stays the name given, and `BASH_SOURCE` is the file found. It was not looked
    /// for, and the script was not found.
    fn script_on_path(&self, script: &Path) -> Option<std::path::PathBuf> {
        use crate::sys::fs::PathExt as _;

        let name = script.to_str()?;
        if name.is_empty()
            || script.is_absolute()
            || crate::sys::fs::contains_path_separator(name)
            || !crate::pathsearch::can_be_in_a_directory(script)
            || self.absolute_path(script).exists()
        {
            return None;
        }
        let search = self.env_str("PATH").unwrap_or_default();
        let found = crate::sys::fs::split_paths_preserving_empty(search.as_ref())
            .map(|directory| self.absolute_path(directory).join(name))
            .find(|candidate| candidate.is_file() && candidate.as_path().readable())?;
        let found = found.to_string_lossy();
        Some(std::path::PathBuf::from(
            crate::sys::fs::normalize_path_separators(found.as_ref()).as_ref(),
        ))
    }

    /// Runs `text` as Bash runs a script, a sourced file, a `-c` string or `eval`'s, from
    /// `whole`, its parse: as parsed when it succeeded, which is the common case, a command
    /// at a time, and a command at a time as Bash reads it when it did not, so the commands
    /// before the error run and a payload after an `exit` is never read (EXE-07).
    ///
    /// A command that changes how text parses (an alias defined, extglob turned) has the
    /// rest read as Bash reads it after that command ran: the next command by itself, a
    /// line at a time ([`Self::run_lines`]), and once a command leaves it unchanged, the
    /// rest parsed whole again ([`Self::run_parsed_text`]). A block of aliases is a line
    /// parsed for each, not the rest of the text for each.
    ///
    /// The syntax error is reported where it is reached, as [`Self::report_syntax_error`]
    /// reports it with `fatal`.
    pub(crate) async fn run_text(
        &mut self,
        text: &[u8],
        whole: Result<cash_parser::ast::Program, cash_parser::ParseError>,
        origin: TextOrigin,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
        fatal: bool,
    ) -> Result<ExecutionResult, error::Error> {
        let mut parsed = Some(whole);
        let mut lines_run = 0;
        loop {
            let mut reading = Reading::WholeDidNotParse;
            // A `$(...)` whose text does not parse is a syntax error of its line, as Bash
            // reads it: the text is read a command at a time, and the lines before it run.
            if matches!(parsed, Some(Ok(_)))
                && self
                    .substitution_syntax_error(after_lines(text, lines_run))
                    .is_some()
            {
                parsed = None;
            }
            // So is one with a here-document that a `)` closes, for the warning said as its
            // command is read.
            if matches!(parsed, Some(Ok(_)))
                && !self
                    .here_documents_closed_by_parenthesis(after_lines(text, lines_run))
                    .is_empty()
            {
                parsed = None;
            }
            if let Some(parsed) = parsed.take() {
                match self
                    .run_parsed_text(parsed, lines_run, source_info, params)
                    .await?
                {
                    Ok(result) => return Ok(result),
                    Err(Some(lines)) => {
                        lines_run = lines;
                        reading = Reading::AfterAChange;
                    }
                    Err(None) => {}
                }
            }
            match self
                .run_lines(text, lines_run, reading, origin, source_info, params, fatal)
                .await?
            {
                Ok(result) => return Ok(result),
                Err(lines) => {
                    lines_run = lines;
                    parsed = Some(self.parse(after_lines(text, lines_run)));
                }
            }
        }
    }

    /// A here-document still open at the end of the text (`parsed`) is closed there, with
    /// Bash's warning, and the command runs with what it holds, as in Bash; cash refused it.
    /// `pending` is the command's text, its first line line `first`, `lines` lines long.
    /// The command parsed again, or `None` when no here-document was open.
    fn close_open_here_documents(
        &self,
        parsed: &Prefix,
        pending: &mut Vec<u8>,
        first: usize,
        lines: usize,
        params: &ExecutionParameters,
    ) -> Option<Prefix> {
        let Prefix::NeedsMore(Err(cash_parser::ParseError::Tokenizing {
            inner: cash_parser::TokenizerError::UnterminatedHereDocuments(tags, positions),
            ..
        })) = parsed
        else {
            return None;
        };
        let tags: Vec<String> = tags
            .split(", ")
            .map(|tag| tag.replace(['\'', '"', '\\'], ""))
            .collect();
        let tag_line = positions
            .split(',')
            .next()
            .and_then(|line| line.trim().parse::<usize>().ok())
            .unwrap_or(1);
        let opened = here_document_opened(pending, tag_line, &tags);
        let warning = format!(
            "{}: line {}: warning: here-document at line {} delimited by end-of-file \
             (wanted `{}')\n",
            self.name_for_errors(),
            first + lines - 1,
            first + opened - 1,
            tags.first().map_or("", String::as_str),
        );
        let _ = params.stderr(self).write_all(warning.as_bytes());
        for tag in &tags {
            pending.extend_from_slice(tag.as_bytes());
            pending.push(b'\n');
        }
        Some(self.parse_prefix(pending))
    }

    /// A script's `line`, line `number`, with its history expanded, as Bash expands it with
    /// `set -H` and history on: `None` when that is off, the line as it was when nothing
    /// was expanded, and an expanded line said on standard error. `Err` when an event is
    /// not found, said with the line's number. `!!` was a word of the script.
    fn expand_script_history(&self, line: &[u8], number: usize) -> Option<Result<String, ()>> {
        if !self.options.enable_bang_style_history_substitution || !self.reads_into_history() {
            return None;
        }
        let text = String::from_utf8_lossy(line);
        let mut stderr = self.stderr();
        match self.expand_history(&text) {
            Ok(expanded) if expanded.changed => {
                let _ = writeln!(stderr, "{}", expanded.line.trim_end_matches('\n'));
                let mut line = expanded.line;
                if text.ends_with('\n') && !line.ends_with('\n') {
                    line.push('\n');
                }
                Some(Ok(line))
            }
            Ok(_) => Some(Ok(text.into_owned())),
            Err(error) => {
                let _ = writeln!(stderr, "{}: line {number}: {error}", self.name_for_errors());
                Some(Err(()))
            }
        }
    }

    /// A here-document of `command`, whose first line is line `first`, that a `)` closes
    /// (`$(cat <<EOF` ... `EOF)`) is taken with Bash's warning, said as the command is read;
    /// it was taken in silence.
    fn warn_here_documents_closed(
        &self,
        command: &[u8],
        first: usize,
        params: &ExecutionParameters,
    ) {
        for (tag, opened, closed) in self.here_documents_closed_by_parenthesis(command) {
            let warning = format!(
                "{}: line {}: warning: here-document at line {} delimited by end-of-file \
                 (wanted `{tag}')\n",
                self.name_for_errors(),
                first + closed - 1,
                first + opened - 1,
            );
            let _ = params.stderr(self).write_all(warning.as_bytes());
        }
    }

    /// The here-documents of `text` that a `)` closes, as `cash_parser` finds them: tag, line
    /// begun on, line closed on. Only text where a `<<TAG` has a line `TAG)` is read for
    /// them, most text having none.
    fn here_documents_closed_by_parenthesis(&self, text: &[u8]) -> Vec<(String, usize, usize)> {
        let Ok(text) = std::str::from_utf8(text) else {
            return vec![];
        };
        if !may_close_a_here_document_at_a_parenthesis(text) {
            return vec![];
        }
        cash_parser::here_documents_closed_by_parenthesis(
            text,
            &self.parser_options().tokenizer_options(),
        )
    }

    /// The syntax error in a `$(...)` of `text`, a command that parsed: the token the text
    /// inside fails at, or its `)` when it ends too soon (`$(if)`), as Bash names them, on
    /// the line the substitution ends on.
    fn substitution_syntax_error(&self, text: &[u8]) -> Option<cash_parser::ParseError> {
        // Most commands hold none, and are not read again.
        if !text.windows(2).any(|pair| pair == b"$(") {
            return None;
        }
        let text = std::str::from_utf8(text).ok()?;
        let options = self.parser_options();
        let tokens =
            cash_parser::tokenize_str_with_options(text, &options.tokenizer_options()).ok()?;
        let word_options = self.word_parser_options();
        for token in &tokens {
            let cash_parser::Token::Word(word, location) = token else {
                continue;
            };
            if !word.contains("$(") {
                continue;
            }
            let Ok(pieces) = cash_parser::word::parse(word, &word_options) else {
                continue;
            };
            for command in command_substitutions(pieces) {
                // Parsed as the substitution parses it when it runs, which then finds it
                // remembered; one that fails is read again as a line, to its end, for the
                // token Bash names.
                if self.parse_string(command.as_str()).is_ok() {
                    continue;
                }
                let Err(error) = self.parse_string(command + "\n") else {
                    continue;
                };
                // A token inside is named with what Bash adds; the end of the text is the
                // `)`.
                let token = match error {
                    cash_parser::ParseError::ParsingNear(_, token) if token != "newline" => {
                        format!("{token}' while looking for matching `)")
                    }
                    _ => String::from(")"),
                };
                let mut position = (*location.end).clone();
                position.index = position.index.saturating_sub(1);
                return Some(cash_parser::ParseError::ParsingNear(position, token));
            }
        }
        None
    }

    /// Runs `text` from line `lines_run` on a command at a time, as Bash reads it: the
    /// lines a command takes are read until they parse. `Err` with the lines run when the
    /// rest may be parsed whole again: `reading` after a change, and a command left the
    /// options as it found them.
    #[expect(clippy::too_many_arguments)]
    async fn run_lines(
        &mut self,
        text: &[u8],
        lines_run: usize,
        reading: Reading,
        origin: TextOrigin,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
        fatal: bool,
    ) -> Result<Result<ExecutionResult, usize>, error::Error> {
        let ended = ended_with_a_newline(text);
        let text = ended.as_ref();

        let mut result = ExecutionResult::success();
        let mut pending: Vec<u8> = Vec::new();
        // The lines before `pending`, which its own line numbers do not count.
        let mut lines_before = lines_run;
        let mut pending_lines = 0;
        let mut lines = text
            .split_inclusive(|&byte| byte == b'\n')
            .skip(lines_run)
            .peekable();
        while let Some(line) = lines.next() {
            pending_lines += 1;
            match self
                .expand_script_history(line, first_line(origin) + lines_before + pending_lines - 1)
            {
                Some(Ok(expanded)) => pending.extend_from_slice(expanded.as_bytes()),
                None => pending.extend_from_slice(line),
                // An event not found drops the command, as in Bash, and the next is read.
                Some(Err(())) => {
                    lines_before += pending_lines;
                    pending_lines = 0;
                    pending.clear();
                    continue;
                }
            }
            let mut parsed = self.parse_prefix(&pending);
            if lines.peek().is_none() {
                let first = first_line(origin) + lines_before;
                if let Some(closed) = self.close_open_here_documents(
                    &parsed,
                    &mut pending,
                    first,
                    pending_lines,
                    params,
                ) {
                    parsed = closed;
                }
            }
            // A command substitution's text that does not parse is an error of the line,
            // found as it is read, as Bash finds it: the line does not run, and a script
            // ends. It ran, and the substitution failed when it was reached.
            let parsed = match parsed {
                Prefix::Complete(program) => match self.substitution_syntax_error(&pending) {
                    Some(err) => Prefix::Wrong(err),
                    None => Prefix::Complete(program),
                },
                other => other,
            };
            let program = match parsed {
                Prefix::NeedsMore(_) if lines.peek().is_some() => continue,
                Prefix::Complete(program) | Prefix::NeedsMore(Ok(program)) => program,
                Prefix::NeedsMore(Err(err)) | Prefix::Wrong(err) => {
                    let err = counted_from_the_start(err, lines_before);
                    return Ok(Ok(self.report_syntax_error(
                        err,
                        text,
                        origin,
                        source_info,
                        params,
                        fatal,
                    )));
                }
            };

            self.warn_here_documents_closed(&pending, first_line(origin) + lines_before, params);

            // A script with `set -o history` on keeps what it reads, before it runs, as
            // Bash does: the lines of each command, as one entry.
            let into_history = matches!(origin, TextOrigin::Whole) && self.reads_into_history();
            if into_history {
                self.keep_script_lines(&pending);
            }

            let parsed_as = self.parser_options();
            self.call_stack.increment_current_line_offset(lines_before);
            let ran = self
                .run_parsed_result(Ok(program), source_info, params)
                .await;
            self.call_stack.decrement_current_line_offset(lines_before);
            result = ran?;
            if matches!(
                result.next_control_flow,
                ExecutionControlFlow::ExitShell | ExecutionControlFlow::ReturnFromFunctionOrScript
            ) {
                break;
            }

            lines_before += pending_lines;
            pending_lines = 0;
            pending.clear();
            if matches!(reading, Reading::AfterAChange)
                && lines.peek().is_some()
                && self.parser_options() == parsed_as
                && !(matches!(origin, TextOrigin::Whole) && self.reads_into_history())
            {
                return Ok(Err(lines_before));
            }
        }
        Ok(Ok(result))
    }

    /// A syntax error in the text a script, `eval` or `source` was given: reported, and
    /// with `fatal` it ends a shell that is not interactive, as for a script, a `-c`
    /// string, and `eval` in POSIX mode. Otherwise the builtin fails with 2 and the
    /// script goes on, as Bash has it for `eval` and `source`.
    pub(crate) fn report_syntax_error(
        &mut self,
        parse_err: cash_parser::ParseError,
        text: &[u8],
        origin: TextOrigin,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
        fatal: bool,
    ) -> ExecutionResult {
        let mut stderr = params.stderr(self);
        let colour = self.colours(&stderr);
        let message = self.syntax_error_message(&parse_err, text, origin, source_info, colour);
        let _ = stderr.write_all(message.as_bytes());

        let mut err =
            error::Error::from(error::ErrorKind::ParseError(parse_err, source_info.clone()));
        if fatal {
            err = err.into_fatal();
        }
        let result = err.into_result(self);
        self.set_last_exit_status(result.exit_code.into());
        result
    }

    /// Bash's words for a syntax error: after `script.sh: line 2: `, the error, and on a
    /// second line the line it is on, quoted; `cash: -c: line 2: ` for a `-c` string,
    /// `script.sh: eval: line 7: ` for `eval`'s, counted from the line the `eval` is on;
    /// at the end of the text, the line after its last, and no quote. What was typed at
    /// the prompt gets `cash: ` and one line.
    fn syntax_error_message(
        &self,
        err: &cash_parser::ParseError,
        text: &[u8],
        origin: TextOrigin,
        source_info: &crate::SourceInfo,
        colour: bool,
    ) -> String {
        use cash_parser::ParseError;

        use std::fmt::Write as _;

        let paint = |prefix: String| {
            if colour {
                format!("\x1b[31m{prefix}\x1b[39m")
            } else {
                prefix
            }
        };
        if self.options.interactive && source_info.source == "main" {
            let prefix = paint(format!("{}: ", self.name_for_interactive_errors()));
            return format!("{prefix}{err}\n");
        }

        let (name, first_line) = match origin {
            TextOrigin::Eval { line } => (format!("{}: eval", self.name_for_errors()), line),
            TextOrigin::Whole if source_info.source == "-c" => {
                let zero = self
                    .current_shell_name()
                    .map_or_else(|| "cash".to_owned(), std::borrow::Cow::into_owned);
                (format!("{zero}: -c"), 1)
            }
            TextOrigin::Whole => (source_info.source.clone(), 1),
        };
        // The line a compound command began on is counted as the others are.
        let shown = match err {
            ParseError::UnterminatedCompound { keyword, line } => {
                ParseError::UnterminatedCompound {
                    keyword: keyword.clone(),
                    line: line + first_line - 1,
                }
                .to_string()
            }
            other => other.to_string(),
        };
        // Input that ended inside a quote or a substitution, as Bash words it.
        if let ParseError::Tokenizing { inner, .. } = err
            && let Some((closer, opened)) = inner.bash_eof()
        {
            // `${` and `$((` name the line they opened on, which the tokenizer does not
            // keep; a command substitution, the line after the last.
            let last_opened = |opener: &[u8]| {
                text.windows(opener.len())
                    .rposition(|window| window == opener)
                    .map(|at| first_line + text[..at].split(|&b| b == b'\n').count() - 1)
            };
            let last_substitution = text.windows(2).rposition(|pair| pair == b"$(");
            let line = match (closer, opened) {
                (_, Some(line)) => first_line + line - 1,
                ('}', None) => last_opened(b"${").unwrap_or(first_line),
                (_, None) if last_substitution == text.windows(3).rposition(|w| w == b"$((") => {
                    last_opened(b"$((").unwrap_or(first_line)
                }
                (_, None) => first_line + count_lines(text),
            };
            let prefix = paint(format!("{name}: line {line}: "));
            return format!("{prefix}unexpected EOF while looking for matching `{closer}'\n");
        }
        if let ParseError::UnterminatedArray { line } = err {
            let prefix = paint(format!("{name}: line {}: ", first_line + line - 1));
            return format!("{prefix}{err}\n");
        }
        let (line, quoted) = match err {
            ParseError::ParsingNear(position, _) => (
                first_line + position.line.saturating_sub(1),
                line_of(text, position.line),
            ),
            ParseError::Tokenizing {
                inner,
                position: Some(position),
            } if !inner.is_incomplete() => (first_line + position.line.saturating_sub(1), None),
            _ => (first_line + count_lines(text), None),
        };

        let prefix = paint(format!("{name}: line {line}: "));
        let mut message = format!("{prefix}{shown}\n");
        if let Some(quoted) = quoted {
            let _ = writeln!(message, "{prefix}`{quoted}'");
        }
        message
    }

    /// Runs `parsed`, the parse of a text from its line `lines_run` on, a command at a
    /// time. `Err(Some(lines))`, with the lines of the text run, when a command left the
    /// rest to be parsed otherwise (an alias defined, extglob turned); `Err(None)` when
    /// `parsed` is an error, for [`Self::run_text`] to read the text a line at a time.
    async fn run_parsed_text(
        &mut self,
        parsed: Result<cash_parser::ast::Program, cash_parser::ParseError>,
        lines_run: usize,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> Result<Result<ExecutionResult, Option<usize>>, error::Error> {
        use cash_parser::ast::SourceLocation as _;

        let Ok(program) = parsed else {
            return Ok(Err(None));
        };
        let parsed_as = self.parser_options();
        self.call_stack.increment_current_line_offset(lines_run);
        let ran = self
            .run_program_watching(&program, params, &parsed_as)
            .await;
        self.call_stack.decrement_current_line_offset(lines_run);
        let (result, next) = ran?;
        let Some(next) = next else {
            return Ok(Ok(result));
        };
        let Some(line) = program
            .complete_commands
            .get(next)
            .and_then(|command| command.location())
            .map(|span| span.start.line)
        else {
            // No line to start from: the rest runs as it was parsed.
            let rest = cash_parser::ast::Program {
                complete_commands: program.complete_commands[next..].to_vec(),
            };
            self.call_stack.increment_current_line_offset(lines_run);
            let ran = self.run_parsed_result(Ok(rest), source_info, params).await;
            self.call_stack.decrement_current_line_offset(lines_run);
            return ran.map(Ok);
        };
        Ok(Err(Some(lines_run + line - 1)))
    }

    /// Runs `program`, parsed with `parsed_as`, as [`Self::run_parsed_result`] runs a
    /// program, stopping before the command that a command before it left to be parsed
    /// otherwise, which it names (`interp::execute_program`).
    async fn run_program_watching(
        &mut self,
        program: &cash_parser::ast::Program,
        params: &ExecutionParameters,
        parsed_as: &cash_parser::ParserOptions,
    ) -> Result<(ExecutionResult, Option<usize>), error::Error> {
        // Boxed once for the whole program, whose commands' futures nest in place (D86):
        // what calls it, `eval`, `source`, `$(...)`, a trap, the shell's API, stays small.
        match Box::pin(crate::interp::execute_program(
            program,
            self,
            params,
            Some(parsed_as),
        ))
        .await
        {
            Ok(ran) => Ok(ran),
            // An interrupt a program passes on is for the program that runs it to act on, as
            // is `break 1 2`, which leaves every `eval` and sourced file.
            Err(err) if err.is_silent_interrupt() || err.unwinds_strings() => Err(err),
            Err(err) => {
                let _ = self.display_error(&mut params.stderr(self), &err);
                let result = err.into_result(self);
                self.set_last_exit_status(result.exit_code.into());
                Ok((result, None))
            }
        }
    }

    pub(crate) async fn run_parsed_result(
        &mut self,
        parse_result: Result<cash_parser::ast::Program, cash_parser::ParseError>,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        // If parsing succeeded, run the program. If there's a parse error, it's fatal (per spec).
        let result = match parse_result {
            Ok(prog) => self.run_program(prog, params).await,
            Err(parse_err) => Err(error::Error::from(error::ErrorKind::ParseError(
                parse_err,
                source_info.clone(),
            ))
            .into_fatal()),
        };

        // Report any errors.
        match result {
            Ok(result) => Ok(result),
            // An interrupt a program passes on is for the program that runs it to act on, as
            // is `break 1 2`, which leaves every `eval` and sourced file.
            Err(err) if err.is_silent_interrupt() || err.unwinds_strings() => Err(err),
            Err(err) => {
                let _ = self.display_error(&mut params.stderr(self), &err);

                let result = err.into_result(self);
                self.set_last_exit_status(result.exit_code.into());

                Ok(result)
            }
        }
    }

    /// Executes the given parsed shell program, returning the resulting exit status.
    ///
    /// # Arguments
    ///
    /// * `program` - The program to execute.
    /// * `params` - Execution parameters.
    pub async fn run_program(
        &mut self,
        program: cash_parser::ast::Program,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        Box::pin(program.execute(self, params)).await
    }

    /// Evaluate the given arithmetic expression, returning the result.
    pub fn eval_arithmetic(
        &mut self,
        expr: &cash_parser::ast::ArithmeticExpr,
    ) -> Result<i64, error::Error> {
        Ok(expr.eval(self)?)
    }
}

/// Where a text [`crate::Shell::run_text`] runs came from, for the line numbers its
/// syntax errors name.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TextOrigin {
    /// A file, a `-c` string or what was typed: its first line is line 1.
    Whole,
    /// `eval`'s string: its first line is the line the `eval` is on.
    Eval {
        /// That line.
        line: usize,
    },
}

/// Why [`crate::Shell::run_text`] reads a text a line at a time from somewhere on.
#[derive(Clone, Copy)]
enum Reading {
    /// The rest did not parse: it is read so to its end.
    WholeDidNotParse,
    /// A command changed how text parses: once one leaves that as it was, the rest is
    /// parsed whole again.
    AfterAChange,
}

/// The line Bash names for a here-document left open at the end: the line before its
/// body, which is the `<<`'s line, or where the last of the here-documents before it on
/// that line closed (`cat <<A; cat <<B`: the line of `A`).
/// The text of each `$(...)` among `pieces`, in double quotes too; not a backquoted one,
/// which Bash reads only when it runs.
fn command_substitutions(pieces: Vec<cash_parser::word::WordPieceWithSource>) -> Vec<String> {
    let mut commands = Vec::new();
    for piece in pieces {
        match piece.piece {
            cash_parser::word::WordPiece::CommandSubstitution(command) => commands.push(command),
            cash_parser::word::WordPiece::DoubleQuotedSequence(inner)
            | cash_parser::word::WordPiece::GettextDoubleQuotedSequence(inner) => {
                commands.extend(command_substitutions(inner));
            }
            _ => {}
        }
    }
    commands
}

/// `text` with its last line ended as the others are, as Bash ends a `-c` or `eval`
/// string: `echo (` is wrong at its newline, not at the end of the text. A backslash that
/// ends the text is a character, as in Bash (`echo a\` prints `a\`): the newline added
/// after it made it a line continuation, which took it away, so it is escaped first.
fn ended_with_a_newline(text: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if text.last().is_none_or(|&byte| byte == b'\n') {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut ended = text.to_vec();
    let trailing = ended
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count();
    if trailing % 2 == 1 {
        ended.push(b'\\');
    }
    ended.push(b'\n');
    std::borrow::Cow::Owned(ended)
}

fn here_document_opened(text: &[u8], tag_line: usize, open_tags: &[String]) -> usize {
    let lines: Vec<String> = text
        .split(|&byte| byte == b'\n')
        .map(|line| {
            String::from_utf8_lossy(line)
                .trim_end_matches('\r')
                .to_owned()
        })
        .collect();
    let Some(opener) = lines.get(tag_line.saturating_sub(1)) else {
        return tag_line;
    };
    // The tags on the `<<` line that were closed: those before the first still open.
    let closed: Vec<String> = opener
        .split("<<")
        .skip(1)
        .map(|rest| {
            rest.trim_start_matches('-')
                .trim_start()
                .split(|c: char| c.is_whitespace() || c == ';' || c == '|' || c == '&')
                .next()
                .unwrap_or_default()
                .replace(['\'', '"', '\\'], "")
        })
        .take_while(|tag| open_tags.first() != Some(tag))
        .collect();
    lines
        .iter()
        .enumerate()
        .skip(tag_line)
        .rev()
        .find(|(_, line)| {
            closed
                .iter()
                .any(|tag| line.trim_start_matches('\t') == tag)
        })
        .map_or(tag_line, |(index, _)| index + 1)
}

/// The line a text's first line is, by where it came from.
const fn first_line(origin: TextOrigin) -> usize {
    match origin {
        TextOrigin::Whole => 1,
        TextOrigin::Eval { line } => line,
    }
}

/// Whether a here-document of `text` may be closed by a `)`: a `<<TAG` (or `<<-TAG`, the
/// tag's quotes aside) with a line, its leading tabs aside, that begins `TAG)`.
fn may_close_a_here_document_at_a_parenthesis(text: &str) -> bool {
    let mut rest = text;
    while let Some(at) = rest.find("<<") {
        rest = rest.get(at + 2..).unwrap_or_default();
        if let Some(after) = rest.strip_prefix('<') {
            rest = after;
            continue;
        }
        let word = rest.trim_start_matches('-').trim_start_matches([' ', '\t']);
        let tag: String = word
            .chars()
            .take_while(|c| !c.is_whitespace() && !";|&<>()".contains(*c))
            .filter(|c| !matches!(c, '\'' | '"' | '\\'))
            .collect();
        if !tag.is_empty()
            && text.lines().any(|line| {
                line.trim_start_matches('\t')
                    .starts_with(&format!("{tag})"))
            })
        {
            return true;
        }
    }
    false
}

/// `text` after its first `lines` lines.
fn after_lines(text: &[u8], lines: usize) -> &[u8] {
    let start: usize = text
        .split_inclusive(|&byte| byte == b'\n')
        .take(lines)
        .map(<[u8]>::len)
        .sum();
    text.get(start..).unwrap_or_default()
}

/// The lines in `text`, a last one without a newline included.
fn count_lines(text: &[u8]) -> usize {
    text.split_inclusive(|&byte| byte == b'\n').count()
}

/// Line `number` of `text`, counted from 1, without its line ending.
fn line_of(text: &[u8], number: usize) -> Option<String> {
    let line = text
        .split(|&byte| byte == b'\n')
        .nth(number.checked_sub(1)?)?;
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    Some(String::from_utf8_lossy(line).into_owned())
}

/// `err`, from a parse of text that began `lines` lines into the whole, with its lines
/// counted from the start of the whole.
fn counted_from_the_start(err: cash_parser::ParseError, lines: usize) -> cash_parser::ParseError {
    use cash_parser::ParseError;
    match err {
        ParseError::ParsingNear(mut position, token) => {
            position.line += lines;
            ParseError::ParsingNear(position, token)
        }
        ParseError::UnterminatedArray { line } => {
            ParseError::UnterminatedArray { line: line + lines }
        }
        ParseError::UnterminatedCompound { keyword, line } => ParseError::UnterminatedCompound {
            keyword,
            line: line + lines,
        },
        ParseError::Tokenizing { inner, position } => ParseError::Tokenizing {
            inner: inner.later_by(lines),
            position: position.map(|mut position| {
                position.line += lines;
                position
            }),
        },
        other @ ParseError::ParsingAtEndOfInput => other,
    }
}

/// Bash's `check_binary_file`: an ELF header, or a NUL before the end of the first
/// line (the second when the file starts with `#!`) within the first 80 bytes.
fn looks_binary(contents: &[u8]) -> bool {
    let sample = &contents[..contents.len().min(80)];
    if sample.starts_with(b"\x7fELF") {
        return true;
    }
    let lines = if sample.starts_with(b"#!") { 2 } else { 1 };
    sample
        .split_inclusive(|&byte| byte == b'\n')
        .take(lines)
        .any(|line| line.contains(&0))
}
