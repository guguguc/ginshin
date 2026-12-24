"""Offline tests for the command-line frontend and real --local engine."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


CLI = Path(__file__).resolve().parents[1] / "genshin-update"


class Paths(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = dict(os.environ, XDG_CONFIG_HOME=tmp.name, HOME=tmp.name)
        self.config = self.root / "genshin-update/paths.json"

    def cli(self, *args, success=True):
        child = subprocess.run([CLI, *args], cwd=self.root, env=self.env, text=True,
                               capture_output=True, timeout=10)
        self.assertEqual(child.returncode == 0, success, child.stderr)
        return child.stdout if success else child.stderr

    def game(self, name, exe):
        directory = self.root / name
        managers = Path(exe + "_Data/globalgamemanagers")
        (directory / managers).parent.mkdir(parents=True)
        (directory / (exe + ".exe")).touch()
        data = bytes(4010) + b"7.3.0_" + bytes(11000)
        (directory / managers).write_bytes(data)
        entry = {"remoteName": str(managers), "fileSize": len(data),
                 "md5": hashlib.md5(data, usedforsecurity=False).hexdigest()}
        (directory / "pkg_version").write_text(json.dumps(entry))
        return directory

    def test_local_paths_and_temporary_override(self):
        cn = self.game("国服 Genshin Impact Game", "YuanShen")
        other = self.game("备份", "YuanShen")
        os_dir = self.game("global", "GenshinImpact")
        self.cli("--set-paths", "--cn-dir", cn, "--os-dir", os_dir)
        self.assertIn(str(cn), self.cli("--local", "cn"))
        self.assertIn(str(os_dir), self.cli("--local", "os"))
        self.assertIn(str(other), self.cli("--local", "cn", "--game-dir", other))
        self.assertIn(str(cn), self.cli("--local", "cn"))
        self.assertIn("未找到本服游戏", self.cli("--local", "os", "--game-dir", cn, success=False))

    def test_partial_save_and_reset(self):
        defaults = json.loads(self.cli("--show-config"))
        self.assertFalse(self.config.exists())
        self.cli("--set-paths", "--work-dir", "~/temp files", "--ssd-root", "/external/cache")
        result = json.loads(self.cli("--set-paths", "--speed-dir", "/external/test"))
        self.assertEqual(result, defaults | {"work_dir": str(self.root / "temp files"),
                                            "ssd_root": "/external/cache", "speed_dir": "/external/test"})
        self.assertFalse((self.root / "temp files").exists())
        self.assertEqual(self.config.stat().st_mode & 0o777, 0o600)
        result = json.loads(self.cli("--set-paths", "--ssd-root", ""))
        self.assertEqual(result["ssd_root"], "")
        self.assertEqual(result["speed_dir"], "/external/test")
        self.assertEqual(json.loads(self.cli("--reset-paths")), defaults)

    def test_rejects_bad_paths_and_does_not_ignore_corrupt_config(self):
        for path in ("relative", "/a/../b", "/tmp/a\nb", "/"):
            self.cli("--set-paths", "--cn-dir", path, success=False)
        self.assertFalse(self.config.exists())
        self.config.parent.mkdir()
        self.config.write_text("{")
        self.assertIn("--reset-paths", self.cli("--local", "cn", success=False))
        self.assertEqual(self.config.read_text(), "{")
        self.cli("--reset-paths")
        self.assertEqual(json.loads(self.config.read_text()), {})


if __name__ == "__main__":
    unittest.main()
