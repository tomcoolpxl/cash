"""Open the winget pull request for a cash release (docs/RELEASING.md, step 8).

    python scripts/winget-pr.py X.Y.Z [--dry-run] [--tested] [--changed]

Fills the templates in packaging/winget into packaging/winget/out with the version and the
setup's SHA-256 (from the release's `.sha256` asset), checks them with `winget validate`,
checks that they differ from the newest published version's only in the version and the
SHA-256 (--changed prints the other differences and goes on, for a release that changes a
manifest on purpose), and checks that no open pull request names that version. --dry-run stops there and
prints the pull request's title and text. --tested ticks the template's "Tested manifest
locally with `winget install --manifest`" box: pass it only after that install ran for
this version (winget-pkgs' Tools/SandboxTest.ps1 does it in Windows Sandbox). Without --dry-run it then brings
the fork tomcoolpxl/winget-pkgs up to microsoft/winget-pkgs, commits the three manifests to
a new branch of the fork under manifests/t/tomcoolpxl/cash/X.Y.Z/, and opens the pull
request on microsoft/winget-pkgs. Needs `gh`, signed in as the fork's owner, and `winget`.
"""

import base64
import difflib
import json
import pathlib
import re
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
TEMPLATES = ROOT / "packaging" / "winget"
OUT = TEMPLATES / "out"
NAMES = [
    "tomcoolpxl.cash.installer.yaml",
    "tomcoolpxl.cash.locale.en-US.yaml",
    "tomcoolpxl.cash.yaml",
]
PACKAGE = "tomcoolpxl.cash"
UPSTREAM = "microsoft/winget-pkgs"
FORK_OWNER = "tomcoolpxl"
FORK = f"{FORK_OWNER}/winget-pkgs"
RELEASES = "https://github.com/tomcoolpxl/cash/releases/download"


def run(*args: str, stdin: str | None = None) -> str:
    """Runs a command; its standard output, or the script stops with its error."""
    done = subprocess.run(
        args, input=stdin, capture_output=True, text=True, encoding="utf-8", check=False
    )
    if done.returncode != 0:
        sys.exit(f"{' '.join(args)}: {done.stderr.strip() or done.stdout.strip()}")
    return done.stdout


def api(path: str, body: dict | None = None) -> dict:
    """A GitHub API call through gh; POST with `body` as JSON when given."""
    if body is None:
        return json.loads(run("gh", "api", path))
    return json.loads(run("gh", "api", "-X", "POST", path, "--input", "-", stdin=json.dumps(body)))


def setup_sha256(version: str) -> str:
    """The setup's SHA-256, upper case as winget's manifests have it."""
    url = f"{RELEASES}/v{version}/cash-v{version}-setup.exe.sha256"
    with urllib.request.urlopen(url, timeout=30) as response:
        text = response.read().decode("utf-8")
    digest = text.split()[0] if text.split() else ""
    if not re.fullmatch(r"[0-9a-fA-F]{64}", digest):
        sys.exit(f"{url}: no SHA-256 in it")
    return digest.upper()


def fill(version: str, digest: str) -> dict[str, str]:
    """The three manifests, each from its template: the comments above the schema line go,
    the tokens are replaced, the line endings are LF."""
    manifests = {}
    for name in NAMES:
        lines = (TEMPLATES / name).read_text(encoding="utf-8").replace("\r\n", "\n").split("\n")
        start = next(i for i, line in enumerate(lines) if line.startswith("# yaml-language-server"))
        text = "\n".join(lines[start:])
        text = text.replace("@VERSION@", version).replace("@SHA256@", digest)
        leftover = re.findall(r"@[A-Z0-9_]+@", text)
        if leftover:
            sys.exit(f"{name}: {', '.join(leftover)} not replaced")
        manifests[name] = text
    OUT.mkdir(parents=True, exist_ok=True)
    for name, text in manifests.items():
        (OUT / name).write_text(text, encoding="utf-8", newline="\n")
    return manifests


def same_as_published(version: str, manifests: dict[str, str], changed_on_purpose: bool) -> tuple[str, list[str]]:
    """Checks the filled manifests against the newest version in microsoft/winget-pkgs:
    with that version's number read as this one's, only the SHA-256 may differ. winget's
    pipeline refuses a version that drops a property the published one has (it closed a
    CoolWSL update for a missing ProductCode), and any other change deserves a look before
    it goes to the moderators: with `changed_on_purpose` the differences are printed and
    the run goes on. Returns the published version compared with and those differences."""
    directory = "manifests/t/tomcoolpxl/cash"
    numbers = [entry["name"] for entry in json.loads(run("gh", "api", f"repos/{UPSTREAM}/contents/{directory}"))]
    key = lambda number: tuple(int(part) for part in number.split("."))
    older = sorted((n for n in numbers if re.fullmatch(r"\d+\.\d+\.\d+", n) and key(n) < key(version)), key=key)
    if not older:
        sys.exit(f"no published version before {version} in {UPSTREAM}/{directory}")
    previous = older[-1]
    changed = []
    for name, text in manifests.items():
        content = json.loads(run("gh", "api", f"repos/{UPSTREAM}/contents/{directory}/{previous}/{name}"))["content"]
        old = base64.b64decode(content).decode("utf-8").replace("\r\n", "\n").replace(previous, version)
        diff = [
            line for line in difflib.unified_diff(old.split("\n"), text.split("\n"), f"{previous}/{name}", name, lineterm="")
            if line[:1] in "+-" and not line.startswith(("+++", "---"))
            and not line[1:].lstrip().startswith("InstallerSha256:")
        ]
        changed += [f"{name}: {line}" for line in diff]
    if changed and not changed_on_purpose:
        sys.exit(f"the manifests differ from {previous}'s in more than the SHA-256 "
                 "(--changed accepts that):\n" + "\n".join(changed))
    if changed:
        print(f"the manifests differ from {previous}'s beyond the SHA-256, as meant:\n" + "\n".join(changed))
    return previous, changed


