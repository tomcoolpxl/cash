//! `cash --claude-code` and `--remove-claude-code`: `CLAUDE_CODE_GIT_BASH_PATH` in Claude
//! Code's settings file, set to cash's `agent\bash.exe` and taken out again. Each test has a
//! copy of the test's `cash.exe`, a home, a `CLAUDE_CONFIG_DIR` and a user environment key
//! of its own, so nothing of the developer's is read or written.
#![allow(
    clippy::tests_outside_test_module,
    clippy::unwrap_used,
    reason = "an integration test is outside a test module by construction, and a failed \
              assumption in a test should abort it loudly"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::common::CASH;

/// A copy of the test's `cash.exe` in a directory of its own, so the link is to the copy,
/// with a home and a settings directory beside it; deleted when dropped.
struct Setup {
    dir: PathBuf,
    exe: PathBuf,
}

impl Setup {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("claude-code")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let exe = dir.join("cash.exe");
        std::fs::copy(CASH, &exe).unwrap();
        Self { dir, exe }
    }

    /// Where `CLAUDE_CONFIG_DIR` points; not made.
    fn config(&self) -> PathBuf {
        self.dir.join("config")
    }

    fn settings(&self) -> PathBuf {
        self.config().join("settings.json")
    }

    /// The link's path as it is written, JSON-escaped.
    fn link_json(&self) -> String {
        let link = std::fs::canonicalize(&self.dir)
            .unwrap()
            .join("agent")
            .join("bash.exe");
        let text = link.to_string_lossy().replace('/', "\\");
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned();
        format!("\"{}\"", text.replace('\\', "\\\\"))
    }

    /// `cash ARGS`, with no `claude` on `PATH` and the detection left to the machine.
    fn run(&self, args: &[&str]) -> Output {
        let home = self.dir.join("home");
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        Command::new(&self.exe)
            .args(args)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("CLAUDE_CONFIG_DIR", self.config())
            .env("PATH", format!(r"{system}\System32"))
            .env("CASH_NO_OFFER", "1")
            .env(
                "CASH_USER_ENVIRONMENT_KEY",
                format!(r"Software\cash-test-claude-code-{}", std::process::id()),
            )
            .env_remove("CASH_CLAUDE_CODE_DETECTED")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

#[test]
fn the_setting_is_written_once_and_taken_out_again() {
    let setup = Setup::new("write");
    let made = setup.run(&["--claude-code"]);
    let stdout = text(&made.stdout);
    assert!(made.status.success(), "{}", text(&made.stderr));
    assert!(
        stdout.contains(r"\agent\bash.exe and sh.exe made, links"),
        "{stdout}"
    );
    assert!(
        stdout.contains("settings.json written: Claude Code runs"),
        "{stdout}"
    );
    let written = std::fs::read_to_string(setup.settings()).unwrap();
    assert_eq!(
        written.to_lowercase(),
        format!(
            "{{\n  \"env\": {{\n    \"CLAUDE_CODE_GIT_BASH_PATH\": {}\n  }}\n}}\n",
            setup.link_json()
        )
        .to_lowercase()
    );

    // Again: nothing changes.
    let again = setup.run(&["--claude-code"]);
    assert!(again.status.success());
    assert!(
        text(&again.stdout).contains("as its Bash already"),
        "{}",
        text(&again.stdout)
    );
    assert_eq!(std::fs::read_to_string(setup.settings()).unwrap(), written);

    let removed = setup.run(&["--remove-claude-code"]);
    assert!(removed.status.success(), "{}", text(&removed.stderr));
    assert!(
        text(&removed.stdout).contains("CLAUDE_CODE_GIT_BASH_PATH removed"),
        "{}",
        text(&removed.stdout)
    );
    assert_eq!(std::fs::read_to_string(setup.settings()).unwrap(), "{}\n");

    let nothing = setup.run(&["--remove-claude-code"]);
    assert!(nothing.status.success());
    assert!(
        text(&nothing.stdout).contains("no CLAUDE_CODE_GIT_BASH_PATH to remove"),
        "{}",
        text(&nothing.stdout)
    );
}

const GIT_BASH_SETTINGS: &str = "{\r\n  \"model\": \"opus\",\r\n  \"env\": {\r\n    \
                                 \"CLAUDE_CODE_GIT_BASH_PATH\": \"C:\\\\Program Files\\\\Git\\\\bin\\\\bash.exe\",\r\n    \
                                 \"FOO\": \"1\"\r\n  }\r\n}\r\n";

#[test]
fn git_bash_is_replaced_and_named_and_remove_leaves_it() {
    let setup = Setup::new("replace");
    std::fs::create_dir_all(setup.config()).unwrap();

    // Remove takes out only a cash link.
    std::fs::write(setup.settings(), GIT_BASH_SETTINGS).unwrap();
    let left = setup.run(&["--remove-claude-code"]);
    assert!(left.status.success());
    assert!(
        text(&left.stdout).contains(r"is C:\Program Files\Git\bin\bash.exe, not a cash link"),
        "{}",
        text(&left.stdout)
    );
    assert_eq!(
        std::fs::read_to_string(setup.settings()).unwrap(),
        GIT_BASH_SETTINGS
    );

    let out = setup.run(&["--claude-code"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains(r"in place of C:\Program Files\Git\bin\bash.exe"),
        "{}",
        text(&out.stdout)
    );
    let after = std::fs::read_to_string(setup.settings()).unwrap();
    let expected = GIT_BASH_SETTINGS.replace(
        "\"C:\\\\Program Files\\\\Git\\\\bin\\\\bash.exe\"",
        &setup.link_json(),
    );
    assert_eq!(after.to_lowercase(), expected.to_lowercase());
}

#[test]
fn a_file_that_is_not_strict_json_is_refused() {
    let setup = Setup::new("refuse");
    std::fs::create_dir_all(setup.config()).unwrap();
    let broken = "{\n  // mine\n  \"model\": \"opus\",\n}\n";
    std::fs::write(setup.settings(), broken).unwrap();
    let out = setup.run(&["--claude-code"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("is not strict JSON (a comment on line 2); nothing changed"),
        "{stderr}"
    );
    assert!(
        stderr.contains("  \"env\": { \"CLAUDE_CODE_GIT_BASH_PATH\": "),
        "{stderr}"
    );
    assert_eq!(std::fs::read_to_string(setup.settings()).unwrap(), broken);

    let wrong = setup.run(&["--claude-code", "now"]);
    assert_eq!(wrong.status.code(), Some(2));
}

#[test]
fn if_installed_writes_only_where_claude_code_is() {
    let setup = Setup::new("if-installed");
    // No settings directory, no `claude` on PATH, none in the home: nothing at all.
    let out = setup.run(&["--claude-code", "--if-installed"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    assert!(!setup.config().exists());
    assert!(!setup.dir.join("agent").exists());

    // The settings directory there: Claude Code is, and the setting is written.
    std::fs::create_dir_all(setup.config()).unwrap();
    let out = setup.run(&["--claude-code", "--if-installed"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let written = std::fs::read_to_string(setup.settings()).unwrap();
    assert!(
        written
            .to_lowercase()
            .contains(&setup.link_json().to_lowercase()),
        "{written}"
    );
}
