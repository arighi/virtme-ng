"""Tests for architecture name aliases."""

import pytest

from virtme import architectures


@pytest.mark.xfail(reason="arm64 is not treated as an alias of aarch64 yet")
def test_arm64_is_an_alias_of_aarch64():
    assert architectures.get("arm64") is architectures.get("aarch64")
    assert architectures.get("arm64").virtmename == "aarch64"
