"""FVT: a --shell path containing whitespace must reach the guest shell unsplit."""

import os
from pathlib import Path

import pytest

pexpect = pytest.importorskip("pexpect")

ROOT = Path(__file__).resolve().parents[1]
KERNEL = os.environ.get("VIRTME_TEST_KERNEL", "")
# vng silently falls back to the Bash init when the Rust binary is missing.
VIRTME_NG_INIT = ROOT / "virtme" / "guest" / "bin" / "virtme-ng-init"

pytestmark = pytest.mark.skipif(not KERNEL, reason="VIRTME_TEST_KERNEL not set")

# Logo printed just before the shell takes over.
PROMPT = r"\(CTRL\+d to exit\)"

# $0 of the shell; the command never names it, so the pty echo cannot match.
CHECK_ARGV0 = "echo $0"

_LAUNCHER = ROOT / "vng"


def run_session(cmd, check, marker):
    child = pexpect.spawn(cmd[0], cmd[1:], cwd=str(ROOT), encoding="utf-8", timeout=60)
    try:
        child.expect(PROMPT, timeout=60)
        child.sendline(check)
        child.expect(marker, timeout=10)
        child.sendline("exit")
        child.expect(pexpect.EOF, timeout=15)
    finally:
        child.close(force=True)
    return child.exitstatus


@pytest.mark.parametrize(
    "shell_init",
    [
        pytest.param(
            False,
            marks=pytest.mark.skipif(
                not VIRTME_NG_INIT.exists(),
                reason="virtme-ng-init (Rust) not built; run 'make' first",
            ),
        ),
        pytest.param(
            True,
            marks=pytest.mark.xfail(
                reason="virtme-init splits the su arguments on spaces; "
                "fixed by the run_user_shell quoting fix",
                strict=True,
            ),
        ),
    ],
    ids=["virtme-ng-init", "virtme-init"],
)
def test_shell_path_with_whitespace(shell_init, tmp_path):
    shell = tmp_path / "my shell"
    shell.symlink_to("/bin/bash")
    cmd = [str(_LAUNCHER), "--run", KERNEL, "--user", "root", "--shell", str(shell)]
    if shell_init:
        cmd.append("--no-virtme-ng-init")
    assert run_session(cmd, CHECK_ARGV0, "my shell") == 0
