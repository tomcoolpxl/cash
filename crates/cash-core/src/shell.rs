//! Module defining the core shell structure and behavior.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::Mutex;

use crate::{
    ExecutionControlFlow, ExecutionResult, builtins, env::ShellEnvironment, error, extensions,
    functions, interfaces, jobs, keywords, openfiles, options::RuntimeOptions, pathcache,
    wellknownvars,
};

/// Type for storing a key bindings helper.
pub type KeyBindingsHelper = Arc<Mutex<dyn interfaces::KeyBindings>>;

/// Type alias for shell file descriptors.
pub type ShellFd = i32;

// NOTE: The submodule files below (e.g., `shell/traps.rs`, `shell/callstack.rs`) contain
// `impl Shell<SE>` blocks that provide methods coordinating with types defined in the
// corresponding top-level modules (e.g., `traps.rs`, `callstack.rs`). This is an intentional
// layered architecture: top-level modules define domain types and data structures, while
// shell/ submodules implement Shell methods that operate on those types.

mod builder;
mod builtin_registry;
mod callstack;
mod completion;
mod env;
mod execution;
mod expansion;
mod fs;
mod funcs;
mod git_completion;
mod history;
mod initscripts;
mod io;
mod job_control;
mod parsing;
mod prompts;
mod readline;
mod state;
mod traps;

pub use builder::{CreateOptions, ShellBuilder, ShellBuilderState};
pub use initscripts::{ProfileLoadBehavior, RcLoadBehavior};
pub use state::ShellState;

