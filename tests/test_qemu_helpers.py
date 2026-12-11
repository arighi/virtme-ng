"""Tests for QEMU binary discovery."""

import pytest

from virtme import qemu_helpers


def test_qemu_kvm_fallback_for_native_guest(monkeypatch):
    monkeypatch.setattr("shutil.which", {"qemu-kvm": "/usr/bin/qemu-kvm"}.get)
    assert qemu_helpers.Qemu(None, "aarch64", True).qemubin == "/usr/bin/qemu-kvm"


def test_no_qemu_kvm_fallback_for_foreign_guest(monkeypatch):
    monkeypatch.setattr("shutil.which", {"qemu-kvm": "/usr/bin/qemu-kvm"}.get)
    with pytest.raises(ValueError):
        qemu_helpers.Qemu(None, "aarch64", False)
