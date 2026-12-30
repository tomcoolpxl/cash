# Releasing Cash

Cash follows [Semantic Versioning 2.0.0](https://semver.org/):

- **MAJOR** (`X.0.0`): Incompatible API or breaking behavioral changes.
- **MINOR** (`0.X.0`): Backwards-compatible new features and capabilities.
- **PATCH** (`0.0.X`): Backwards-compatible bug fixes and optimizations.

---

## Workspace Versioning Architecture

The Cash project uses Cargo workspace package inheritance (`version.workspace = true`) to maintain a single unified version across all workspace crates:

- `cash` (CLI binary)
- `cash-win32`
- `cash-core`
- `cash-shell`
- `cash-parser`
- `cash-builtins`
- `cash-coreutils-builtins`
- `cash-interactive`
- `cash-sed`
- `cash-awk`
- `cash-bc`
- `cash-test-harness`
- `xtask`

The authoritative version is declared in the root [Cargo.toml](../Cargo.toml) under:

```toml
[workspace.package]
version = "X.Y.Z"
```

Internal workspace dependencies reference `{ workspace = true }`, guaranteeing version lockstep across all crates.

---

## Commit messages

Commit subjects follow [Conventional Commits](https://www.conventionalcommits.org/), because
the release notes are built from them:

```text
type(scope): description
```

| Type | Use it for | Release notes section |
| --- | --- | --- |
| `feat` | a new command, option or behaviour | Features |
| `fix` | a bug fix, including a behaviour brought in line with bash | Bug fixes |
| `perf` | a speed-up with no change in behaviour | Performance |
| `docs` | spec, roadmap, README and research documents | Documentation |
| `refactor` | restructuring with no change in behaviour | Refactoring |
| `test`, `ci`, `build`, `chore`, `style` | tests alone, workflows, the build, releases, formatting | Maintenance |

- The **scope** is optional and names the area: a builtin (`kill`, `cd`), a crate (`win32`,
  `parser`) or a subsystem (`completion`, `msys`). It shows in bold in the notes.
- The **description** is written for the reader of the release notes: what changed, as
  it will read there — `fix(kill): stop TERM from reaching every process on the console`.
  It is kept exactly as written, so start it lowercase unless it begins with a name.
- `!` before the colon (`feat(parser)!: …`) also lists the commit under **Breaking
  changes**; say what breaks in the body.
- A subject without a known type still appears, under **Other**. History from before
  this convention is mostly like that.

A commit taken back by a later one before a release would still be listed; put its hash
in [`.github/release-notes-skip.txt`](../.github/release-notes-skip.txt), with `#` and why,
and the notes leave it out.

A release that needs a few words of its own before the commits (what it is about, as
2.0.0 does) has them in `.github/release-notes/vX.Y.Z.md`; the notes open with that
file when it is there.

To preview the notes of the next release, before tagging:

```powershell
pwsh .github/scripts/release-notes.ps1 -Tag vNEXT -Out release-notes.md
```

---

## Release Process

### 1. Update Version
Edit the root `Cargo.toml` and increment the version string:

```toml
[workspace.package]
version = "0.9.2" # or target version
```

### 2. Update Lockfile and Verify Workspace
Run the checks CI runs, which also updates `Cargo.lock`:

```powershell
cargo deny check advisories
cargo xtask ci full
cargo xtask check lint --all-features
```

`cargo deny` (`cargo binstall cargo-deny`) fails on a crate RustSec lists or that was
yanked (`deny.toml`); `ci full` runs both lanes of tests (`.config/nextest.toml`) and
the doc tests. The release workflow runs CI's two lanes again on the
tag's commit before it builds anything (`release.yml` calls `ci.yml`).

`cargo xtask upstreams` shows the upstreams cash took in as crates of its own
(`upstreams.toml`) against what upstream has done since; an open `upstreams` issue,
which the weekly Upstreams workflow keeps, says the same. A release does not wait for
it, but a RustSec advisory listed there does.

Verify that cash reports the new version:

```powershell
cargo run --bin cash -- --version
```

### 3. Commit the Version Bump
```powershell
git add Cargo.toml Cargo.lock
git commit -m "chore(release): 0.9.2"
```

### 4. Create an Annotated Tag
Create an annotated Git tag matching the SemVer format `vX.Y.Z`:

```powershell
git tag -a v0.9.2 -m "cash 0.9.2"
```

### 5. Push to GitHub
Push both the commit and tag to GitHub:

```powershell
git push origin main
git push origin v0.9.2
```

### 6. Automated GitHub Release
When a tag matching `v*.*.*` is pushed, the [Release Workflow](../.github/workflows/release.yml) automatically:
1. Compiles the shipped binary with the fully optimized `dist` profile (`cargo build
   --profile dist --bin cash`: fat LTO, one codegen unit) and checks that it imports no C
   runtime DLL. The `release` profile, for local builds, trades a little speed for a much
   quicker build.
2. Measures it against [`perf-budget.toml`](../perf-budget.toml) with `cargo xtask perf`:
   its size, and cash's own start (the median of 30 `cash -c true` less that of a bare
   `cmd /c exit`). The figures go in the job's summary; a build over a limit stops the
   release. A release that needs more raises the limit in a commit of its own that says
   why. `cargo xtask perf --exe target/release/cash.exe` gives the same figures locally,
   for a less optimized build.
3. Bundles `cash.exe`, `README.md`, `LICENSE`, `NOTICE`, `licenses/` and
   `THIRD-PARTY-LICENSES.html` (written by `cargo about` from
   [`.github/about`](../.github/about)) into `cash-vX.Y.Z-x86_64-pc-windows-msvc.zip`.
4. Computes the SHA-256 checksum file.
5. Compiles the per-user installer, `cash-vX.Y.Z-setup.exe`, from the same files with
   Inno Setup ([`packaging/inno/cash.iss`](../packaging/inno/cash.iss)), with its own
   `.sha256`. It installs under `%LOCALAPPDATA%\Programs\cash\X.Y.Z` and runs
   `cash --install-finish`; `cash --update` on an installed cash fetches the next
   release's zip from the same page, so the zip's name must stay as it is.
6. Creates a new GitHub Release whose notes are the commits since the previous tag,
   grouped by type ([`.github/scripts/release-notes.ps1`](../.github/scripts/release-notes.ps1)),
   and attaches the zip, the installer and both checksums.

### 7. Scoop
Nothing to do. The bucket, [`tomcoolpxl/scoop-bucket`](https://github.com/tomcoolpxl/scoop-bucket),
runs Scoop's Excavator action every few hours: `checkver` finds the new release, and
`autoupdate` points `bucket/cash.json` at its zip and `.sha256`. So the zip's name must stay
`cash-vX.Y.Z-x86_64-pc-windows-msvc.zip`. The manifest's source is
[`packaging/scoop/cash.json`](../packaging/scoop/cash.json); a change to its hooks or notes
is copied to the bucket by hand (`python scripts/sync-bucket.py PATH\to\bucket\cash.json`
copies every field but the version, url and hash), committed and pushed to the bucket's
`master` branch: it has no `main`, and a push to one makes a new branch Scoop never reads.
Pull the bucket first: Excavator commits there, and the local checkout lags behind it.

### 8. winget
From the installer (`InstallerType: inno`, `Scope: user`), package
`tomcoolpxl.cash`. The templates are in [`packaging/winget`](../packaging/winget), with
`@VERSION@` and `@SHA256@` to replace (the hash from the setup's `.sha256` asset; the
tokens are deliberately not bare words, since `ManifestVersion` and `InstallerSha256`
contain them). The manifests use schema 1.28.0, the version the repository merges (it
refused 1.6.0 as deprecated on 2026-10-30). The installer type cannot change once
published.

The first version, 2.5.3, was merged on 2026-12-03 (pull request 447760, opened at 1.7.0
on 2026-10-06; a new package waits for a volunteer moderator). Every release since gets
its own pull request, opened by the session that makes the release once the release's
assets are up (the user's pick, 2026-12-04; WinGet Releaser in the workflow was turned
down, as it needs a classic token in the repository's secrets):

```bash
python scripts/winget-pr.py X.Y.Z --dry-run
# the Sandbox test below, then:
python scripts/winget-pr.py X.Y.Z --tested
```

The script stops when the manifests differ from the newest published version's in more
than the version and the SHA-256; for a release that changes a manifest on purpose (a new
task in `/TASKS=`, say), `--changed` prints the differences and goes on.

The Sandbox test: fetch winget-pkgs' `Tools/SandboxTest.ps1` afresh (it changes with
winget; read what it runs on the host before running it), then run
[`scripts/winget-sandbox.ps1`](../scripts/winget-sandbox.ps1) from a PowerShell outside any
app container (Claude's desktop app starts it with `Win32_Process` `Create`):

```powershell
pwsh -File scripts\winget-sandbox.ps1 -SandboxTest PATH\SandboxTest.ps1 -Out EMPTY-DIRECTORY
```

SandboxTest.ps1 downloads winget and its dependencies once (about 300 MB, kept under
`%LOCALAPPDATA%\Packages\Microsoft.DesktopAppInstaller_8wekyb3d8bbwe`), opens a Sandbox
window, installs the manifests there with `winget install --manifest`, lists the new
uninstall entry (`{B7E3A0C4-5D2F-4F4B-9E8A-7C1D2B3E4F50}_is1`, the version, scope User),
runs the check (cash on PATH, `cash --version`, a help page, `winget list`, `winget
uninstall`, what is left of the uninstall key), and prints a transcript and
`InstallExitCode`, in about a minute once downloaded. The runner writes it all to
`sandbox-run.log` in the `-Out` directory and the exit code to `sandbox-run.exit`, then
closes the Sandbox window it opened, which SandboxTest.ps1 leaves open; nothing of it
stays. The check runs in Windows PowerShell 5.1, which breaks an argument at an inner
double quote, so keep `cash -c` out of it.

The script takes the SHA-256 from the setup's `.sha256` asset, writes the three filled
files to `packaging/winget/out` (ignored by git), runs `winget validate` on them, and
compares them with the newest version in microsoft/winget-pkgs: only the version and the
SHA-256 may differ, since winget's pipeline refuses a version that drops a property the
published one has (a CoolWSL update was closed for a missing `ProductCode`, 2026-05-05).
The dry run stops there and prints the pull request's title and text, which is
the repository's template (`.github/PULL_REQUEST_TEMPLATE.md`; read it again before a
release, as it changes) with only the true boxes ticked. "Tested manifest locally with
`winget install --manifest`" is ticked only with `--tested`, after winget-pkgs'
`Tools/SandboxTest.ps1` installed the manifests in Windows Sandbox. Then it fast-forwards the fork `tomcoolpxl/winget-pkgs` to upstream,
commits the manifests to a branch `tomcoolpxl.cash-X.Y.Z` of the fork under
`manifests/t/tomcoolpxl/cash/X.Y.Z/`, and opens the pull request, titled `Update:
tomcoolpxl.cash to X.Y.Z` as the repository's template asks. Its checks take about two
hours (the installation run alone over an hour); then a moderator approves it, and the
version is in winget's catalog once the publish pipeline has run. A new version of a
package already in the catalog does not wait as a new package does: of 78 such pull
requests by occasional contributors opened 2026-11-03 to 11-06, 74 were merged, half
within 7 hours and 9 in 10 within 15 (a moderator approves soon after the checks pass);
the publish pipeline adds one to six hours. `winget install
--manifest packaging\winget\out` tests the manifests, on a machine without a Scoop cash
only (the setup refuses to run beside one).