/// Represents an instance of a shell.
///
/// # Type Parameters
///
/// * `SE` - The shell extensions implementation to use. These extensions are statically injected
///   into the shell at compile time to provide custom behavior. When unspecified, defaults to
///   `DefaultShellExtensions`, which provide standard behavior.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Shell<SE: extensions::ShellExtensions = extensions::DefaultShellExtensions> {
    /// Injected error behavior.
    #[cfg_attr(feature = "serde", serde(skip, default = "default_error_formatter"))]
    error_formatter: SE::ErrorFormatter,

    /// Trap handler configuration for the shell.
    traps: crate::traps::TrapHandlerConfig,

    /// Manages files opened and accessible via redirection operators.
    open_files: openfiles::OpenFiles,

    /// The current working directory.
    working_dir: PathBuf,

    /// Whether `$PWD` spells the working directory, a drive's root, as `/`: under
    /// `unixpaths`, after `cd /` or a `cd ..` past the drive's top (D83).
    at_slash: bool,

    /// How many loops the running command is inside, as Bash's `loop_level`: what `break`
    /// and `continue` may leave. A function and a `( … )` subshell start from none.
    loop_depth: usize,

    /// Whether the compound command just run failed on a redirection of its own, before
    /// any command in it ran: its failure is then its own, for the ERR trap and `set -e`.
    compound_redirection_failed: bool,

    /// How many `${ cmd; }` substitutions are running, in which `return` ends the
    /// innermost, as in Bash, a function or not.
    current_shell_substitutions: usize,

    /// The shell environment, containing shell variables.
    env: ShellEnvironment,

    /// Shell function definitions.
    funcs: functions::FunctionEnv,

    /// Runtime shell options.
    options: RuntimeOptions,

    /// Set options saved by `local -` for each active function call.
    local_option_snapshots: Vec<Option<RuntimeOptions>>,
    /// Per active function, the traps set aside on entry because the function does not
    /// inherit them; restored when it returns.
    function_trap_stash: Vec<Vec<(crate::traps::TrapSignal, crate::traps::TrapHandler)>>,

    /// State of managed jobs.
    /// TODO(serde): Need to warn somehow that jobs cannot be serialized.
    #[cfg_attr(feature = "serde", serde(skip))]
    jobs: jobs::JobManager,

    /// Shell aliases, which a parse takes a copy of while `expand_aliases` is on.
    aliases: cash_parser::alias::Aliases,

    /// The status of the last completed command.
    last_exit_status: u8,

    /// Tracks changes to `last_exit_status`. Assignment-only commands observe it
    /// to tell whether an expansion set a status (see `interp.rs`), so code that
    /// rolls back `$?` must roll this back too.
    last_exit_status_change_count: usize,

    /// `$?` as the last `return` found it, before it set its own status: what the
    /// `RETURN` trap sees, as in Bash. Taken when the function or sourced file ends.
    status_before_return: Option<u8>,

    /// Whether the last pipeline failed where `set -e` does not act (the left of `&&`, a
    /// `!` pipeline, a condition): a loop, `if`, `case` or `{ }` whose status it gives
    /// does not end the shell either, as in Bash.
    failure_ignored_by_errexit: bool,

    /// `$?` as it was when the `EXIT` trap started, while it runs: an `exit` in it with no
    /// status exits with that one, as in Bash.
    status_before_exit_trap: Option<u8>,

    /// The status of each of the commands in the last pipeline.
    last_pipeline_statuses: Vec<u8>,

    /// Clone depth from the original ancestor shell.
    depth: usize,

    /// A copy's number of its own (`$BASHPID`), as a job that is no program has one for
    /// `$!` (D70): a copy runs inside the shell's process, where Bash's subshell is a
    /// process of its own. `None` for the shell itself, whose `$BASHPID` is `$$`. It was
    /// `$$` in a copy too, so `[[ $BASHPID != $$ ]]` never found a subshell, and `kill
    /// $BASHPID` in one could not be told from `kill $$`.
    own_pid: Option<crate::sys::process::ProcessId>,

    /// `$BASH_SUBSHELL`: how many subshells deep this shell is, as Bash counts them:
    /// `( … )`, command and process substitutions, compound and function pipeline stages
    /// and background jobs, not a simple command in a pipeline, which Bash forks without
    /// entering a subshell. `depth` counted every copy, so `true | echo $BASH_SUBSHELL`
    /// was 1 where Bash's is 0, and `true | (echo $BASH_SUBSHELL)` 2 where it is 1.
    subshell_level: usize,

    /// How many command and process substitutions and `eval`s deep this shell is: the
    /// `set -x` prefix repeats PS4's first character once more for each, and for each
    /// sourced file, as Bash's does. It repeated it for every copy of the shell, so a
    /// subshell, a pipeline stage and a background job traced with `++`.
    trace_level: usize,

    /// Whether this shell is a subshell that catches a fatal expansion error itself, as
    /// Bash's `( … )`, compound pipeline stage and command substitution do: the error
    /// ends it with 1, where at the top level it ends the shell with 127.
    catches_fatal_errors: bool,

    /// The ends of the process substitutions expanded inside words (`--file=<(cmd)`) and
    /// not yet taken by the command those words belong to
    /// (`interp::start_word_process_substitution`).
    #[cfg_attr(feature = "serde", serde(skip))]
    word_substitution_ends: Vec<std::sync::Arc<crate::interp::SubstitutionEnd>>,

    /// The simple command running or about to run, as written (`$BASH_COMMAND`).
    #[cfg_attr(feature = "serde", serde(skip))]
    current_command: Option<std::sync::Arc<str>>,

    /// What `GLOBIGNORE` was when last looked at: `None` unset, else whether it held
    /// patterns ([`Self::follow_globignore`]).
    globignore_seen: Option<bool>,

    /// Shell name
    name: Option<String>,

    /// Positional shell arguments (not including shell name).
    args: Vec<String>,

    /// Shell version
    version: Option<String>,

    /// Detailed display string for the shell
    product_display_str: Option<String>,

    /// Function/script call stack.
    call_stack: crate::callstack::CallStack,

    /// Directory stack used by pushd et al.
    directory_stack: Vec<PathBuf>,

    /// Completion configuration.
    completion_config: crate::completion::Config,

    /// Shell built-in commands: shared by the subshells cloned from this shell, and
    /// copied only when one of them changes it (`enable`). Each `$(...)` copied the
    /// table of 200-odd builtins.
    #[cfg_attr(feature = "serde", serde(skip))]
    builtins: std::sync::Arc<HashMap<String, builtins::Registration<SE>>>,

    /// Shell program location cache.
    program_location_cache: pathcache::PathCache,

    /// The last name a PATH search did not find, and what that answer holds for
    /// ([`fs::MissingCommand`]).
    #[cfg_attr(feature = "serde", serde(skip))]
    missing_command: Option<fs::MissingCommand>,

    /// Background listing of the `PATH` directories, for lookups that must not block.
    #[cfg_attr(feature = "serde", serde(skip))]
    path_index: crate::pathindex::PathIndex,

    /// Abbreviations defined with `abbr`, expanded by the line editor.
    abbreviations: crate::abbreviations::Abbreviations,

    /// The directories the shell has been in, for `prevd`, `nextd` and `cdh`.
    directory_history: crate::dirhistory::DirectoryHistory,

    /// What an interactive shell keeps across sessions: the directory each command ran in,
    /// and the directories visited (D79, D80).
    #[cfg_attr(feature = "serde", serde(skip))]
    records: crate::kept::Records,

    /// Whether Git's completion script has been looked for, which happens once
    /// (`git_completion`).
    #[cfg_attr(feature = "serde", serde(skip))]
    git_completion_tried: bool,

    /// Last "SECONDS" captured time.
    last_stopwatch_time: std::time::SystemTime,

    /// Last "SECONDS" offset requested.
    last_stopwatch_offset: i64,

    /// Key bindings for the shell, optionally implemented by an interactive shell.
    #[cfg_attr(feature = "serde", serde(skip))]
    key_bindings: Option<KeyBindingsHelper>,

    /// History of commands executed in the shell.
    history: Option<crate::history::History>,

    /// How many command lines the shell has read at the prompt, for the prompt's `\#`.
    commands_read: usize,

    /// The file-creation mask `umask` reports and sets. Windows has none to apply (D23),
    /// so it is only remembered, and like Bash's it is the shell's own: a subshell gets a
    /// copy, so `( umask 077 )` leaves the caller's as it was.
    umask: u32,

    /// `$RANDOM`'s generator. A subshell gets a new one, as Bash reseeds in each.
    #[cfg_attr(feature = "serde", serde(skip))]
    random: crate::random::ShellRandom,

    /// What `BASH_ARGV0` set `$0` to, which takes the place of the shell's or the
    /// script's name.
    pub(crate) renamed_zero: Option<String>,

    /// Whether the builtin running now said an error that, from a special builtin in
    /// POSIX mode, ends a shell that is not interactive ([`Self::note_special_builtin_error`]).
    special_builtin_error: bool,

    /// Whether the builtin starting now was run through `command`, which takes away a
    /// special builtin's power to end the shell, `eval`'s syntax error's too.
    unspecial_call: bool,

    /// Whether `POSIXLY_CORRECT` was set, and POSIX mode on, when last looked at
    /// ([`Self::follow_posixly_correct`]).
    posix_seen: (bool, bool),
}

