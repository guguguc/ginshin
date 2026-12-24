"""Offline tests: build fake game directories, never mount App or start Wine."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import genshin_ssd as ssd


class NotificationTest(unittest.TestCase):
    def test_desktop_only_replaces_and_throttles_progress(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(ssd.subprocess, "run") as run:
            ssd.DesktopNotifier("os").send("terminal")
            run.assert_not_called()
            os.environ["GENSHIN_SSD_NOTIFY"] = "1"
            run.return_value.stdout = "42\n"
            notify = ssd.DesktopNotifier("cn").send
            notify("checking")
            with patch.object(ssd.time, "monotonic", side_effect=[0, 11, 12, 15]):
                notify("starting", 0)
                notify("too little change", 9)
                notify("copying", 18)
                notify("too soon", 30)
            notify("done")
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual([cmd[-1] for cmd in commands],
                             ["checking", "starting", "copying", "done"])
            self.assertNotIn("-r", commands[0])
            self.assertIn("int:value:18", commands[2])
            for cmd in commands[1:]:
                self.assertEqual(cmd[cmd.index("-r") + 1], "42")
                self.assertEqual(cmd[-2], "原神（国服）")

    def test_broken_notification_service_is_nonfatal(self):
        with patch.dict(os.environ, GENSHIN_SSD_NOTIFY="1"), \
                patch.object(ssd.subprocess, "run", side_effect=subprocess.TimeoutExpired("notify-send", 1)) as run:
            notify = ssd.DesktopNotifier("os").send
            notify("checking")
            notify("done")
            self.assertEqual(run.call_count, 1)
            self.assertEqual(run.call_args.args[0][-2], "原神（国际服）")


class AppMountTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="app test ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.mount = self.root / ".local/share/genshin-app"
        self.helper = self.root / ".genshin-mount-app.local.sh"
        self.helper.touch(mode=0o700)
        patches = contextlib.ExitStack()
        self.addCleanup(patches.close)
        patches.enter_context(patch.object(ssd, "HERE", self.root))
        patches.enter_context(patch.object(Path, "home", return_value=self.root))
        patches.enter_context(patch.object(Path, "is_mount", return_value=True))
        self.tty = patches.enter_context(patch.object(sys.stdin, "isatty", return_value=False))
        self.run = patches.enter_context(patch.object(ssd.subprocess, "run"))
        self.unmounted = self.findmnt()
        self.mounted = self.findmnt(ssd.APP_UUID)

    def findmnt(self, uuid=None):
        filesystems = [] if not uuid else [dict(target=str(self.mount), uuid=uuid,
                                                fstype="ntfs3", fsroot="/")]
        return subprocess.CompletedProcess(["findmnt"], 0, json.dumps(dict(filesystems=filesystems)))

    def test_already_mounted_does_not_invoke_helper(self):
        self.run.return_value = self.mounted
        self.assertEqual(ssd.app_root(), self.mount / "GenshinSSD")
        self.assertEqual(self.run.call_count, 1)
        self.assertEqual(self.run.call_args.args[0][0], "findmnt")

    def test_noninteractive_helper_and_uuid_recheck(self):
        self.run.side_effect = [self.unmounted, None, self.mounted]
        self.assertEqual(ssd.app_root(), self.mount / "GenshinSSD")
        helper_call = self.run.call_args_list[1]
        self.assertEqual(helper_call.args, ([str(self.helper)],))
        self.assertTrue(helper_call.kwargs["check"])
        for stream in ("stdin", "stdout", "stderr"):
            self.assertEqual(helper_call.kwargs[stream], subprocess.DEVNULL)
        self.run.side_effect = [self.unmounted, None, self.findmnt("other-volume")]
        with self.assertRaisesRegex(ValueError, "未挂载"):
            ssd.app_root()
        self.assertFalse((self.mount / "GenshinSSD").exists())

    def test_unsafe_helper_or_nonempty_mountpoint_never_runs(self):
        self.run.return_value = self.unmounted
        self.helper.chmod(0o755)
        with self.assertRaisesRegex(ValueError, "权限 700"):
            ssd.app_root()
        other = self.helper.rename(self.root / "other")
        other.chmod(0o700)
        self.helper.symlink_to(other)
        with self.assertRaisesRegex(ValueError, "普通文件"):
            ssd.app_root()
        self.helper.unlink()
        other.rename(self.helper)
        self.mount.mkdir(parents=True, exist_ok=True)
        (self.mount / "personal").touch()
        with self.assertRaisesRegex(ValueError, "挂载点非空"):
            ssd.app_root()
        self.assertEqual(self.run.call_count, 3)

    def test_without_helper_only_prompt_in_terminal(self):
        self.helper.unlink()
        self.run.return_value = self.unmounted
        with self.assertRaisesRegex(ValueError, "未挂载"):
            ssd.app_root()
        self.assertEqual(self.run.call_count, 1)
        self.tty.return_value = True
        self.run.side_effect = [self.unmounted, None, self.mounted]
        self.assertEqual(ssd.app_root(), self.mount / "GenshinSSD")
        self.assertEqual(self.run.call_args_list[-2].args[0][:2], ["sudo", "mount"])


class CacheTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="ssd test ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.game = self.root / "Genshin Impact Game"
        self.source = self.game / "GenshinImpact_Data/StreamingAssets/AssetBundles"
        self.cache = self.root / "ssd/os"
        self.block = self.source / "blocks/00/a.blk"
        self.block.parent.mkdir(parents=True)
        self.block.write_bytes(b"one")
        self.manifest()
        self.logs = []

    def manifest(self):
        entry = dict(remoteName=self.block.relative_to(self.game).as_posix(),
                     fileSize=self.block.stat().st_size,
                     md5=hashlib.md5(self.block.read_bytes(), usedforsecurity=False).hexdigest())
        (self.game / "pkg_version").write_text(json.dumps(entry) + "\n")

    def sync(self):
        return ssd.sync(self.game, self.source, self.cache, self.logs.append)

    def test_incremental_and_manifest_change_with_identical_metadata(self):
        extra = self.source / "other.blk"
        extra.write_bytes(b"extra")
        target = self.sync()
        dest = target / "blocks/00/a.blk"
        self.assertEqual((target / extra.name).read_bytes(), b"extra")
        self.assertTrue(any("100.00%" in line and "2/2" in line for line in self.logs))
        with patch.object(ssd, "copy_file") as copy:
            self.sync()
            copy.assert_not_called()
        before = self.block.stat()
        self.block.write_bytes(b"two")
        os.utime(self.block, ns=(before.st_atime_ns, before.st_mtime_ns))
        self.manifest()
        self.sync()
        self.assertEqual(dest.read_bytes(), b"two")
        self.assertIn("跳过 1", self.logs[-1])
        extra.rename(self.game / "removed_by_updater")
        self.sync()
        self.assertFalse((target / extra.name).exists())
        self.assertEqual((self.cache / "retired/other.blk").read_bytes(), b"extra")
        self.assertEqual(self.block.read_bytes(), b"two")

    def test_failed_copy_keeps_last_good_file_and_can_resume(self):
        dest = self.sync() / "blocks/00/a.blk"
        self.block.write_bytes(b"two")
        self.manifest()
        self.block.write_bytes(b"bad")
        with self.assertRaisesRegex(ValueError, "校验失败"):
            self.sync()
        self.assertEqual(dest.read_bytes(), b"one")
        self.assertEqual(self.block.read_bytes(), b"bad")
        self.block.write_bytes(b"two")
        self.sync()
        self.assertEqual(dest.read_bytes(), b"two")

    def test_refuse_missing_files_unmanaged_cache_and_symlinks(self):
        self.cache.mkdir(parents=True)
        saved = self.cache / "personal"
        saved.write_bytes(b"private")
        with self.assertRaisesRegex(ValueError, "不是本脚本"):
            self.sync()
        self.assertEqual(saved.read_bytes(), b"private")
        with self.assertRaisesRegex(ValueError, "重叠"):
            ssd.sync(self.game, self.source, self.game / "nested", self.logs.append)
        self.block.rename(self.game / "outside")
        with self.assertRaisesRegex(ValueError, "资源缺失"):
            self.sync()
        self.block.symlink_to(self.game / "outside")
        with self.assertRaisesRegex(ValueError, "符号链接"):
            self.sync()

    def test_progress_and_sync_only_for_both_wrappers(self):
        for region, new in (("os", "genshin-spritz-ssd.sh"), ("cn", "genshin-spritz-cn-ssd.sh")):
            folder = self.game / ssd.REGIONS[region][1]
            if not folder.exists():
                self.source.parents[1].rename(folder)
                self.block = folder / "StreamingAssets/AssetBundles/blocks/00/a.blk"
                self.manifest()
            for name in (new, "genshin_ssd.py"):
                shutil.copy2(ssd.HERE / name, self.root)
            env = dict(PATH=os.environ["PATH"], GENSHIN_GAME_DIR=str(self.game),
                       GENSHIN_SSD_ROOT=str(self.cache.parent))
            for flag in ("--sync-only", "--progress"):
                result = subprocess.run([self.root / new, flag], env=env, cwd=self.root,
                                        capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                self.assertIn("同步完成", result.stdout)
            self.assertTrue((self.root / f"genshin-spritz/ssd-{region}.log").is_file())
            self.assertEqual((self.cache.parent / region / "AssetBundles/blocks/00/a.blk").read_bytes(), b"one")

    def test_insufficient_space_no_launch_in_sync_only_and_fallback_otherwise(self):
        with patch.object(ssd, "HERE", self.root), patch.dict(
            ssd.REGIONS, os=(str(self.game), "GenshinImpact_Data", "original.sh")
        ), patch.dict(os.environ, {"GENSHIN_SSD_ROOT": str(self.cache.parent)}, clear=True), \
                patch.object(ssd.shutil, "disk_usage") as usage, \
                patch.object(ssd.subprocess, "call", return_value=42) as launch, \
                patch.object(ssd.DesktopNotifier, "send") as notify, \
                contextlib.redirect_stdout(io.StringIO()):
            usage.return_value.free = 0
            self.assertEqual(ssd.main("os", ["--sync-only"]), 1)
            launch.assert_not_called()
            self.assertIn("同步失败", notify.call_args.args[0])
            self.assertEqual(ssd.main("os", ["arg with spaces"]), 42)
            self.assertIn("移动硬盘", notify.call_args.args[0])
            launch.assert_called_once_with([str(self.root / "original.sh"), "arg with spaces"])

    def test_notifications_follow_sync_and_launch(self):
        with patch.object(ssd, "HERE", self.root), patch.dict(
            ssd.REGIONS, os=(str(self.game), "GenshinImpact_Data", "original.sh")
        ), patch.dict(os.environ, {"GENSHIN_SSD_ROOT": str(self.cache.parent)}, clear=True), \
                patch.object(ssd.DesktopNotifier, "send") as notify, \
                patch.object(ssd.subprocess, "run"), patch.object(ssd.subprocess, "call", return_value=0) as launch, \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(ssd.main("os", ["--sync-only"]), 0)
            self.assertIn("检查", notify.call_args_list[0].args[0])
            self.assertEqual(notify.call_args_list[1].args[1], 0)
            self.assertIn("同步完成", notify.call_args.args[0])
            launch.assert_not_called()
            notify.reset_mock()
            self.assertEqual(ssd.main("os", []), 0)
            self.assertEqual(notify.call_count, 2)
            self.assertIn("正在启动游戏", notify.call_args.args[0])
            launch.assert_called_once()

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("bwrap"), "needs Linux bubblewrap")
    def test_process_scoped_read_only_mount_and_argument_forwarding(self):
        if subprocess.call(["bwrap", "--dev-bind", "/", "/", "--", "true"]):
            self.skipTest("mount namespaces unavailable")
        original = self.root / "test.sh"
        original.write_text("""#!/bin/sh
set -eu
test "$1" = 'two words'
test "$2" -ef "$3"
test ! -w "$2"
exit 17
""")
        original.chmod(0o700)
        dest = self.cache / "AssetBundles/blocks/00/a.blk"
        with patch.object(ssd, "HERE", self.root), patch.dict(
            ssd.REGIONS, os=(str(self.game), "GenshinImpact_Data", original.name)
        ), patch.dict(os.environ, {"GENSHIN_SSD_ROOT": str(self.cache.parent),
                                   "PATH": os.environ["PATH"]}, clear=True), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(ssd.main("os", ["two words", str(self.block), str(dest)]), 17)
        self.assertFalse(self.block.samefile(dest))
        self.assertEqual(self.block.read_bytes(), b"one")