def body(version: str, tested: bool, changes: list[str]) -> str:
    """The pull request's text: microsoft/winget-pkgs' template (.github/PULL_REQUEST_TEMPLATE.md,
    as of 2026-12-30), its boxes ticked only for what was done. `tested`: the manifests
    were installed with `winget install --manifest` (Tools/SandboxTest.ps1) for this
    version. `changes`: the lines that differ from the published version's beyond those
    four values, named for the moderators."""
    box = "x" if tested else " "
    also = ""
    if changes:
        listed = "\n".join(changes)
        also = f"\n\nThis version also changes these lines, on purpose:\n\n```\n{listed}\n```"
    # One line per paragraph: GitHub shows each line break in a pull request's text.
    return f"""## 📖 Description

Update {PACKAGE} to {version}, the per-user Inno Setup installer of the release https://github.com/tomcoolpxl/cash/releases/tag/v{version}. The manifests are those of the published versions with four values changed: the version, the installer URL, its SHA-256 and the release notes URL. The release workflow installs this setup silently on a clean Windows runner, runs the installed cash and uninstalls it.{also}

## ✅ Checklist

- [x] Signed the [Contributor License Agreement](https://cla.opensource.microsoft.com)
- [ ] Linked to an issue (if applicable)

## 📦 Manifest Checklist

- [x] Checked that there aren't other open [pull requests](https://github.com/microsoft/winget-pkgs/pulls) for the same manifest update/change
- [x] This PR only modifies one (1) manifest
- [x] Validated manifest locally with `winget validate --manifest <path>` ([validation guide](https://github.com/microsoft/winget-pkgs/blob/master/doc/ValidationFailureGuide.md))
- [{box}] Tested manifest locally with `winget install --manifest <path>`
- [x] Manifest conforms to the [1.28 schema](https://github.com/microsoft/winget-pkgs/tree/master/doc/manifest/schema/1.28.0)

> **Note:** `<path>` is the directory containing the manifest you're submitting.

🤖 Generated with [Claude Code](https://claude.com/claude-code)
"""


def main() -> int:
    # The template's headings carry emoji, which a console's code page cannot print.
    sys.stdout.reconfigure(encoding="utf-8")
    flags = {"--dry-run", "--tested", "--changed"}
    args = [arg for arg in sys.argv[1:] if arg not in flags]
    dry_run = "--dry-run" in sys.argv[1:]
    tested = "--tested" in sys.argv[1:]
    changed = "--changed" in sys.argv[1:]
    if len(args) != 1 or not re.fullmatch(r"\d+\.\d+\.\d+", args[0]):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    version = args[0]

    digest = setup_sha256(version)
    manifests = fill(version, digest)
    print(f"filled {OUT} for {version} ({digest[:12]}...)")
    print(run("winget", "validate", "--manifest", str(OUT)).strip())
    previous, changes = same_as_published(version, manifests, changed)
    if not changed:
        print(f"the same as the published {previous}'s but for the version and the SHA-256")

    # The title in the form the template's first line asks for.
    title = f"Update: {PACKAGE} to {version}"
    open_prs = json.loads(
        run("gh", "pr", "list", "--repo", UPSTREAM, "--state", "open",
            "--search", f"{PACKAGE} {version} in:title", "--json", "number,title")
    )
    if open_prs:
        sys.exit(f"already open: {open_prs}")
    if dry_run:
        print(f"dry run: no branch, no pull request. It would be:\n\n{title}\n\n{body(version, tested, changes)}")
        return 0

    # The fork, fast-forwarded to upstream; the branch starts from its master.
    run("gh", "repo", "sync", FORK, "--branch", "master")
    base = api(f"repos/{FORK}/git/ref/heads/master")["object"]["sha"]
    base_tree = api(f"repos/{FORK}/git/commits/{base}")["tree"]["sha"]
    directory = f"manifests/t/tomcoolpxl/cash/{version}"
    tree = api(f"repos/{FORK}/git/trees", {
        "base_tree": base_tree,
        "tree": [
            {"path": f"{directory}/{name}", "mode": "100644", "type": "blob", "content": text}
            for name, text in manifests.items()
        ],
    })["sha"]
    commit = api(f"repos/{FORK}/git/commits", {
        "message": title, "tree": tree, "parents": [base],
    })["sha"]
    branch = f"{PACKAGE}-{version}"
    api(f"repos/{FORK}/git/refs", {"ref": f"refs/heads/{branch}", "sha": commit})
    print(f"branch {FORK}:{branch} at {commit[:12]}")

    url = run("gh", "pr", "create", "--repo", UPSTREAM, "--base", "master",
              "--head", f"{FORK_OWNER}:{branch}", "--title", title, "--body", body(version, tested, changes))
    print(url.strip())
    return 0


if __name__ == "__main__":
    sys.exit(main())