impl<SE: extensions::ShellExtensions> Clone for Shell<SE> {
    fn clone(&self) -> Self {
        Self {
            error_formatter: self.error_formatter.clone(),
            traps: self.traps.clone(),
            open_files: self.open_files.clone(),
            working_dir: self.working_dir.clone(),
            at_slash: self.at_slash,
            loop_depth: self.loop_depth,
            compound_redirection_failed: false,
            current_shell_substitutions: 0,
            env: self.env.clone(),
            funcs: self.funcs.clone(),
            options: self.options.clone(),
            local_option_snapshots: self.local_option_snapshots.clone(),
            function_trap_stash: self.function_trap_stash.clone(),
            // cash: a subshell sees the parent's jobs but cannot manage them, so it gets
            // read-only snapshots rather than an empty table. `$(jobs -p)` is a
            // documented way to collect background pids and was returning nothing.
            jobs: jobs::JobManager::with_inherited(
                self.jobs.snapshot(),
                self.jobs.last_background_pid(),
            ),
            aliases: self.aliases.clone(),
            last_exit_status: self.last_exit_status,
            last_exit_status_change_count: self.last_exit_status_change_count,
            status_before_return: self.status_before_return,
            failure_ignored_by_errexit: self.failure_ignored_by_errexit,
            status_before_exit_trap: self.status_before_exit_trap,
            last_pipeline_statuses: self.last_pipeline_statuses.clone(),
            name: self.name.clone(),
            args: self.args.clone(),
            version: self.version.clone(),
            product_display_str: self.product_display_str.clone(),
            call_stack: {
                // Subshells must not inherit the parent's "currently handling signal X"
                // state; otherwise a trap handler that spawns a subshell would see itself
                // as already inside that handler and skip re-entrant delivery.
                let mut cs = self.call_stack.clone();
                cs.clear_active_trap_signals();
                cs
            },
            directory_stack: self.directory_stack.clone(),
            completion_config: self.completion_config.clone(),
            builtins: self.builtins.clone(),
            program_location_cache: self.program_location_cache.clone(),
            missing_command: self.missing_command.clone(),
            path_index: self.path_index.clone(),
            abbreviations: self.abbreviations.clone(),
            directory_history: self.directory_history.clone(),
            records: self.records.clone(),
            git_completion_tried: self.git_completion_tried,
            last_stopwatch_time: self.last_stopwatch_time,
            last_stopwatch_offset: self.last_stopwatch_offset,
            key_bindings: self.key_bindings.clone(),
            history: self.history.clone(),
            commands_read: self.commands_read,
            umask: self.umask,
            random: crate::random::ShellRandom::default(),
            renamed_zero: self.renamed_zero.clone(),
            special_builtin_error: false,
            unspecial_call: false,
            posix_seen: self.posix_seen,
            depth: self.depth + 1,
            own_pid: Some(crate::jobs::own_number()),
            subshell_level: self.subshell_level,
            trace_level: self.trace_level,
            catches_fatal_errors: self.catches_fatal_errors,
            word_substitution_ends: Vec::new(),
            current_command: self.current_command.clone(),
            globignore_seen: self.globignore_seen,
        }
    }
}

impl<SE: extensions::ShellExtensions> AsRef<Self> for Shell<SE> {
    fn as_ref(&self) -> &Self {
        self
    }
}

impl<SE: extensions::ShellExtensions> AsMut<Self> for Shell<SE> {
    fn as_mut(&mut self) -> &mut Self {
        self
    }
}

/// Render a starting directory in cash's canonical spelling (D3).
///
/// `cd` already stores the canonical form, so only the *inherited* directory was ever
/// spelled with backslashes — which is exactly the one a session starts in, and the one
/// `pwd` reports before the user has changed directory at all.
fn canonical_working_dir(dir: &Path) -> PathBuf {
    PathBuf::from(cash_win32::path::render(dir))
}

impl<SE: extensions::ShellExtensions> Shell<SE> {
    /// Returns a new shell instance created with the given options.
    /// Does *not* load any configuration files (e.g., bashrc).
    ///
    /// # Arguments
    ///
    /// * `options` - The options to use when creating the shell.
    pub(crate) fn new(options: CreateOptions<SE>) -> Result<Self, error::Error> {
        // Compute runtime options before moving fields out of `options`.
        let runtime_options = RuntimeOptions::defaults_from(&options);

        // Instantiate the shell with some defaults.
        let mut shell = Self {
            error_formatter: options.error_formatter,
            open_files: openfiles::OpenFiles::new(),
            options: runtime_options,
            name: options.shell_name,
            args: options.shell_args.unwrap_or_default(),
            version: options.shell_version,
            product_display_str: options.shell_product_display_str,
            // cash (D3): canonicalise the starting directory, not just the ones `cd`
            // reaches. The OS reports `C:\Users\me\src`, and without this the very first
            // `pwd` of a session printed backslashes — the one spelling D3 says cash
            // never renders, and §4's first divergence row promises it does not.
            working_dir: canonical_working_dir(
                options
                    .working_dir
                    .map_or_else(std::env::current_dir, Ok)?
                    .as_path(),
            ),
            builtins: std::sync::Arc::new(options.builtins),
            key_bindings: options.key_bindings,
            ..Self::default()
        };

        // Add in any open files provided.
        shell.open_files.update_from(options.fds.into_iter());

        // If requested, seed parameters from environment.
        if !options.do_not_inherit_env {
            wellknownvars::inherit_env_vars(&mut shell)?;
        }

        // If requested, set well-known variables.
        if !options.skip_well_known_vars {
            wellknownvars::init_well_known_vars(&mut shell)?;
        }

        // An inherited HOME, as Windows spells it, shown as `/c/...` (D82), and a `$0` that
        // is this cash's own path, as Windows hands it over.
        if shell.options.unix_paths {
            shell.take_inherited_slash()?;
            shell.respell_shown_paths()?;
            if let Some(name) = &shell.name
                && cash_win32::path::is_absolute(Path::new(name))
            {
                shell.name = Some(shell.shown_path(Path::new(name)));
            }
        }

        // What a read finds in another case (D31), before any variable of the caller's.
        shell.env.mark_started();

        // Set any provided variables.
        for (var_name, var_value) in options.vars {
            shell.env.set_global(var_name, var_value)?;
        }

        // Set up history, if relevant. The history file itself is loaded later, once startup
        // files have run, since they may change HISTFILE.
        if shell.options.enable_command_history {
            shell.history = Some(crate::history::History::default());
        }

        Ok(shell)
    }
}

impl<SE: extensions::ShellExtensions> Shell<SE> {
    /// A copy of the shell for a subshell, a command substitution or a stage of a
    /// pipeline, which sees the jobs as they are now.
    ///
    /// A subshell gets a copy of the job table, and a job that had finished since the
    /// shell last looked still read `Running` there: `while [ -n "$(jobs -pr)" ]` never
    /// ended. The jobs are looked at first, as Bash's child sees their state when it is
    /// made; nothing is reported or taken out of the table by it.
    pub(crate) fn subshell(&mut self) -> Self {
        let _ = self.jobs.refresh_statuses();
        self.clone()
    }

