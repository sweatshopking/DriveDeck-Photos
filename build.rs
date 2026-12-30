fn main() {
    println!("cargo:rerun-if-changed=po");
    let config = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("po")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI failed to compile");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        in_the_program();
    }
}

/// What Windows shows of a program file: its icon, version and name; and that it copes with long paths.
fn in_the_program() {
    use std::{env, fs, path::Path, process::Command};
    println!("cargo:rerun-if-changed=packaging/windows");
    let get = |name: &str| env::var(name).unwrap_or_default();
    // (the compiler that Photos is built with on Windows brings this along; with another one, it goes without)
    if get("CARGO_CFG_TARGET_ENV") != "gnu" {
        return;
    }
    let (root, out) = (get("CARGO_MANIFEST_DIR"), get("OUT_DIR"));
    let version = get("CARGO_PKG_VERSION");
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(|n| get(&format!("CARGO_PKG_VERSION_{n}")));
    let numbers = format!("{},0", numbers.join(","));
    let text = format!(
        r#"#pragma code_page(65001)
1 ICON "{root}/packaging/windows/drivedeck-photos.ico"
1 24 "{root}/packaging/windows/drivedeck-photos.manifest"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
{{ BLOCK "StringFileInfo" {{ BLOCK "040904B0" {{
  VALUE "ProductName", "DriveDeck Photos"
  VALUE "FileDescription", "DriveDeck Photos"
  VALUE "ProductVersion", "{version}"
  VALUE "FileVersion", "{version}"
  VALUE "OriginalFilename", "drivedeck-photos.exe"
  VALUE "LegalCopyright", "GPL-3.0-or-later"
}} }} BLOCK "VarFileInfo" {{ VALUE "Translation", 0x409, 1200 }} }}
"#,
        root = root.replace('\\', "/")
    );
    let (from, to) = (
        Path::new(&out).join("photos.rc"),
        Path::new(&out).join("photos-res.o"),
    );
    fs::write(&from, text).unwrap();
    let windres = format!("{}-w64-mingw32-windres", get("CARGO_CFG_TARGET_ARCH"));
    let done = Command::new(windres)
        .arg("-i")
        .arg(&from)
        .arg("-o")
        .arg(&to)
        .status();
    assert!(
        done.is_ok_and(|s| s.success()),
        "windres couldn't make the program's icon and version"
    );
    println!("cargo:rustc-link-arg-bins={}", to.display());
}
