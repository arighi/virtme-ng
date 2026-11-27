"""Tests for vng's host architecture detection."""

import pytest

from virtme_ng import run


@pytest.mark.parametrize(
    "host, expected",
    [("x86_64", "amd64"), ("aarch64", "arm64"), ("arm64", "arm64"), ("foo", None)],
)
def test_get_host_arch(monkeypatch, host, expected):
    monkeypatch.setattr("platform.machine", lambda: host)
    assert run.get_host_arch() == expected