    /// The shell for a stage of a pipeline that does not run in this one. Bash forks a
    /// simple command there, a function included, and a fatal expansion error ends it as
    /// at the top level, with 127; a compound command runs as a subshell, which catches
    /// the error and ends with 1.
    pub(crate) fn pipeline_stage_shell(&mut self, compound: bool, is_subshell: bool) -> Self {
        let mut stage = self.subshell();
        stage.catches_fatal_errors = compound;
        if compound && !is_subshell {
            stage.subshell_level += 1;
        }
        stage
    }

    /// A shell for a subshell, `( … )`, or a command substitution, which catch a fatal
    /// expansion error themselves and end with 1 (`catches_fatal_errors`).
    pub(crate) fn subshell_that_catches_errors(&mut self) -> Self {
        let mut subshell = self.subshell();
        subshell.catches_fatal_errors = true;
        subshell.subshell_level += 1;
        subshell
    }

    /// The shell for a command substitution: [`Self::subshell_that_catches_errors`]'s, with
    /// the trap handlers running here still running there, as in Bash, where a `( … )`
    /// subshell starts with none. A `$(...)` in a DEBUG trap's handler ran the trap again
    /// inside it with functrace on, and again in that one's, to the limit of 500 calls:
    /// bats' handler normalises a `C:/` path with `$(cd "$path"; pwd)`.
    pub(crate) fn substitution_shell(&mut self) -> Self {
        let mut shell = self.subshell_that_catches_errors();
        shell
            .call_stack
            .keep_active_trap_signals_of(&self.call_stack);
        shell
    }

    /// Keeps the end of a process substitution expanded inside a word until the command the
    /// word belongs to takes it ([`Self::take_word_substitution_ends`]).
    pub(crate) fn keep_word_substitution_end(&mut self, end: crate::interp::SubstitutionEnd) {
        self.word_substitution_ends.push(std::sync::Arc::new(end));
    }

    /// The ends kept by [`Self::keep_word_substitution_end`], for the command whose words
    /// were expanded to hold until it is done.
    pub(crate) fn take_word_substitution_ends(
        &mut self,
    ) -> Vec<std::sync::Arc<crate::interp::SubstitutionEnd>> {
        std::mem::take(&mut self.word_substitution_ends)
    }

    /// As a script ends: what the shell holds open beyond its standard streams is closed,
    /// as a process's end closes it, and then the background jobs that run inside it are
    /// waited for (`JobManager::wait_for_jobs_inside_the_shell`). A coprocess reading from
    /// the shell (`coproc cat`) sees the end of its input and ends, where the wait waited
    /// on it for ever.
    pub async fn finish_jobs_as_the_script_ends(&mut self) {
        let held: Vec<_> = self
            .open_files
            .iter_fds()
            .map(|(fd, _)| fd)
            .filter(|fd| *fd > 2)
            .collect();
        for fd in held {
            self.open_files.remove_fd(fd);
        }
        self.jobs.wait_for_jobs_inside_the_shell().await;
    }

    /// Turns the restricted shell's limits on, for good (`set -r`, `cash -r`), as Bash's do:
    /// `SHELL`, `PATH`, `HISTFILE`, `ENV` and `BASH_ENV` become read only, declared unset
    /// where they are not set. What else is refused is said where it is tried.
    pub fn make_restricted(&mut self) {
        self.options.restricted = true;
        for name in ["SHELL", "PATH", "HISTFILE", "ENV", "BASH_ENV"] {
            if let Some((_, var)) = self.env.get_mut(name) {
                var.set_readonly();
            } else {
                let mut var = crate::ShellVariable::new(crate::ShellValue::Unset(
                    crate::variables::ShellValueUnsetType::Untyped,
                ));
                var.set_readonly();
                let _ = self.env.set_global(name, var);
            }
        }
    }

    /// Whether the restricted shell's limits are on (`set -r`).
    pub const fn restricted(&self) -> bool {
        self.options.restricted
    }

    /// A copy's number of its own, its `$BASHPID` (`own_pid`); `None` for the shell itself.
    pub const fn own_pid(&self) -> Option<crate::sys::process::ProcessId> {
        self.own_pid
    }

    /// Counts this shell as a subshell one level deeper (`$BASH_SUBSHELL`), as a
    /// function pipeline stage and a background job are.
    pub(crate) const fn enter_subshell_level(&mut self) {
        self.subshell_level += 1;
    }

    /// Counts this shell as running a command or process substitution, one level deeper
    /// for the `set -x` prefix.
    pub(crate) const fn enter_substitution(&mut self) {
        self.trace_level += 1;
    }

    /// How many command and process substitutions and `eval`s deep this shell is, for
    /// the `set -x` prefix (`trace_level`).
    pub(crate) const fn trace_level(&self) -> usize {
        self.trace_level
    }

    /// Runs `command` as `eval` runs it: in this shell, one level deeper for the `set -x`
    /// prefix, as Bash's `eval` traces `++ echo ev`.
    ///
    /// # Errors
    ///
    /// Returns the error of running the command.
    pub async fn run_eval_string(
        &mut self,
        command: String,
        source_info: &crate::SourceInfo,
        params: &crate::ExecutionParameters,
    ) -> Result<crate::ExecutionResult, error::Error> {
        self.trace_level += 1;
        // A syntax error fails `eval` with 2 and the script goes on, where cash ended
        // it; in POSIX mode it ends the script, as an error in a special builtin does, but
        // for `command eval`, as in Bash.
        let whole = self.parse_string(command.as_str());
        let unspecial = self.take_unspecial_call();
        let fatal = self.options().posix_mode && !unspecial;
        let line = self
            .call_stack
            .current_frame()
            .and_then(crate::callstack::Frame::current_line)
            .unwrap_or(1);
        let origin = execution::TextOrigin::Eval { line };
        let whole = if self.agent_guard_looks_at_eval() {
            match self.agent_guard(&command, whole, origin, source_info, params) {
                Ok(whole) => whole,
                Err(refused) => {
                    self.trace_level -= 1;
                    return Ok(refused);
                }
            }
        } else {
            whole
        };
        let nested = self.enter_nested_text();
        let result = self
            .run_text(
                command.as_bytes(),
                whole,
                origin,
                source_info,
                params,
                fatal,
            )
            .await;
        self.leave_nested_text(nested);
        self.trace_level -= 1;
        result
    }

