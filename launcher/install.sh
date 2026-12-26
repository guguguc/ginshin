#!/usr/bin/env bash
# Build and install the native GPUI launcher.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

fail() {
    printf '安装失败 · %s\n' "$*" >&2
    exit 1
}

package_arch() {
    (( EUID != 0 )) || fail '请用普通用户运行 makepkg'
    if ! pacman -Qq base-devel >/dev/null 2>&1; then
        command -v sudo >/dev/null || fail '请先以管理员身份运行 pacman -S --needed base-devel'
        sudo pacman -S --needed base-devel
    fi
    # Keep makepkg's disposable src/ and pkg/ separate from the Rust sources.
    export PKGEXT=.pkg.tar.zst PKGDEST="$PWD/target/arch"
    export BUILDDIR="$PKGDEST/build"
    mkdir -p "$BUILDDIR"
    cd arch
    local package_file args=(--syncdeps --force)
    if [[ ${1:-} != --package-only ]]; then args+=(--install); fi
    makepkg "${args[@]}"
    package_file=$(makepkg --packagelist)
    [[ -s "$package_file" ]] || fail "找不到安装包 $package_file"
    printf '已生成安装包 %s\n' "$package_file"
}

[[ $# == 0 || ( $# == 1 && $1 == --package-only ) ]] || fail '用法 ./install.sh [--package-only]'
[[ -f ginshin.png && -f ../aagl-update/src/transaction.rs && -d ../macos ]] || fail '请保留完整仓库目录及启动器图标'
if ! command -v cargo >/dev/null; then
    export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
fi
platform=$(uname -s)
case "$platform" in
    Darwin)
        private_rust="$HOME/.local/share/genshin-spritz-mac/trial-dxmt-0.81/local-metal/rust/bin"
        if ! command -v cargo >/dev/null && [[ -x "$private_rust/cargo" ]]; then
            export PATH="$private_rust:$PATH"
        fi
        if [[ -z ${CARGO_HOME:-} && -d "$HOME/Repo/ginshin-cargo/registry" ]]; then
            export CARGO_HOME="$HOME/Repo/ginshin-cargo"
        fi
        ;;
    Linux)
        if [[ -f /etc/arch-release ]]; then
            package_arch "$@"
            exit 0
        fi
        ;;
    *) fail "不支持 $platform，仅支持 macOS 和 Linux" ;;
esac
[[ $# == 0 ]] || fail '--package-only 仅适用于 Arch Linux'
command -v cargo >/dev/null && command -v rustc >/dev/null || fail '请先安装 Rust 和 Cargo，参见 launcher/README.md'

target=${CARGO_TARGET_DIR:-$PWD/target}
jobs=${CARGO_BUILD_JOBS:-28}
printf '编译 Ginshin · %s · Release · %s 路并行\n' "$platform" "$jobs"
cargo build --locked --release --bin ginshin --target-dir "$target" -j "$jobs"
binary="$target/release/ginshin"
[[ -x "$binary" ]] || fail "未找到本机可执行文件 $binary"

install_macos() (
    local apps="$HOME/Applications" name='Ginshin 原神启动器.app'
    local dest="$apps/$name" size scale pixels suffix
    mkdir -p "$apps"
    if [[ -e "$dest" || -L "$dest" ]]; then
        [[ ! -L "$dest" && $(plutil -extract CFBundleIdentifier raw "$dest/Contents/Info.plist") == com.guguguc.ginshin ]] || fail "已有其他应用占用 $dest"
    fi
    stage=$(mktemp -d "$apps/.ginshin.XXXXXXXX")
    cleanup_macos() {
        if [[ -d "$stage/old.app" && ! -e "$dest" ]]; then
            mv "$stage/old.app" "$dest"
        fi
        if [[ ! -e "$stage/old.app" ]]; then rm -rf "$stage"; fi
    }
    trap cleanup_macos EXIT
    local app="$stage/$name" icons="$stage/ginshin.iconset"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons"
    install -m 755 "$binary" "$app/Contents/MacOS/ginshin"
    install -m 644 Info.plist "$app/Contents/Info.plist"
    for size in 16 32 128 256 512; do
        for scale in 1 2; do
            pixels=$((size * scale))
            suffix=''
            if [[ $scale == 2 ]]; then suffix='@2x'; fi
            sips -z "$pixels" "$pixels" ginshin.png --out "$icons/icon_${size}x${size}${suffix}.png" >/dev/null
        done
    done
    iconutil -c icns "$icons" -o "$app/Contents/Resources/genshin.icns"
    codesign --force --sign - --timestamp=none "$app"
    codesign --verify --strict "$app"
    if [[ -d "$dest" ]]; then mv "$dest" "$stage/old.app"; fi
    mv "$app" "$dest"
    trap - EXIT
    rm -rf "$stage"
    printf '已安装到 %s\n' "$dest"
)

install_linux() (
    local bin="$HOME/.local/bin" data="${XDG_DATA_HOME:-$HOME/.local/share}"
    local exe="$bin/ginshin" icon="$data/icons/ginshin.png" entry="$data/applications/ginshin.desktop"
    mkdir -p "$bin" "$data/icons" "$data/applications"
    stage=$(mktemp -d "$bin/.ginshin.XXXXXXXX")
    trap 'rm -rf "$stage"' EXIT
    install -m 755 "$binary" "$stage/ginshin"
    # Desktop Entry Exec quotes are parsed after string escapes and field codes.
    local quoted
    quoted=$(printf '%s' "$exe" | sed 's/[\\"`$]/\\&/g; s/\\/\\\\/g; s/%/%%/g')
    cat > "$stage/ginshin.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Ginshin
Name[zh_CN]=Ginshin 原神启动器
Exec="$quoted"
Icon=${icon//\\/\\\\}
Terminal=false
Categories=Game;
EOF
    if command -v desktop-file-validate >/dev/null; then
        desktop-file-validate "$stage/ginshin.desktop"
    fi
    install -m 644 ginshin.png "$icon"
    mv -fT "$stage/ginshin" "$exe"
    install -m 644 "$stage/ginshin.desktop" "$entry"
    printf '已安装到 %s\n应用菜单入口 %s\n' "$exe" "$entry"
)

if [[ "$platform" == Darwin ]]; then
    install_macos
else
    install_linux
fi
