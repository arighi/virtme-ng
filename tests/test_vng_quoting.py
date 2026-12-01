"""Tests for the quoting of user-controlled values passed to virtme-run."""

import os
import shlex
import subprocess
import sys
from pathlib import Path
from unittest import mock

import pytest

from virtme_ng import run as vng_run

VIRTME_INIT = Path(__file__).resolve().parents[1] / "virtme" / "guest" / "virtme-init"


def run_vng(*flags, kbuild_output=""):
    """Run vng in-process and return the argv virtme-run would receive."""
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
        # One case per translation shape: a plain option, a rewritten value,
        # the O= kdir, a loop-joined option and the replaced hand-rolled
        # --nvgpu quoting.
        (("--name", "my vm; touch pwned #"), "--name", "my vm; touch pwned #"),
        (("--disk", "/tmp/my disk"), "--blk-disk", "/tmp/my disk=/tmp/my disk"),
        (("O=my build dir",), "--kdir", "my build dir"),
        (
            ("--numa", "1G", "--numa-distance", "0,1=2 3"),
            "--numa-distance",
            "src=0,dst=1,val=2 3",
        ),
        (("--rodir", "/my ro dir"), "--rodir", "/my ro dir"),
        (("--nvgpu", "00:10.0'; id #"), "--nvgpu", "vfio-pci,host=00:10.0'; id #"),
    ],
)
def test_quoted_value_passes_as_single_argument(flags, opt, value):
    argv = run_vng(*flags)
    assert opt_values(argv, opt) == [value]


@pytest.mark.parametrize(
    ("value", "expected"),
    [
        ("~", "/home/my user"),
        ("$VNG_TEST_DIR/my cwd", "/my expanded dir/my cwd"),
        # Metacharacters and undefined variables stay literal, unlike in the shell.
        ("$(id) `id`", "$(id) `id`"),
        ("$VNG_TEST_UNDEFINED", "$VNG_TEST_UNDEFINED"),
        (4, "4"),
    ],
)
def test_shell_arg(monkeypatch, value, expected):
    monkeypatch.setenv("HOME", "/home/my user")
    monkeypatch.setenv("VNG_TEST_DIR", "/my expanded dir")
    assert shlex.split(vng_run.shell_arg(value)) == [expected]


def test_shell_arg_glob(tmp_path):
    (tmp_path / "kimg-1").write_bytes(b"")
    pattern = f"{tmp_path}/kimg-*"
    assert shlex.split(vng_run.shell_arg(pattern)) == [pattern]
    assert shlex.split(vng_run.shell_arg(pattern, expand_glob=True)) == [
        str(tmp_path / "kimg-1")
    ]
    assert shlex.split(vng_run.shell_arg(f"{tmp_path}/none-*", expand_glob=True)) == [
        f"{tmp_path}/none-*"
    ]
    (tmp_path / "kimg-2").write_bytes(b"")
    with pytest.raises(SystemExit):
        vng_run.shell_arg(pattern, expand_glob=True)


def test_run_user_shell_passes_su_args_unsplit(tmp_path):
    # virtme-init's main flow runs at the bottom; keep only the functions.
    functions = tmp_path / "functions.sh"
    functions.write_text(
        VIRTME_INIT.read_text().split("# Basic system initialization")[0]
    )

    su_log = tmp_path / "su.log"
    # Consume setsid's own options, like the real one; su's arguments pass through untouched.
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

    assert su_log.read_text().splitlines()[-4:] == ["-s", "my shell", "--", "my user"]