    /// Keeps POSIX mode and `POSIXLY_CORRECT` together, as Bash does: the variable set turns
    /// the mode on and unset turns it off, and the mode turned on (`set -o posix`) sets it
    /// to `y` and turned off unsets it. Bash does it as either changes; cash looks before
    /// each simple command, and at the start, where a `POSIXLY_CORRECT` handed down turns the
    /// mode on and the mode asked for sets it. Neither followed the other.
    ///
    /// While neither changed, the look is a flag the environment keeps
    /// ([`env::ShellEnvironment::take_posixly_touched`]); it was two case-blind lookups
    /// before every command, each making a folded copy of the name.
    pub(crate) fn follow_posixly_correct(&mut self) {
        let set = |shell: &Self| {
            shell
                .env
                .get("POSIXLY_CORRECT")
                .is_some_and(|(_, var)| var.value().is_set())
        };
        let (was_set, was_on) = self.posix_seen;
        if !self.env.take_posixly_touched() && self.options.posix_mode == was_on {
            return;
        }
        let now_set = set(self);
        if now_set != was_set {
            if self.options.posix_mode != now_set {
                self.options.set_posix_mode(now_set);
            }
        } else if self.options.posix_mode != was_on {
            if self.options.posix_mode {
                let _ = self
                    .env
                    .set_global("POSIXLY_CORRECT", crate::variables::ShellVariable::new("y"));
            } else {
                let _ = self.env.unset("POSIXLY_CORRECT");
            }
        }
        self.posix_seen = (set(self), self.options.posix_mode);
    }

    /// [`Self::follow_posixly_correct`] at the start: a `POSIXLY_CORRECT` handed down turns
    /// POSIX mode on, its value kept; else the mode asked for sets it to `y`.
    pub(crate) fn start_following_posixly_correct(&mut self) {
        if self.env.get("POSIXLY_CORRECT").is_some() {
            self.options.set_posix_mode(true);
            self.posix_seen = (true, true);
        } else {
            self.posix_seen = (false, false);
            self.follow_posixly_correct();
        }
    }

    /// Notes that the builtin running now said an error that ends a shell that is not
    /// interactive when a special builtin says it in POSIX mode, as Bash's do: a usage
    /// error, `unset` of a read-only or a bad name, `readonly` and `export` of a bad name,
    /// `return` outside a function. Run through `command`, or not special, it only fails.
    pub const fn note_special_builtin_error(&mut self) {
        self.special_builtin_error = true;
    }

    /// Takes the note of [`Self::note_special_builtin_error`].
    pub(crate) const fn take_special_builtin_error(&mut self) -> bool {
        std::mem::replace(&mut self.special_builtin_error, false)
    }

    /// Notes whether the builtin starting now was run through `command`.
    pub(crate) const fn note_unspecial_call(&mut self, unspecial: bool) {
        self.unspecial_call = unspecial;
    }

    /// Whether the builtin starting now was run through `command`, taken: `eval` asks as it
    /// starts, for whether a syntax error in its text ends the shell in POSIX mode.
    pub(crate) const fn take_unspecial_call(&mut self) -> bool {
        std::mem::replace(&mut self.unspecial_call, false)
    }

    /// Whether a fatal expansion error (`${u:?}`, an unset variable under `set -u`) ends
    /// this shell with 1 rather than 127; see `Error::into_result`.
    pub(crate) const fn catches_fatal_errors(&self) -> bool {
        self.catches_fatal_errors
    }

    /// Increments the interactive line offset in the shell by the indicated number
    /// of lines.
    ///
    /// # Arguments
    ///
    /// * `delta` - The number of lines to increment the current line offset by.
    pub fn increment_interactive_line_offset(&mut self, delta: usize) {
        self.call_stack.increment_current_line_offset(delta);
    }

    /// Names the simple command about to run, as written (`$BASH_COMMAND`). Not while
    /// a trap's handler runs: as in Bash, `$BASH_COMMAND` there is the command the trap
    /// came at, which a DEBUG trap prints (it printed its own `echo`).
    /// Turns dotglob on or off as Bash does when `GLOBIGNORE` changes: on once it holds
    /// patterns, off once it is unset; set but empty, it leaves dotglob as it was.
    ///
    /// Bash does it as the variable is assigned. cash has no hook from a variable to an
    /// option, so it does it where it shows: before a word is globbed, and when `shopt`
    /// reads the options. A dotglob turned off by hand stays off until `GLOBIGNORE`
    /// changes again, and a `GLOBIGNORE` set and unset between two looks is not seen.
    pub fn follow_globignore(&mut self) {
        let now = self
            .env_str("GLOBIGNORE")
            .map(|value| value.split(':').any(|pattern| !pattern.is_empty()));
        if now == self.globignore_seen {
            return;
        }
        match now {
            Some(true) => self.options.glob_matches_dotfiles = true,
            None => self.options.glob_matches_dotfiles = false,
            Some(false) => {}
        }
        self.globignore_seen = now;
    }

    pub(crate) fn set_current_command(&mut self, text: std::sync::Arc<str>) {
        if !self.call_stack().is_any_trap_active() {
            self.current_command = Some(text);
        }
    }

    /// Updates the currently executing command in the shell.
    pub fn set_current_cmd(&mut self, cmd: &impl cash_parser::ast::Node) {
        self.call_stack
            .set_current_pos(cmd.location().map(|span| span.start));
    }

