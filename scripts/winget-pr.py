"""Open the winget pull request for a cash release (docs/RELEASING.md, step 8).

    python scripts/winget-pr.py X.Y.Z [--dry-run]

Fills the templates in packaging/winget into packaging/winget/out with the version and the
setup's SHA-256 (from the release's `.sha256` asset), checks them with `winget validate`,
and checks that no open pull request names that version. Without --dry-run it then brings
the fork tomcoolpxl/winget-pkgs up to microsoft/winget-pkgs, commits the three manifests to
a new branch of the fork under manifests/t/tomcoolpxl/cash/X.Y.Z/, and opens the pull
request on microsoft/winget-pkgs. Needs `gh`, signed in as the fork's owner, and `winget`.
"""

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


def body(version: str) -> str:
    return f"""## 📖 Description

{PACKAGE} version {version}: the per-user setup of the release
https://github.com/tomcoolpxl/cash/releases/tag/v{version}, the same manifests as the
versions before with the version, the installer URL and its SHA-256 changed.

## 📦 Manifest Checklist

- [x] Checked that there aren't other open [pull requests](https://github.com/microsoft/winget-pkgs/pulls) for the same manifest update/change
- [x] This PR only modifies one (1) manifest
- [x] Validated manifest locally with `winget validate --manifest <path>` ([validation guide](https://github.com/microsoft/winget-pkgs/blob/master/doc/ValidationFailureGuide.md))
- [x] Manifest conforms to the [1.28 schema](https://github.com/microsoft/winget-pkgs/tree/master/doc/manifest/schema/1.28.0)

🤖 Generated with [Claude Code](https://claude.com/claude-code)
"""


def main() -> int:
    args = [arg for arg in sys.argv[1:] if arg != "--dry-run"]
    dry_run = "--dry-run" in sys.argv[1:]
    if len(args) != 1 or not re.fullmatch(r"\d+\.\d+\.\d+", args[0]):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    version = args[0]

    digest = setup_sha256(version)
    manifests = fill(version, digest)
    print(f"filled {OUT} for {version} ({digest[:12]}...)")
    print(run("winget", "validate", "--manifest", str(OUT)).strip())

    title = f"Update: {PACKAGE} to {version}"
    open_prs = json.loads(
        run("gh", "pr", "list", "--repo", UPSTREAM, "--state", "open",
            "--search", f"{PACKAGE} {version} in:title", "--json", "number,title")
    )
    if open_prs:
        sys.exit(f"already open: {open_prs}")
    if dry_run:
        print("dry run: no branch, no pull request")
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
              "--head", f"{FORK_OWNER}:{branch}", "--title", title, "--body", body(version))
    print(url.strip())
    return 0


if __name__ == "__main__":
    sys.exit(main())
