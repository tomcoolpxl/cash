//! `coolfetch` — the banner, and the reason it is cash's rather than a script's.
//!
//! `neofetch` and its descendants must identify any system, so on Windows they spawn
//! `wmic`, `reg`, `uname` and `df` to find out what they are running on. cash already
//! holds every one of those numbers: the memory figures are `top`'s, the process count is
//! `ps`'s, the account is the one `id` reports, the machine's name is `$HOSTNAME`'s. So
//! this spawns nothing, and the tests below are really asking one question — do the
//! banner and the rest of the shell agree about the machine they are on?

#![allow(
    clippy::tests_outside_test_module,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::needless_raw_string_hashes,
    reason = "an integration test is outside a test module by construction, and a \
              failed assumption in a test should abort it loudly rather than be \
              threaded back through a Result. Shell snippets are spelled with hashes \
              throughout, including where they are not strictly needed, because \
              alternating the two forms by accident of content reads worse."
)]

use std::path::Path;
use std::time::Duration;

use cash_win32::conpty::ConPtySession;
use cash_win32::vtscreen::Screen;

use crate::common::{CASH, Scratch, cash_command, run as cash, with_isolated_environment};

/// The picture is a sixel: a device control string, from this introducer to a string
/// terminator.
const PICTURE: &str = "\x1bP";

/// The value of one labelled line, e.g. `OS`.
fn field(stdout: &str, label: &str) -> String {
    stdout
        .lines()
        .find_map(|line| {
            let (_, rest) = line
                .split_once(&std::format!("{label}: "))
                .or_else(|| line.split_once(&std::format!("{label}=")))?;
            Some(rest.trim().to_string())
        })
        .unwrap_or_default()
}

#[test]
fn it_is_a_builtin() {
    let out = cash("type coolfetch");
    assert!(
        out.stdout.contains("shell builtin"),
        "coolfetch is not the builtin: {} {}",
        out.stdout,
        out.stderr
    );
}