    /// Updates the `$_` shell variable (last-argument of the previous simple
    /// command).
    ///
    /// Passes `Some(last_arg)` to record the last argument of the just-executed
    /// command, or `None` to clear `$_` (used for assignment-only statements,
    /// which bash treats as having no "last argument").
    ///
    /// The update is applied in-place so that attributes on `_` (notably
    /// `readonly`) are preserved: attempting to update a readonly `_` is a
    /// silent no-op, matching bash's observable stdout behavior.
    pub(crate) fn update_last_arg_variable(&mut self, last_arg: Option<String>) {
        // Bash refuses to update a readonly `_`, emitting an error to stderr
        // on each attempt. We silently skip the update here — the observable
        // stdout effect ($_ stays unchanged) matches bash; the missing stderr
        // diagnostics are harmless.
        if self
            .env
            .get_using_policy("_", crate::env::EnvironmentLookup::Anywhere)
            .is_some_and(|v| v.is_readonly())
        {
            return;
        }

        // Replace the variable entirely (fresh, non-exported). This matches
        // bash, which never exports `_` — even under `set -a` — and always
        // clears any previously-set attributes (except readonly, handled
        // above).
        let value = last_arg.unwrap_or_default();
        let _ = self
            .env
            .set_global("_", crate::variables::ShellVariable::new(value));
    }

    /// Captures the state the last command left behind; see [`SavedCommandStatus`].
    pub fn save_command_status(&self) -> SavedCommandStatus {
        SavedCommandStatus {
            exit_status: self.last_exit_status,
            exit_status_change_count: self.last_exit_status_change_count,
            pipeline_statuses: self.last_pipeline_statuses.clone(),
            last_arg: self.env_str("_").map(|value| value.into_owned()),
        }
    }

    /// Reapplies a snapshot, exit-status change counter included. Consumes it; `clone` it to
    /// put the same one back more than once, e.g. between successive hook functions.
    ///
    /// # Arguments
    ///
    /// * `saved` - The snapshot to restore.
    pub fn restore_command_status(&mut self, saved: SavedCommandStatus) {
        self.last_pipeline_statuses = saved.pipeline_statuses;
        // Assigned directly rather than through `set_last_exit_status`, which would bump
        // the change counter we're about to put back.
        self.last_exit_status = saved.exit_status;
        self.last_exit_status_change_count = saved.exit_status_change_count;
        match saved.last_arg {
            Some(last_arg) => self.update_last_arg_variable(Some(last_arg)),
            // `_` was unset when the snapshot was taken, so put it back that way. Unsetting
            // a readonly `_` fails; ignore that, as `update_last_arg_variable` does.
            None => _ = self.env.unset("_"),
        }
    }

    /// Applies errexit semantics to a result if enabled and appropriate.
    /// This should be called at "statement boundaries" where errexit should be checked.
    ///
    /// # Arguments
    ///
    /// * `result` - The execution result to potentially modify.
    pub const fn apply_errexit_if_enabled(&self, result: &mut ExecutionResult) {
        if self.options.exit_on_nonzero_command_exit
            && !result.is_success()
            && result.is_normal_flow()
        {
            result.next_control_flow = ExecutionControlFlow::ExitShell;
        }
    }

    /// Returns the keywords that are reserved by the shell.
    pub(crate) fn get_keywords(&self) -> impl IntoIterator<Item = &str> {
        let set = if self.options.sh_mode {
            &*keywords::SH_MODE_KEYWORDS
        } else {
            &*keywords::KEYWORDS
        };
        keywords::ORDER
            .into_iter()
            .filter(move |keyword| set.contains(keyword))
    }

    /// Checks if the given string is a keyword reserved in this shell.
    ///
    /// # Arguments
    ///
    /// * `s` - The string to check.
    pub fn is_keyword(&self, s: &str) -> bool {
        if self.options.sh_mode {
            keywords::SH_MODE_KEYWORDS.contains(s)
        } else {
            keywords::KEYWORDS.contains(s)
        }
    }

    /// Whether the last pipeline failed where `set -e` does not act (`failure_ignored_by_errexit`).
    pub(crate) const fn failure_ignored_by_errexit(&self) -> bool {
        self.failure_ignored_by_errexit
    }

    /// `$?` as it was when the running `EXIT` trap started, if one runs: what `exit` with
    /// no status exits with there.
    pub const fn status_before_exit_trap(&self) -> Option<u8> {
        self.status_before_exit_trap
    }

    /// Records whether the pipeline that just ended failed where `set -e` does not act.
    pub(crate) const fn note_failure_ignored_by_errexit(&mut self, ignored: bool) {
        self.failure_ignored_by_errexit = ignored;
    }

    /// Records `$?` as `return` finds it, for the `RETURN` trap to see.
    pub const fn note_status_before_return(&mut self) {
        self.status_before_return = Some(self.last_exit_status);
    }

    /// Takes what [`Self::note_status_before_return`] recorded, when a function or sourced
    /// file ends.
    pub(crate) const fn take_status_before_return(&mut self) -> Option<u8> {
        self.status_before_return.take()
    }

    pub(crate) const fn last_exit_status_change_count(&self) -> usize {
        self.last_exit_status_change_count
    }

    /// Returns the abbreviations `abbr` defined, which the line editor expands.
    pub const fn abbreviations(&self) -> &crate::abbreviations::Abbreviations {
        &self.abbreviations
    }

    /// Returns a mutable reference to the shell's abbreviations.
    pub const fn abbreviations_mut(&mut self) -> &mut crate::abbreviations::Abbreviations {
        &mut self.abbreviations
    }

    /// The history list, made when there is none: Bash keeps one whether history is on or
    /// not, so `history -s` adds to it and `history` and `fc -l` list it in a script.
    /// Lines are recorded in it only while history is on ([`Self::history_mut`]).
    pub fn history_list_mut(&mut self) -> &mut crate::history::History {
        self.history
            .get_or_insert_with(crate::history::History::default)
    }

    /// Whether a `${ cmd; }` substitution is running, which `return` may end.
    pub const fn in_current_shell_substitution(&self) -> bool {
        self.current_shell_substitutions > 0
    }

    /// Notes a `${ cmd; }` substitution starting (`true`) or ending.
    pub(crate) const fn note_current_shell_substitution(&mut self, starting: bool) {
        if starting {
            self.current_shell_substitutions += 1;
        } else {
            self.current_shell_substitutions = self.current_shell_substitutions.saturating_sub(1);
        }
    }

