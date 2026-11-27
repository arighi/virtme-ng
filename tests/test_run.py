"""Tests for virtme-run's microvm fast path."""

from types import SimpleNamespace

import pytest

from virtme.commands import run


def can_use_microvm(monkeypatch, host, arch="x86_64"):
    monkeypatch.setattr("platform.machine", lambda: host)
    monkeypatch.setattr(run, "can_use_kvm", lambda args: True)
    args = SimpleNamespace(disable_microvm=False, numa=None, arch=arch)
    return run.can_use_microvm(args)


@pytest.mark.parametrize(
    "host, arch, expected",
    [
        ("x86_64", "x86_64", True),
        pytest.param(
            "aarch64",
            "x86_64",
            False,
            marks=pytest.mark.xfail(reason="microvm is used for foreign x86_64 guests"),
        ),
        ("aarch64", "aarch64", False),
    ],
)
def test_can_use_microvm(monkeypatch, host, arch, expected):
    assert can_use_microvm(monkeypatch, host, arch=arch) is expected
