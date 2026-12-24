"""Headless UI smoke test: use a fake updater, no game files or network."""
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
import os
import subprocess
import tempfile
import time

loader = SourceFileLoader("updater", str(Path(__file__).resolve().parents[1] / "genshin-update"))
frontend = module_from_spec(spec_from_loader(loader.name, loader))
loader.exec_module(frontend)
GLib = frontend.GLib


def until(condition):
    deadline = time.monotonic() + 5
    while not condition():
        if time.monotonic() > deadline:
            raise TimeoutError("UI did not reach expected state")
        GLib.MainContext.default().iteration(False)
        time.sleep(0.005)


with tempfile.TemporaryDirectory() as tmp:
    frontend.CONFIG = Path(tmp) / "config/genshin-update/paths.json"
    fake = Path(tmp) / "updater"
    fake.write_text("""#!/usr/bin/env python3
import sys, os
from pathlib import Path
root = Path(__file__).parent
assert os.environ["GENSHIN_GAME_DIR"] == str(root / "国服 测试")
assert os.environ["GENSHIN_UPDATE_SSD_ROOT"] == str(root / "SSD")
assert Path(os.environ["TMPDIR"]).parent == root
assert sys.argv[1:5] == ["--desktop", "cn", "--downloads", "14"]
assert sys.argv[5:] in ([], ["--mode", "a"])
print("原神 · 国服  1.0.0")
print("正式版更新：1.0.0 → 1.1.0，预计下载 1.00 GiB")
print("CONFIRM\\t1.1.0", flush=True)
print(("confirmed" if input() == "1.1.0" else "cancelled") + (" A" if sys.argv[5:] else " Auto"))
""")
    fake.chmod(0o700)
    frontend.ENGINE = fake
    app = frontend.Updater()
    app.register()
    app.activate()
    assert app.count.get_selected() == 3
    app.region.set_selected(1)
    assert app.count.get_selected() == 7
    app.region.set_selected(0)
    assert app.count.get_selected() == 3
    app.region.set_selected(1)
    app.count.set_selected(13)
    assert app.auto.get_active()
    env = dict(os.environ, XDG_CONFIG_HOME=str(Path(tmp) / "config"))
    subprocess.run([frontend.ROOT / "genshin-update", "--set-paths", "--ssd-root", tmp + "/SSD",
                    "--work-dir", tmp],
                   check=True, env=env, capture_output=True)
    app.dirs.emit("activated")
    windows = frontend.Gtk.Window.get_toplevels()
    dialog = next(w for w in windows if isinstance(w, frontend.DirectorySettings))
    assert dialog.rows["ssd_root"].get_text() == tmp + "/SSD"
    dialog.rows["cn_dir"].set_text("relative")
    dialog.save()
    assert "绝对路径" in dialog.notice.get_text()
    dialog.rows["cn_dir"].set_text(tmp + "/国服 测试")
    dialog.save()
    assert app.dirs.get_subtitle() == tmp + "/国服 测试"
    assert app.count.get_selected() == 13
    output = subprocess.check_output([frontend.ROOT / "genshin-update", "--show-config"],
                                     text=True, env=env)
    assert tmp + "/国服 测试" in output
    for accept in (False, True):
        app.auto.set_active(not accept)
        app.action.emit("clicked")
        until(app.cancel.get_visible)
        assert "1.1.0" in app.action.get_label()
        assert not app.region.get_sensitive()
        assert not app.dirs.get_sensitive()
        assert not app.auto.get_sensitive()
        (app.action if accept else app.cancel).emit("clicked")
        until(lambda: not app.busy)
        assert app.status.get_text() == ("confirmed A" if accept else "cancelled Auto")
        assert app.auto.get_sensitive()
        assert app.dirs.get_sensitive()
    app.window.close()
    print("OK: shared CLI/GUI paths, OS 4+4, CN 8+8, manual 14+14, auto cancel and mode A confirm")