    /// How many loops the running command is inside, which `break` and `continue` may
    /// leave; none in a function, until it starts a loop of its own, as in Bash.
    pub const fn loop_depth(&self) -> usize {
        self.loop_depth
    }

    /// Sets how many loops the running command is inside: a loop adds itself while it
    /// runs, and a function or a `( … )` subshell starts from none.
    pub(crate) const fn set_loop_depth(&mut self, depth: usize) {
        self.loop_depth = depth;
    }

    /// Notes that a compound command failed on a redirection of its own.
    pub(crate) const fn note_compound_redirection_failed(&mut self) {
        self.compound_redirection_failed = true;
    }

    /// Whether the compound command just run failed on a redirection of its own, which
    /// it forgets.
    pub(crate) const fn take_compound_redirection_failed(&mut self) -> bool {
        std::mem::replace(&mut self.compound_redirection_failed, false)
    }
}

/// Snapshot of the state the last command left behind: `$?`, `PIPESTATUS`, and `$_`.
///
/// Take one with [`Shell::save_command_status`] and put it back with
/// [`Shell::restore_command_status`] around anything the user didn't type -- a shell hook,
/// `PROMPT_COMMAND`, prompt expansion -- so it stays invisible to the next command.
#[derive(Clone, Debug)]
pub struct SavedCommandStatus {
    exit_status: u8,
    exit_status_change_count: usize,
    pipeline_statuses: Vec<u8>,
    last_arg: Option<String>,
}

#[inherent::inherent]
impl<SE: extensions::ShellExtensions> ShellState for Shell<SE> {
    /// Returns whether or not this shell is a subshell.
    pub fn is_subshell(&self) -> bool {
        self.depth > 0
    }

    /// `$BASHPID`: the process id, or a copy's number of its own (`own_pid`).
    pub fn bashpid(&self) -> i64 {
        self.own_pid
            .map_or_else(|| i64::from(std::process::id()), i64::from)
    }

    /// Returns the last "SECONDS" captured time.
    pub fn last_stopwatch_time(&self) -> std::time::SystemTime {
        self.last_stopwatch_time
    }

    /// Returns the last "SECONDS" offset requested.
    pub fn last_stopwatch_offset(&self) -> i64 {
        self.last_stopwatch_offset
    }

    /// Resets Bash's `SECONDS` stopwatch to the assigned signed value.
    pub fn set_stopwatch_seconds(&mut self, seconds: i64) {
        self.last_stopwatch_time = std::time::SystemTime::now();
        self.last_stopwatch_offset = seconds;
    }

    /// The next `$RANDOM`, from 0 to 32767.
    pub fn next_random(&self) -> u16 {
        self.random.next()
    }

    /// Seeds `$RANDOM`, as an assignment to it does.
    pub fn seed_random(&self, seed: u64) {
        self.random.seed(seed);
    }

    /// The simple command running or about to run, as written (`$BASH_COMMAND`).
    pub fn current_command(&self) -> Option<std::sync::Arc<str>> {
        self.current_command.clone()
    }

    /// Returns the shell environment containing variables.
    pub fn env(&self) -> &ShellEnvironment {
        &self.env
    }

    /// Returns a mutable reference to the shell environment.
    pub fn env_mut(&mut self) -> &mut ShellEnvironment {
        // `set -a` as the option stands now: the environment marks what is assigned
        // through it for export. It never heard of the option, and `read`, `printf -v`,
        // `for`, `getopts` and `${x:=v}` exported nothing under `set -a`.
        self.env
            .set_export_on_assignment(self.options.export_variables_on_modification);
        &mut self.env
    }

    /// Returns the shell's runtime options.
    pub fn options(&self) -> &RuntimeOptions {
        &self.options
    }

    /// Returns a mutable reference to the shell's runtime options.
    pub fn options_mut(&mut self) -> &mut RuntimeOptions {
        &mut self.options
    }

    /// Returns the shell's aliases.
    pub fn aliases(&self) -> &std::collections::BTreeMap<String, String> {
        self.aliases.names()
    }

    /// Returns a mutable reference to the shell's aliases.
    pub fn aliases_mut(&mut self) -> &mut std::collections::BTreeMap<String, String> {
        self.aliases.names_mut()
    }

    /// Returns the shell's job manager.
    pub fn jobs(&self) -> &jobs::JobManager {
        &self.jobs
    }

    /// Returns a mutable reference to the shell's job manager.
    pub fn jobs_mut(&mut self) -> &mut jobs::JobManager {
        &mut self.jobs
    }

    /// Returns the shell's trap handler configuration.
    pub fn traps(&self) -> &crate::traps::TrapHandlerConfig {
        &self.traps
    }

    /// Returns a mutable reference to the shell's trap handler configuration.
    pub fn traps_mut(&mut self) -> &mut crate::traps::TrapHandlerConfig {
        &mut self.traps
    }

    /// Returns the shell's directory stack.
    pub fn directory_stack(&self) -> &[PathBuf] {
        &self.directory_stack
    }

    /// Returns a mutable reference to the shell's directory stack.
    pub fn directory_stack_mut(&mut self) -> &mut Vec<PathBuf> {
        &mut self.directory_stack
    }

    /// Returns the statuses of commands in the last pipeline.
    pub fn last_pipeline_statuses(&self) -> &[u8] {
        &self.last_pipeline_statuses
    }

    /// Returns a mutable reference to the statuses of commands in the last pipeline.
    pub fn last_pipeline_statuses_mut(&mut self) -> &mut Vec<u8> {
        &mut self.last_pipeline_statuses
    }

    /// Returns the shell's program location cache.
    pub fn program_location_cache(&self) -> &pathcache::PathCache {
        &self.program_location_cache
    }

    /// Returns a mutable reference to the shell's program location cache.
    pub fn program_location_cache_mut(&mut self) -> &mut pathcache::PathCache {
        &mut self.program_location_cache
    }

    /// Returns the shell's completion configuration.
    pub fn completion_config(&self) -> &crate::completion::Config {
        &self.completion_config
    }

    /// Returns a mutable reference to the shell's completion configuration.
    pub fn completion_config_mut(&mut self) -> &mut crate::completion::Config {
        &mut self.completion_config
    }

