"""Tests for architecture aliases and native architecture detection."""

import pytest

from virtme import architectures


def test_arm64_is_an_alias_of_aarch64():
    assert architectures.get("arm64") is architectures.get("aarch64")
    assert architectures.get("arm64").virtmename == "aarch64"


@pytest.mark.parametrize(
    "host, guest, native",
    [
        ("x86_64", "x86_64", True),
        ("aarch64", "aarch64", True),
        ("aarch64", "arm64", True),
        ("arm64", "aarch64", True),
        ("arm64", "arm64", True),
        ("x86_64", "aarch64", False),
        ("aarch64", "x86_64", False),
        ("ppc64le", "ppc64", False),
    ],
)
def test_is_native(monkeypatch, host, guest, native):
    monkeypatch.setattr("platform.machine", lambda: host)
    assert architectures.get(guest).is_native() is native
