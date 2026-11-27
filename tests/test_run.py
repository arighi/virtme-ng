"""Tests for virtme-run's microvm fast path and guest init selection."""

from types import SimpleNamespace

import pytest

from virtme import architectures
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


@pytest.mark.parametrize(
    "inits, guest, expected",
    [
        (["virtme-ng-init", "virtme-ng-init-x86_64"], "x86_64", "bin/virtme-ng-init"),
        (["virtme-ng-init"], "x86_64", "bin/virtme-ng-init"),
        (["virtme-ng-init-x86_64"], "x86_64", "bin/virtme-ng-init-x86_64"),
        (["virtme-ng-init-aarch64"], "arm64", "bin/virtme-ng-init-aarch64"),
        (["virtme-ng-init"], "aarch64", "virtme-init"),
        ([], "x86_64", "virtme-init"),
    ],
)
def test_find_virtme_init(tmp_path, monkeypatch, inits, guest, expected):
    monkeypatch.setattr("platform.machine", lambda: "x86_64")
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for init in inits:
        (bin_dir / init).touch()
    assert run.find_virtme_init(str(tmp_path), architectures.get(guest)) == expected
