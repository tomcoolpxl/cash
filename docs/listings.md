# Where cash is listed

Directories and awesome lists where cash belongs, with the entry text used, so that a
later edit keeps the same wording. Checked 2026-10-30; the star counts are GitHub's
that day. remade.wiki was looked at and turned down: it lists reimplementations of
software that is not open source ([decisions](decisions.md), section 10).

## Taken today: no star requirement

### Alternative Shells, the Oils wiki

<https://github.com/oils-for-unix/oils/wiki/Alternative-Shells>, section "Active / New
POSIX Shells", where Brush and GSH (a POSIX shell for Windows) are. The page says it is
editable and asks for links to significant shells; any GitHub account can edit it.
Added 2026-10-30 under the user's account, right after Brush, in the section's style
(link, two hyphens, the project's own words in italics, then notes):

```markdown
[cash](https://github.com/tomcoolpxl/cash) -- *A bash-language shell whose execution model is Win32, hosted in Windows Terminal.  No POSIX emulation layer, no VM, no msys-2.0.dll underneath.*  Bash 5.3 compatible: about 900 scripts from 50 projects give the same output as Git Bash 5.3.  Written in Rust, absorbed from Brush and modified; carries the Unix userland (coreutils, sed, awk, grep, find, tar, zip, 7z, rar, lsof, ss, top) built in, so a bare Windows machine gets a complete Bash.
```

### awesome-alternatives-in-rust

<https://github.com/TaKO8Ki/awesome-alternatives-in-rust>, "System tools", under the
heading `#### bash/PowerShell/fish`, where ion and nushell are. The contributing guide
asks for the format `[REPO](url) - DESCRIPTION` and alphabetical order, nothing else;
cash sorts first. The line:

```markdown
* [cash](https://github.com/tomcoolpxl/cash) - A Bash 5.3 shell for Windows on the Win32 execution model, with the Unix userland built in
```

Pull request: <https://github.com/TaKO8Ki/awesome-alternatives-in-rust/pull/167>, opened
2026-10-30 from the fork `tomcoolpxl/awesome-alternatives-in-rust`, branch `add-cash`.
No review by 2026-11-15; the maintainer last merged in July.

### winget

<https://github.com/microsoft/winget-pkgs/pull/447760>, "New package: tomcoolpxl.cash",
from the fork `tomcoolpxl/winget-pkgs`, the manifests of `packaging/winget` filled in
(docs/RELEASING.md, step 8). Opened 2026-10-06; validation passed on 2026-10-31 at 2.3.2,
after which it waits for a volunteer moderator's approval, as every new package does.
Moved to 2.5.3 on 2026-11-15 (the user's yes), so that the version waiting is current:
the 2.3.2 directory replaced by `manifests/t/tomcoolpxl/cash/2.5.3/`, the title renamed.
All ten validation checks passed again on 2026-11-16 (the installation run took about 97
minutes). A moderator approved it and it was merged on 2026-12-03, and the publish
pipeline succeeded: `winget show tomcoolpxl.cash` finds 2.5.3 (checked 2026-12-04), and
`winget install tomcoolpxl.cash` is in the README. Each later version needs a pull
request of its own (docs/RELEASING.md, step 8).

- 2.5.4: <https://github.com/microsoft/winget-pkgs/pull/497115>, opened 2026-12-04, after
  the manifests installed, ran and uninstalled with winget 1.29.380 in Windows Sandbox;
  approved and merged the same day, 3 hours 20 minutes after it was opened.
- 2.5.5: <https://github.com/microsoft/winget-pkgs/pull/498143>, opened 2026-12-06, after
  the same Sandbox test; merged 4 hours after it was opened, and in the catalog.
- 2.5.6: <https://github.com/microsoft/winget-pkgs/pull/511475>, opened 2026-12-19, after
  the same Sandbox test, with winget 1.30.320; merged 2 hours 30 minutes after it was
  opened, and in the catalog.
- 2.6.0: <https://github.com/microsoft/winget-pkgs/pull/513112>, opened 2026-12-21, after
  the same Sandbox test, with winget 1.30.320, now run by `scripts/winget-sandbox.ps1`.

## Later: each needs GitHub stars

- **Scoop's Extras bucket** (<https://github.com/ScoopInstaller/Extras>), so that
  `scoop install extras/cash` works with no bucket to add. The package request form
  (its issue template, 2026-10-30) requires ticking "reasonably well-known and widely
  used (e.g. if it's a GitHub project, it should have at least 100 stars and/or 50
  forks)", and the contributing guide wants that issue before the pull request, which
  closes it; the main bucket wants 500 stars. The manifest is the bucket's
  `bucket/cash.json` as Excavator keeps it, with `"license": "MIT"` as a plain string;
  the pull request title is `cash: Add version X.Y.Z`, and a `/verify` comment starts
  their checks. The fork `tomcoolpxl/Extras` exists, made 2026-10-30, untouched.
- **awesome-rust** (<https://github.com/rust-unofficial/awesome-rust>): "Applications",
  "System tools", beside brush-shell, cicada, fish, nushell and ion. Over 50 stars, or
  2,000 crates.io downloads, or an equivalent metric named in the pull request. Format:
  `* [tomcoolpxl/cash](https://github.com/tomcoolpxl/cash) - DESCRIPTION`, alphabetical.
- **awesome-shell** (<https://github.com/alebcay/awesome-shell>): "Shells", beside bash,
  osh, nushell and xonsh; no Windows shell is there. At least 50 stars; self-authored
  projects are welcome.
- **awesome-windows** (<https://github.com/0pandadev/awesome-windows>): "Command Line
  Tools", beside gsudo, PowerShell 7, Scoop and winfetch. At least 50 stars and a month
  of age; the maintainers reject what they find unremarkable, so the entry should say
  what is unique.

Not a fit: awesome-cli-apps (no section for shells), awesome-bash (Bash resources, not
shells), awesome-windows-terminal (about the Terminal app).
