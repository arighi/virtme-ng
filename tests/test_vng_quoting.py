"""Tests for the quoting of user-controlled values passed to virtme-run.

vng assembles the virtme-run command line as a single string that is
executed through a shell (check_call(cmd, shell=True)).  These tests run
vng in-process with the final check_call() mocked out, split the captured
command string the way the shell would (shlex.split()), and check that
every user-controlled value arrives as exactly one argument -- even when
it contains spaces or shell metacharacters.

Everything runs on the host; no kernel or QEMU is required.
"""

import os
import shlex
import subprocess
import sys
from pathlib import Path
from unittest import mock

import pytest

from virtme_ng import mainline as vng_mainline
from virtme_ng import run as vng_run

VIRTME_INIT = Path(__file__).resolve().parents[1] / "virtme" / "guest" / "virtme-init"


def run_vng(*flags, kbuild_output=""):
    """Run vng in-process and return the argv virtme-run would receive.

    The final check_call() (which would execute virtme-run through a
    shell) is mocked out; shlex.split() then performs the same word
    splitting the shell would do on the captured command string.
    """
    captured = {}

    def fake_check_call(cmd, **_kwargs):
        captured["cmd"] = cmd

    # Keep the ambient KBUILD_OUTPUT out of the results unless requested.
    with (
        mock.patch.object(vng_run, "check_call", side_effect=fake_check_call),
        mock.patch.object(sys, "argv", ["vng", *flags]),
        mock.patch.dict(os.environ, {"KBUILD_OUTPUT": kbuild_output}),
    ):
        rc = vng_run.main()

    assert rc == 0
    return shlex.split(captured["cmd"])


def opt_values(argv, opt):
    """Return the values that follow each occurrence of `opt`."""
    return [b for a, b in zip(argv, argv[1:], strict=False) if a == opt]


@pytest.mark.parametrize(
    ("flags", "opt", "value"),
    [
        (("--name", "my vm"), "--name", "my vm"),
        (("--user", "my user"), "--user", "my user"),
        (("--shell", "/bin/my shell"), "--shell", "/bin/my shell"),
        (("--cwd", "/tmp/my cwd"), "--cwd", "/tmp/my cwd"),
        (("--rodir", "/my ro dir"), "--rodir", "/my ro dir"),
        (("--rwdir", "/my rw dir"), "--rwdir", "/my rw dir"),
        (("--disk", "/tmp/my disk"), "--blk-disk", "/tmp/my disk=/tmp/my disk"),
        (("--run", "/tmp/my kernel"), "--kimg", "/tmp/my kernel"),
        (("--busybox", "/tmp/my busybox"), "--busybox", "/tmp/my busybox"),
        (("--qemu", "/tmp/my qemu"), "--qemu-bin", "/tmp/my qemu"),
        (("O=my build dir",), "--kdir", "my build dir"),
        (("--memory", "2 G"), "--memory", "2 G"),
        (("--cpus", "4 cpus"), "--cpus", "4 cpus"),
        (("--numa", "1G,cpus=0 1"), "--numa", "1G,cpus=0 1"),
        (
            ("--numa", "1G", "--numa-distance", "0,1=2 3"),
            "--numa-distance",
            "src=0,dst=1,val=2 3",
        ),
        (
            ("--net-mac-address", "52:54:00:12:34:56 x"),
            "--net-mac-address",
            "52:54:00:12:34:56 x",
        ),
        (("--network", "bridge=my br"), "--net", "bridge=my br"),
    ],
)
def test_quoted_value_passes_as_single_argument(flags, opt, value):
    argv = run_vng(*flags)
    assert opt_values(argv, opt) == [value]


def test_rodir_values_are_quoted_individually():
    argv = run_vng("--rodir", "/first ro dir", "--rodir", "/second ro dir")
    assert opt_values(argv, "--rodir") == ["/first ro dir", "/second ro dir"]


def test_overlay_rwdir_value_is_quoted():
    # vng adds its own overlay dirs on top; ours must survive as one value.
    argv = run_vng("--overlay-rwdir", "/my rw dir")
    assert "/my rw dir" in opt_values(argv, "--overlay-rwdir")