    /// Returns the shell's open files.
    pub fn open_files(&self) -> &openfiles::OpenFiles {
        &self.open_files
    }

    /// Returns a mutable reference to the shell's open files.
    pub fn open_files_mut(&mut self) -> &mut openfiles::OpenFiles {
        &mut self.open_files
    }

    /// Returns the *current* name of the shell ($0).
    /// Influenced by the current call stack.
    pub fn current_shell_name(&self) -> Option<Cow<'_, str>> {
        // `BASH_ARGV0=name` renames `$0` from then on, a running script's name too.
        if let Some(renamed) = &self.renamed_zero {
            return Some(renamed.as_str().into());
        }
        for frame in self.call_stack.iter() {
            // Executed scripts shadow the shell name.
            if frame.frame_type.is_run_script() {
                return Some(frame.frame_type.name());
            }
        }

        self.name.as_deref().map(|name| name.into())
    }

    /// Returns the current subshell depth; 0 is returned if this shell is not a subshell.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// `$BASH_SUBSHELL` (`subshell_level`).
    pub fn subshell_level(&self) -> usize {
        self.subshell_level
    }

    /// Returns the call stack for the shell.
    pub fn positional_args(&self) -> &[String] {
        self.current_shell_args()
    }

    /// Returns the call stack for the shell.
    pub fn call_stack(&self) -> &crate::callstack::CallStack {
        &self.call_stack
    }

    /// Returns the shell's history, if it exists.
    pub fn history(&self) -> Option<&crate::history::History> {
        self.history.as_ref()
    }

    /// Returns a mutable reference to the shell's history, if it exists.
    pub fn history_mut(&mut self) -> Option<&mut crate::history::History> {
        if self.options.enable_command_history && self.history.is_none() {
            self.history = Some(crate::history::History::default());
        }
        self.history.as_mut()
    }

    /// Returns the shell's official version string (if available).
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Returns the exit status of the last command executed in this shell.
    pub fn last_exit_status(&self) -> u8 {
        self.last_exit_status
    }

    /// Updates the last exit status, bumping `last_exit_status_change_count`. To *restore* a
    /// status rather than set one, use [`Self::restore_command_status`], which puts the
    /// counter back too.
    pub fn set_last_exit_status(&mut self, status: u8) {
        self.last_exit_status = status;
        self.last_exit_status_change_count += 1;
    }

    /// Returns the key bindings helper for the shell.
    pub fn key_bindings(&self) -> Option<&KeyBindingsHelper> {
        self.key_bindings.as_ref()
    }

    /// Sets the key bindings helper for the shell.
    pub fn set_key_bindings(&mut self, key_bindings: Option<KeyBindingsHelper>) {
        self.key_bindings = key_bindings;
    }

    /// Returns the shell's current working directory.
    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }

    /// Whether `$PWD` spells the working directory, a drive's root, as `/` (D83).
    pub fn at_slash(&self) -> bool {
        self.at_slash
    }

    /// Where the shell is, as it shows it: `$PWD`, `pwd`, the prompt's `\w`. Only the
    /// spelling: `$OLDPWD`, `dirs` and the directory history keep the directory itself,
    /// as `/` (D83) is the root of whichever drive the shell is on.
    pub fn shown_working_dir(&self) -> String {
        if self.at_slash {
            String::from("/")
        } else {
            self.shown_path(&self.working_dir)
        }
    }

    /// `path` as the shell shows it to a script: `C:/dir`, or under `unixpaths` `/c/dir`
    /// (D82). Every path shown goes through here, to `crate::spelling`.
    pub fn shown_path(&self, path: &Path) -> String {
        crate::spelling::shown(self.options.unix_paths, path)
    }

    /// Returns a mutable reference to the shell's current working directory.
    /// This is only accessible within the crate.
    pub(crate) fn working_dir_mut(&mut self) -> &mut PathBuf {
        &mut self.working_dir
    }

    /// Returns the product display name for this shell.
    pub fn product_display_str(&self) -> Option<&str> {
        self.product_display_str.as_deref()
    }
}

#[cfg(feature = "serde")]
fn default_error_formatter<EF: extensions::ErrorFormatter>() -> EF {
    EF::default()
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn, reason = "assertions in a fallible test")]
mod tests {
    use super::*;

    /// `$_` round-trips through a snapshot, unset included, so an embedder that saves before
    /// running commands of its own gets back exactly what was there -- not an empty string.
    /// (The interactive loop can't reach the unset case: every command resets `$_`.)
    #[tokio::test]
    async fn saved_command_status_round_trips_last_arg() -> Result<(), error::Error> {
        let mut shell = Shell::builder()
            .profile(ProfileLoadBehavior::Skip)
            .rc(RcLoadBehavior::Skip)
            .build()
            .await?;

        shell.update_last_arg_variable(Some(String::from("saved")));
        let with_value = shell.save_command_status();

        shell.env.unset("_")?;
        let while_unset = shell.save_command_status();

        shell.restore_command_status(with_value);
        assert_eq!(shell.env_str("_").as_deref(), Some("saved"));

        shell.restore_command_status(while_unset);
        assert_eq!(shell.env_str("_"), None);

        Ok(())
    }

    #[tokio::test]
    async fn unset_env_str_contract_is_independent_of_ifs_default() -> Result<(), error::Error> {
        let mut shell = Shell::builder()
            .profile(ProfileLoadBehavior::Skip)
            .rc(RcLoadBehavior::Skip)
            .build()
            .await?;

        shell.env.set_global(
            "IFS",
            crate::ShellVariable::new(crate::ShellValue::Unset(
                crate::variables::ShellValueUnsetType::Untyped,
            )),
        )?;
        assert_eq!(shell.env_str("IFS").as_deref(), Some(""));
        assert_eq!(shell.ifs(), " \t\n");

        shell.env.set_global("IFS", crate::ShellVariable::new(""))?;
        assert_eq!(shell.env_str("IFS").as_deref(), Some(""));
        assert_eq!(shell.ifs(), "");

        Ok(())
    }
}