#[test]
fn it_names_the_account_and_the_machine_the_shell_does() {
    // The first line is `user@host`, and both halves have to be the ones the rest of the
    // shell reports — a banner disagreeing with `id` and `$HOSTNAME` about where it is
    // running would be the §4 #20 problem all over again.
    let out = cash(r#"coolfetch --no-color --no-logo; echo "id=$(id -un)"; echo "host=$HOSTNAME""#);
    let first = out.stdout.lines().next().unwrap_or_default().to_string();
    let (user, host) = first.split_once('@').expect("a user@host line");

    let id = field(&out.stdout, "id");
    let hostname = field(&out.stdout, "host");

    assert!(
        id.ends_with(user),
        "the banner's account is not the shell's: [{user}] [{id}]"
    );
    assert_eq!(
        host, hostname,
        "the banner's machine is not the shell's: [{host}] [{hostname}]"
    );
}

#[test]
fn the_shell_line_carries_the_shells_own_version() {
    // The same version the shell publishes, rather than whichever crate the code happens
    // to live in.
    let out = cash(r#"coolfetch --no-color --no-logo; echo "ver=$CASH_VERSION""#);
    let shell = field(&out.stdout, "Shell");
    let version = field(&out.stdout, "ver");

    assert!(!version.is_empty(), "the shell publishes no version");
    assert!(
        shell.ends_with(&version),
        "the banner's version is not the shell's: [{shell}] [{version}]"
    );
}

#[test]
fn the_memory_line_reports_the_system_total_and_percentage() {
    let banner = cash("coolfetch --no-color --no-logo");
    let memory = field(&banner.stdout, "Memory");
    let total = memory.split('/').nth(1).expect("used / total");
    let mut parts = total.split_whitespace();
    let value: f64 = parts.next().unwrap().parse().unwrap();
    let scale = match parts.next().unwrap() {
        "TiB" => 1024f64.powi(4),
        "GiB" => 1024f64.powi(3),
        "MiB" => 1024f64.powi(2),
        unit => panic!("unexpected memory unit: {unit}"),
    };
    #[allow(clippy::cast_precision_loss)]
    let expected = cash_win32::process::total_physical_memory().unwrap() as f64;
    assert!(
        value.mul_add(scale, -expected).abs() <= scale * 0.005,
        "{memory}"
    );
    assert!(memory.ends_with("%)"), "{memory}");
}

#[test]
fn the_process_count_is_in_the_same_region_as_ps() {
    // Not equal: processes start and stop between two snapshots taken seconds apart. A
    // count off by hundreds would mean they are counting different things.
    let banner = cash("coolfetch --no-color --no-logo");
    let counted: i64 = field(&banner.stdout, "Processes").parse().unwrap_or(0);

    let from_ps: i64 = cash("ps -e | wc -l")
        .stdout
        .trim()
        .parse::<i64>()
        .unwrap_or(0)
        - 1;

    assert!(counted > 20, "only {counted} processes on a live machine");
    assert!(
        (counted - from_ps).abs() < 40,
        "coolfetch counted {counted} processes, ps counted {from_ps}"
    );
}

#[test]
fn no_logo_prints_only_the_facts() {
    let out = cash("coolfetch --no-color --no-logo");
    assert!(
        !out.stdout.contains('#'),
        "the logo survived --no-logo: {}",
        out.stdout
    );
    assert!(
        out.stdout.contains("OS: "),
        "the facts are missing: {}",
        out.stdout
    );
}

#[test]
fn lists_all_accessible_drives_regardless_of_working_directory() {
    // Asked as `coolfetch` asks them, so that a drive in trouble, a damaged floppy, holds
    // up neither: a drive that answers is listed by its size, one too slow by its name.
    let local: Vec<_> = cash_win32::sysinfo::logical_drives()
        .into_iter()
        .filter(|drive| {
            !cash_win32::sysinfo::is_network_drive(std::path::Path::new(&format!("{drive}/")))
        })
        .collect();
    let roots: Vec<_> = local
        .iter()
        .map(|drive| std::path::PathBuf::from(format!("{drive}/")))
        .collect();
    let answers = cash_win32::sysinfo::disk_usages(&roots, std::time::Duration::from_secs(2));
    let drives: Vec<_> = local
        .iter()
        .zip(&answers)
        .filter(|(_, answer)| **answer != cash_win32::sysinfo::DiskAnswer::Failed)
        .map(|(drive, _)| drive.clone())
        .collect();
    // Only a drive that answered is a working directory: starting in one that does not
    // would wait for it.
    let answered: Vec<_> = local
        .iter()
        .zip(&answers)
        .filter(|(_, answer)| matches!(answer, cash_win32::sysinfo::DiskAnswer::Usage { .. }))
        .map(|(drive, _)| drive.clone())
        .collect();
    assert!(!answered.is_empty(), "expected at least the system drive");

    for cwd in &answered {
        let out = cash_command()
            .current_dir(format!("{cwd}/"))
            .args(["-c", "coolfetch --no-color --no-logo"])
            .output()
            .expect("failed to run coolfetch from a drive root");
        assert!(out.status.success(), "{out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        for drive in &drives {
            let label = format!("Disk ({drive})");
            assert!(
                !field(&stdout, &label).is_empty(),
                "missing {drive} from {cwd}: {stdout}"
            );
            assert_eq!(stdout.matches(&format!("{label}: ")).count(), 1);
        }
    }
}

#[test]
fn no_color_emits_no_escape_sequences() {
    // And a pipe gets plain text either way, which is what makes the banner safe to
    // capture in a log.
    let out = cash("coolfetch --no-color | cat");
    assert!(
        !out.stdout.contains('\x1b'),
        "an escape sequence survived --no-color"
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
}

#[test]
fn every_line_is_filled_in() {
    // A `?` means a query failed rather than the machine being unusual — the whole point
    // is that these come from calls cash already makes successfully elsewhere.
    let out = cash("coolfetch --no-color --no-logo");
    for label in [
        "OS",
        "Kernel",
        "Uptime",
        "Shell",
        "Terminal",
        "CPU",
        "Memory",
        "Processes",
    ] {
        let value = field(&out.stdout, label);
        assert!(!value.is_empty(), "{label} is missing: {}", out.stdout);
        assert!(value != "?", "{label} could not be determined");
    }
}

#[test]
fn the_logo_sits_beside_os_to_the_first_disk_split_at_terminal() {
    // The layout the user drew: a 20-column gutter, the title and its rule clear of the
    // logo, the panes beside OS through the first disk, and a gap beside Terminal.
    let out = cash("coolfetch --no-color");
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(lines.len() >= 11, "{}", out.stdout);
    let pane = "  #######  #######  ";
    let blank = " ".repeat(20);
    for (row, line) in lines.iter().enumerate() {
        let art = if (2..=5).contains(&row) || (7..=10).contains(&row) {
            pane
        } else {
            blank.as_str()
        };
        assert!(line.starts_with(art), "row {row}: {line:?}");
        assert!(
            !line.get(20..).unwrap_or("").starts_with(' '),
            "row {row}: {line:?}"
        );
        assert_eq!(line.trim_end(), *line, "row {row} has trailing spaces");
    }
    assert!(
        lines[2].get(20..).unwrap_or("").starts_with("OS: "),
        "{}",
        out.stdout
    );
    assert!(
        lines[3]
            .get(20..)
            .unwrap_or("")
            .starts_with("Kernel: Windows_NT 10."),
        "{}",
        out.stdout
    );
    assert!(
        lines[6].get(20..).unwrap_or("").starts_with("Terminal: "),
        "{}",
        out.stdout
    );
}

/// No Terminal profile to read the cells' shape from, whatever the tests themselves run
/// in: the picture for Terminal's own spacing.
const NO_PROFILE: &str = "unset WT_PROFILE_ID";

/// What `coolfetch --logo=image` writes after `setup`: asked for by name, the picture goes
/// even down a pipe.
fn with_picture_after(setup: &str) -> String {
    let out = cash_command()
        .args([
            "-c",
            &std::format!("{setup}; coolfetch --logo=image --no-color"),
        ])
        .output()
        .expect("failed to run cash");
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn with_picture() -> String {
    with_picture_after(NO_PROFILE)
}

/// `output` with the picture swapped for `stand_in`: what a terminal does with the cursor
/// in its place.
fn picture_as(output: &str, stand_in: &str) -> String {
    let (before, rest) = output.split_once(PICTURE).expect("the picture");
    let (_, after) = rest.split_once("\x1b\\").expect("the end of the picture");
    std::format!("{before}{stand_in}{after}")
}

/// The picture covers 12 rows from row 1 and one column in, and 24 columns where cells
/// are twice as tall as wide, 29 where they are taller; the facts beside it start a
/// column clear of it.
const PICTURE_TOP: usize = 1;
const PICTURE_ROWS: usize = 12;
const BESIDE_PICTURE: usize = 26;
const BESIDE_WIDE_PICTURE: usize = 31;

/// `before` and then `output` on a terminal of `rows` rows, wide enough that no fact
/// wraps, a line feed going back to the first column as it does on the console. The
/// screen ignores the picture, as a terminal that cannot draw one does.
fn replay(before: &str, output: &str, rows: usize) -> Screen {
    let mut screen = Screen::new(200, rows);
    screen.feed(before.replace('\n', "\r\n").as_bytes());
    screen.feed(output.replace('\n', "\r\n").as_bytes());
    screen
}

/// Rows `rows` of `text` are blank where the picture goes, with a fact right after, in
/// column `beside`.
fn assert_clear_beside(text: &str, rows: std::ops::Range<usize>, beside: usize) {
    let lines: Vec<&str> = text.lines().collect();
    for row in rows {
        let line = lines.get(row).copied().unwrap_or("");
        assert!(
            line.get(..beside)
                .is_some_and(|logo| logo.trim().is_empty()),
            "row {row} is not clear for the picture: {line:?}\n{text}"
        );
        assert!(
            line.get(beside..)
                .is_some_and(|fact| !fact.starts_with(' ')),
            "row {row} has no fact in the facts' column: {line:?}\n{text}"
        );
    }
}

fn assert_clear_for_the_picture(text: &str, rows: std::ops::Range<usize>) {
    assert_clear_beside(text, rows, BESIDE_PICTURE);
}

#[test]
fn a_profile_with_taller_cells_gets_the_wider_picture() {
    // Terminal stretches a picture onto its cells, so the square one comes out a fifth
    // too narrow where a profile's line spacing makes them 2.4 times as tall as wide.
    // Here the profile says so in a settings file of its own; Consolas is on every
    // Windows.
    const GUID: &str = "{0caa0dad-35be-5f56-a8ff-afceeeaa6101}";
    let local = Scratch::new("coolfetch-cells");
    let state = local
        .join("Packages")
        .join("Microsoft.WindowsTerminal_8wekyb3d8bbwe")
        .join("LocalState");
    std::fs::create_dir_all(&state).unwrap();
    let settings = |cell_height: &str| {
        std::fs::write(
            state.join("settings.json"),
            std::format!(
                r#"{{ "profiles": {{ "list": [ {{ "guid": "{GUID}", "font": {{ "face": "Consolas"{cell_height} }} }} ] }} }}"#
            ),
        )
        .unwrap();
        with_picture_after(&std::format!(
            "WT_PROFILE_ID='{GUID}'; LOCALAPPDATA='{}'",
            local.as_script_path()
        ))
    };
    let taller = settings(r#", "cellHeight": "1.4""#);
    let own = settings("");

    assert!(taller.contains("q\"1;1;290;240"), "{:?}", taller.get(..200));
    assert_clear_beside(&replay("", &taller, 40).text(), 0..11, BESIDE_WIDE_PICTURE);
    assert!(own.contains("q\"1;1;240;240"), "{:?}", own.get(..200));
    assert_clear_beside(&replay("", &own, 40).text(), 0..11, BESIDE_PICTURE);
    assert!(with_picture().contains("q\"1;1;240;240"));
}

#[test]
fn the_picture_stands_left_of_the_facts() {
    // Drawn level with the title's rule, one column in; the facts in the rows they have
    // beside the panes, and nothing written over the picture's cells.
    let output = with_picture();
    assert_eq!(output.matches(PICTURE).count(), 1, "{output:?}");
    let (before, _) = output.split_once(PICTURE).unwrap();
    assert_eq!(
        replay("", before, 40).cursor(),
        (PICTURE_TOP, 1),
        "where it is drawn"
    );

    let screen = replay("", &output, 40);
    let text = screen.text();
    assert_clear_for_the_picture(&text, 0..11);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[2]
            .get(BESIDE_PICTURE..)
            .unwrap_or("")
            .starts_with("OS: "),
        "{text}"
    );
    assert!(
        screen.cursor().0 >= PICTURE_TOP + PICTURE_ROWS,
        "the prompt would be on the picture"
    );
}

#[test]
fn the_facts_land_in_place_wherever_the_picture_leaves_the_cursor() {
    // Windows Terminal leaves the cursor on the picture's last row, and one that cannot
    // draw it leaves it where it was: the facts must not follow either.
    let output = with_picture();
    let dropped = replay("", &picture_as(&output, ""), 40).text();
    let moved = replay("", &picture_as(&output, "\x1b[11B\x1b[23C"), 40).text();
    assert_eq!(moved, dropped);
}

#[test]
fn at_the_bottom_of_the_window_the_picture_makes_room_first() {
    // Drawing a picture past the bottom scrolls the window mid-picture, and the facts
    // would come back to a row that has moved. So nothing above the banner may be
    // overwritten, and the picture's rows stay clear, with the picture standing in as the
    // line feeds it amounts to.
    let output = picture_as(&with_picture(), &"\n".repeat(PICTURE_ROWS - 1));
    let filler: Vec<String> = (0..30).map(|n| std::format!("filler {n}\n")).collect();
    let text = replay(&filler.concat(), &output, 25).text();
    let lines: Vec<&str> = text.lines().collect();
    let title = lines
        .iter()
        .position(|line| line.contains('@'))
        .expect("the title");
    assert_eq!(
        lines.get(title.wrapping_sub(1)),
        Some(&"filler 29"),
        "{text}"
    );
    assert_clear_for_the_picture(&text, title..title + 11);
    assert!(
        lines[title + 2]
            .get(BESIDE_PICTURE..)
            .unwrap_or("")
            .starts_with("OS: "),
        "{text}"
    );
}

#[test]
fn no_logo_wins_over_a_named_logo() {
    let out = cash("coolfetch --logo=image --no-logo --no-color");
    assert!(!out.stdout.contains('\x1b'), "{:?}", out.stdout);
    assert!(out.stdout.starts_with(|c: char| c != ' '), "{}", out.stdout);
}

/// A pseudo terminal with room for the picture and any machine's facts beside it.
const ROOMY: (i16, i16) = (200, 40);

/// What a pseudo terminal of `size` columns and rows shows once `script` has run in
/// cash, in `dir`.
fn on_a_terminal(script: &str, dir: Option<&Path>, size: (i16, i16)) -> String {
    let script = std::format!("{script}; echo coolfetch-finished");
    // `--no-config` and the environment, as `cash_command()` gives them.
    let mut session = with_isolated_environment(|env| {
        ConPtySession::start_sized(
            Path::new(CASH),
            &["--no-config", "-c", &script],
            Some(env),
            dir,
            size.0,
            size.1,
        )
    })
    .expect("start cash in a pseudo terminal");
    session
        .expect("coolfetch-finished", Duration::from_secs(20))
        .expect("the script finishes");
    session
        .settle(Duration::from_millis(200), Duration::from_secs(5))
        .expect("the screen settles");
    session.screen().text()
}

/// Windows Terminal, as `coolfetch` recognises it, in no profile it can read.
const IN_WINDOWS_TERMINAL: &str = "unset TERM_PROGRAM WT_PROFILE_ID; WT_SESSION=test";

#[test]
fn windows_terminal_gets_the_picture() {
    let text = on_a_terminal(
        &std::format!("{IN_WINDOWS_TERMINAL}; coolfetch"),
        None,
        ROOMY,
    );
    assert!(!text.contains('#'), "the panes are drawn:\n{text}");
    let title = text
        .lines()
        .position(|line| line.contains('@'))
        .expect("the title");
    assert_clear_for_the_picture(&text, title..title + 11);
}

#[test]
fn a_window_without_room_for_the_picture_gets_the_panes() {
    // Too narrow, and a fact would wrap onto the picture and erase what it landed on; too
    // short, and making room would scroll the picture's top away.
    for size in [(40, 40), (200, 12)] {
        let text = on_a_terminal(
            &std::format!("{IN_WINDOWS_TERMINAL}; coolfetch"),
            None,
            size,
        );
        assert!(text.contains("  #######  #######"), "{size:?}:\n{text}");
    }
}

#[test]
fn other_terminals_get_the_panes() {
    // VS Code's among them, when VS Code was started from Windows Terminal and
    // inherited its `$WT_SESSION`.
    for script in [
        "unset TERM_PROGRAM WT_SESSION; coolfetch",
        "TERM_PROGRAM=vscode; WT_SESSION=test; coolfetch",
    ] {
        let text = on_a_terminal(script, None, ROOMY);
        assert!(text.contains("  #######  #######"), "{script}:\n{text}");
    }
}

#[test]
fn a_redirected_banner_is_plain_text() {
    // The shell is on a terminal but the banner's output is a file: no colour, and the
    // panes rather than the picture.
    let dir = Scratch::new("coolfetch");
    on_a_terminal(
        &std::format!("{IN_WINDOWS_TERMINAL}; coolfetch > banner.txt"),
        Some(dir.path()),
        ROOMY,
    );
    let banner = std::fs::read_to_string(dir.join("banner.txt")).unwrap_or_default();
    assert!(!banner.contains('\x1b'), "{banner:?}");
    assert!(banner.contains("  #######  #######"), "{banner}");
}
