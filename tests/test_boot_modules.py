"""Tests for selecting kernel modules and deciding when an initramfs is needed."""

import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from virtme import virtmods
from virtme.commands import run

KVER = "1.2.3-test"
VIRTIOFS = ["-device", "vhost-user-fs-pci,chardev=charvirtfs0,tag=ROOTFS"]
NINEP = ["-fsdev", "local,id=virtfs0,path=/", "-device", "virtio-9p-pci"]


def make_args(**kwargs):
    args = {"overlay_rwdir": [], "root": "/", "root_disk": None, "root_fstype": None}
    return SimpleNamespace(**(args | kwargs))


def make_kernel(*modular):
    kernel = run.Kernel()
    kernel.alias_modfiles = {alias: [f"/{alias}.ko"] for alias in modular}
    return kernel


class BootModaliasesTests(unittest.TestCase):
    def test_console_and_bus_are_always_needed(self):
        aliases = run.get_boot_modaliases(make_args(), [])
        self.assertEqual(aliases, virtmods.BOOT_MODALIASES)

    def test_only_used_transports_are_needed(self):
        aliases = run.get_boot_modaliases(make_args(), VIRTIOFS)
        self.assertIn("fs-virtiofs", aliases)
        self.assertNotIn("fs-9p", aliases)

        aliases = run.get_boot_modaliases(make_args(), NINEP)
        self.assertIn("fs-9p", aliases)
        self.assertNotIn("fs-virtiofs", aliases)

    def test_overlays_need_overlay(self):
        aliases = run.get_boot_modaliases(make_args(overlay_rwdir=["/etc"]), [])
        self.assertIn("overlay", aliases)

    def test_root_disk_needs_disk_and_filesystem(self):
        args = make_args(root_disk="disk.img", root_fstype="ext4")
        aliases = run.get_boot_modaliases(args, [])
        self.assertIn("virtio_blk", aliases)
        self.assertIn("fs-ext4", aliases)


class NeedsInitramfsTests(unittest.TestCase):
    def test_modular_transport_in_use(self):
        kernel = make_kernel("fs-virtiofs")
        self.assertTrue(run.needs_initramfs(kernel, make_args(), VIRTIOFS))

    def test_modular_transport_unused(self):
        # --force-9p with a modular virtio-fs.
        kernel = make_kernel("fs-virtiofs")
        self.assertFalse(run.needs_initramfs(kernel, make_args(), NINEP))

    def test_late_modules_only(self):
        kernel = make_kernel("virtio_net", "unix", "i8042")
        self.assertFalse(run.needs_initramfs(kernel, make_args(), VIRTIOFS))

    def test_root_disk_drivers(self):
        args = make_args(root_disk="disk.img", root_fstype="ext4")
        self.assertTrue(run.needs_initramfs(make_kernel("virtio_blk"), args, []))
        self.assertTrue(run.needs_initramfs(make_kernel("fs-ext4"), args, []))
        self.assertFalse(run.needs_initramfs(make_kernel(), args, []))


class BuildDirModulesTests(unittest.TestCase):
    def setUp(self):
        self.tempdir = tempfile.TemporaryDirectory()
        self.addCleanup(self.tempdir.cleanup)
        self.kdir = Path(self.tempdir.name, "build")
        self.root = Path(self.tempdir.name, "root")
        self.kdir.mkdir()
        (self.kdir / ".config").write_text("CONFIG_MODULES=y\n", encoding="ascii")
        self.root_moddir = self.root / "usr/lib/modules" / KVER
        self.root_moddir.mkdir(parents=True)

    def find(self):
        args = SimpleNamespace(
            installed_kernel=None,
            kimg=None,
            kdir=str(self.kdir),
            root=str(self.root),
            root_disk=None,
            mods="auto",
        )
        arch = SimpleNamespace(kimg_path=lambda: "bzImage", dtb_path=lambda: None)
        with (
            patch.object(run, "get_kernel_version", return_value=KVER),
            patch.object(run, "is_file_more_recent", return_value=False),
            patch.object(run.modfinder, "find_modules_by_alias", return_value={}),
        ):
            return run.find_kernel_and_mods(arch, args)

    def test_fallback_to_rootfs_modules(self):
        kernel = self.find()
        self.assertEqual(kernel.moddir, str(self.root_moddir))
        self.assertTrue(kernel.use_root_mods)

    def test_build_modules_take_precedence(self):
        (self.kdir / "modules.order").touch()
        virtme_moddir = self.kdir / ".virtme_mods/lib/modules/0.0.0"
        virtme_moddir.mkdir(parents=True)
        (virtme_moddir / "modules.dep").touch()

        kernel = self.find()
        self.assertEqual(kernel.moddir, str(virtme_moddir))
        self.assertFalse(kernel.use_root_mods)
        # Outside the guest root, so they need a mount of their own.
        self.assertIsNone(run.get_guest_relative_path(kernel.moddir, str(self.root)))


if __name__ == "__main__":
    unittest.main()
