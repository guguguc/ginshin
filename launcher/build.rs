use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn probe(program: &Path) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn find_in_dir(dir: &Path, names: &[&str], depth: usize) -> Option<PathBuf> {
    if depth == 0 || !dir.is_dir() {
        return None;
    }
    for name in names {
        let candidate = dir.join(name);
        if candidate.is_file() && probe(&candidate) {
            return Some(candidate);
        }
    }
    let mut entries: Vec<_> = fs::read_dir(dir).ok()?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir()
            && let Some(found) = find_in_dir(&path, names, depth - 1)
        {
            return Some(found);
        }
    }
    None
}

fn compiler() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("GINSHIN_MINGW_CXX").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(explicit);
        if probe(&path) {
            return Some(path);
        }
        panic!("GINSHIN_MINGW_CXX is not an executable compiler: {}", path.display());
    }
    let names = [
        "x86_64-w64-mingw32-g++",
        "x86_64-w64-mingw32-clang++",
    ];
    for name in names {
        let path = PathBuf::from(name);
        if probe(&path) {
            return Some(path);
        }
    }
    let home = env::var_os("HOME").map(PathBuf::from)?;
    let root = home.join(".local/share/genshin-spritz-mac");
    find_in_dir(&root, &names, 5)
}

fn main() {
    println!("cargo:rerun-if-changed=wine-helper/helper.cpp");
    println!("cargo:rerun-if-changed=wine-helper/wine_helper.prebuilt.exe");
    println!("cargo:rerun-if-env-changed=GINSHIN_WINE_HELPER");
    println!("cargo:rerun-if-env-changed=GINSHIN_REBUILD_WINE_HELPER");
    println!("cargo:rerun-if-env-changed=GINSHIN_MINGW_CXX");
    if env::var_os("CARGO_CFG_UNIX").is_none() {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("wine_helper.exe");
    if let Some(explicit) = env::var_os("GINSHIN_WINE_HELPER").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(explicit);
        fs::copy(&path, &out)
            .unwrap_or_else(|e| panic!("failed to copy GINSHIN_WINE_HELPER ({}): {e}", path.display()));
        return;
    }
    let rebuild = env::var_os("GINSHIN_REBUILD_WINE_HELPER")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let prebuilt = Path::new("wine-helper/wine_helper.prebuilt.exe");
    if !rebuild && prebuilt.is_file() {
        fs::copy(prebuilt, &out)
            .unwrap_or_else(|e| panic!("failed to copy {}: {e}", prebuilt.display()));
        return;
    }
    let cxx = compiler().expect(
        "mingw-w64 C++ compiler not found (use prebuilt wine-helper/wine_helper.prebuilt.exe, install mingw-w64-gcc, or set GINSHIN_MINGW_CXX / GINSHIN_WINE_HELPER)",
    );
    let status = Command::new(&cxx)
        .arg("wine-helper/helper.cpp")
        .arg("-o")
        .arg(&out)
        .args([
            "-std=c++17",
            "-Os",
            "-s",
            "-fno-exceptions",
            "-fno-rtti",
            "-static",
            "-static-libgcc",
            "-static-libstdc++",
            "-Wl,--subsystem,console",
            "-lkernel32",
        ])
        .status()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", cxx.display()));
    assert!(status.success(), "failed to compile wine helper with {}", cxx.display());
}
