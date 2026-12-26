#!/usr/bin/env python3
"""Replay the vendored Wine series offline. Only --apply changes a checkout."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parent


def bundle():
    verified = set()
    for line in (ROOT / 'SHA256SUMS').read_text().splitlines():
        digest, name = line.split('  ', 1)
        path = ROOT / name
        if path.resolve() != path or not path.is_relative_to(ROOT) or name in verified:
            raise ValueError(f'invalid checksum entry: {name}')
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f'SHA-256 mismatch: {name}')
        verified.add(name)
    manifest = json.loads((ROOT / 'MANIFEST.json').read_text())
    series = (ROOT / 'series').read_text().splitlines()
    # DXVK and the full driver checkout have independent patch sets.
    files = {p.relative_to(ROOT).as_posix() for p in ROOT.rglob('*.patch')
             if p.relative_to(ROOT).parts[0] not in {'dxvk', 'nvidia-macos-driver'}}
    if (series != manifest['patches'] or len(series) != len(files) or set(series) != files
            or len(series) != manifest['applied_patch_count']
            or not verified.issuperset(files | {'series', 'MANIFEST.json', 'LICENSE.spritz'})):
        raise ValueError('patch inventory, series, manifest or checksum list disagree')
    return manifest, series


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('wine', type=Path, help='root of a local Wine Git checkout')
    parser.add_argument('--previous', action='store_true', help='stop before the OpenGL fix (24 patches)')
    parser.add_argument('--apply', action='store_true', help='stage the verified changes in a clean checkout')
    args = parser.parse_args()
    manifest, series = bundle()
    if args.previous:
        series = series[:-1]
    wine = args.wine.expanduser().resolve()
    env = os.environ.copy()
    for key in ('GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_OBJECT_DIRECTORY',
                'GIT_ALTERNATE_OBJECT_DIRECTORIES', 'GIT_COMMON_DIR'):
        env.pop(key, None)
    env.update(GIT_NO_LAZY_FETCH='1', GIT_ALLOW_PROTOCOL='', GIT_NO_REPLACE_OBJECTS='1')

    def git(*args, data=None, environment=env):
        return subprocess.check_output(['git', *args], cwd=wine, env=environment, input=data)

    if Path(os.fsdecode(git('rev-parse', '--show-toplevel').strip())).resolve() != wine:
        raise ValueError('specify the root of the Wine checkout')
    base = manifest['wine_commit']
    if git('rev-parse', base + '^{tree}').decode().strip() != manifest['wine_tree']:
        raise ValueError('wrong Wine base tree')

    # Overlapping patches require sequential replay. Keep intermediate trees
    # and the scratch index out of the source checkout, even on failure.
    objects = wine / os.fsdecode(git('rev-parse', '--git-path', 'objects').strip())
    with tempfile.TemporaryDirectory() as temp:
        scratch = dict(env, GIT_INDEX_FILE=str(Path(temp) / 'index'), GIT_OBJECT_DIRECTORY=temp,
                       GIT_ALTERNATE_OBJECT_DIRECTORIES=str(objects.resolve()))
        git('read-tree', base, environment=scratch)
        for i, name in enumerate(series, 1):
            git('apply', '--cached', '--whitespace=nowarn', str(ROOT / name), environment=scratch)
            expected = manifest['trees_after_patch'].get(str(i))
            if expected:
                tree = git('write-tree', environment=scratch).decode().strip()
                if tree != expected:
                    raise ValueError(f'unexpected source tree after {name}: {tree}')
                print(f'{i} patches: {tree} OK')
        if not args.apply:
            return
        delta = git('diff', '--binary', '--no-ext-diff', '--no-textconv', '--no-renames',
                    '--src-prefix=a/', '--dst-prefix=b/', base, tree, environment=scratch)

    if git('rev-parse', 'HEAD').decode().strip() != base or git('status', '--porcelain'):
        raise ValueError(f'--apply requires a clean Wine checkout at {base}')
    git('apply', '--index', '--whitespace=nowarn', '-', data=delta)
    if git('write-tree').decode().strip() != tree:
        raise ValueError('unexpected staged tree; inspect git diff --cached')
    print(f'Staged {len(series)} patches in {wine}')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
        raise SystemExit(f'error: {exc}') from exc