def test_root_is_quoted(tmp_path):
    # --root must exist, otherwise vng would try to create a rootfs.
    root = tmp_path / "my root"
    root.mkdir()
    argv = run_vng("--root", str(root))
    assert opt_values(argv, "--root") == [str(root)]


def test_kbuild_output_is_quoted(tmp_path):
    kbuild = tmp_path / "my kbuild"
    kbuild.mkdir()
    argv = run_vng(kbuild_output=str(kbuild))
    assert opt_values(argv, "--kdir") == [str(kbuild)]


def test_shell_metacharacters_are_neutralized():
    # Unquoted, the shell would word-split this value and execute $(id).
    value = "my vm; $(id) `id` | & > < ' \""
    argv = run_vng("--name", value)
    assert opt_values(argv, "--name") == [value]


def test_nvgpu_with_single_quote():
    # The value used to be wrapped in hand-rolled single quotes, so a
    # value containing a quote would break out of them.
    argv = run_vng("--nvgpu", "00:10.0'; id #")
    assert opt_values(argv, "--nvgpu") == ["vfio-pci,host=00:10.0'; id #"]


def test_mainline_kernel_glob_is_resolved(tmp_path, monkeypatch):
    # KernelDownloader.target is a glob pattern.  It used to reach
    # virtme-run unquoted, so the shell expanded it; now that it is
    # quoted it must be resolved to the actual image path.
    monkeypatch.setattr(vng_mainline, "CACHE_DIR", str(tmp_path))
    boot = tmp_path / "v6.6" / "amd64" / "boot"
    boot.mkdir(parents=True)
    kernel = boot / "vmlinuz-6.6.0-060600-generic"
    kernel.write_bytes(b"")
    downloader = vng_mainline.KernelDownloader("v6.6")
    assert downloader.target == str(kernel)


def test_hostname_fallback_is_quoted():
    # The hostname fallback is only reachable when a config sets name to
    # null (the CLI default is "virtme-ng").  The hostname is not
    # user-controlled, but the kernel does not restrict it to shell-safe
    # characters either.
    # pylint: disable=protected-access
    name_action = next(
        a for a in vng_run._ARGPARSER._actions if "--name" in a.option_strings
    )
    # pylint: enable=protected-access
    with (
        mock.patch.object(name_action, "default", None),
        mock.patch.object(vng_run.socket, "gethostname", return_value="my host"),
    ):
        argv = run_vng()
    assert opt_values(argv, "--name") == ["my host"]


def test_run_user_shell_passes_su_args_unsplit(tmp_path):
    """virtme-init: run_user_shell() must not word-split the su arguments."""
    # virtme-init runs its main flow at the bottom of the file; keep only
    # the function definitions.
    functions = tmp_path / "functions.sh"
    functions.write_text(
        VIRTME_INIT.read_text().split("# Basic system initialization")[0]
    )

    # Fake setsid: drop its own flags and exec the rest.  Fake su: record
    # each argument it receives, one per line.
    su_log = tmp_path / "su.log"
    (tmp_path / "setsid").write_text(
        "#!/bin/sh\n"
        "while [ $# -gt 0 ]; do\n"
        '    case "$1" in -c|--) shift ;; *) break ;; esac\n'
        "done\n"
        'exec "$@"\n'
    )
    (tmp_path / "su").write_text(
        f"#!/bin/sh\nprintf '%s\\n' \"$@\" > {shlex.quote(str(su_log))}\n"
    )
    for name in ("su", "setsid"):
        (tmp_path / name).chmod(0o755)

    script = "\n".join(
        [
            "set -eu",
            f". {shlex.quote(str(functions))}",
            'virtme_shell="my shell"',
            'virtme_user="my user"',
            "run_user_shell null 0",
        ]
    )
    proc = subprocess.run(
        ["bash", "-c", script],
        capture_output=True,
        text=True,
        env=dict(
            os.environ, PATH=f"{tmp_path}{os.pathsep}{os.environ.get('PATH', '')}"
        ),
        timeout=30,
        check=False,
    )
    assert proc.returncode == 0, proc.stderr

    # -s/-- and the user must each reach su as single, unsplit arguments.
    assert su_log.read_text().splitlines()[-4:] == ["-s", "my shell", "--", "my user"]
