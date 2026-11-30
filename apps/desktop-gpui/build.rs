//! Embeds `assets/lucide/*.svg` (written by `scripts/sync-lucide.mjs`) as `icons/<name>.svg`, the
//! paths gpui-kit's `IconName` resolves to, `assets/file-icons/*.svg` (written by
//! `scripts/sync-file-icons.mjs`) as `file-icons/<name>.svg`, and the web app's translation
//! catalogs.

use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // The product version is the Electron app's, so a release bump reaches this client too.
    let package = root.join("../desktop/package.json");
    println!("cargo:rerun-if-changed={}", package.display());
    let manifest = fs::read_to_string(&package).expect("apps/desktop/package.json");
    let version = manifest
        .lines()
        .find_map(|line| line.trim().strip_prefix("\"version\":"))
        .and_then(|value| value.trim().trim_end_matches(',').trim().strip_prefix('"'))
        .and_then(|value| value.strip_suffix('"'))
        .expect("a version in apps/desktop/package.json");
    println!("cargo:rustc-env=T3_APP_VERSION={version}");
    let mut code = String::new();
    for (table, dir, prefix) in [
        ("LUCIDE", "assets/lucide", "icons"),
        ("FILE_ICONS", "assets/file-icons", "file-icons"),
    ] {
        println!("cargo:rerun-if-changed={dir}");
        let mut icons: Vec<PathBuf> = fs::read_dir(root.join(dir))
            .expect(dir)
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "svg"))
            .collect();
        icons.sort();
        writeln!(code, "pub static {table}: &[(&str, &[u8])] = &[").unwrap();
        for path in icons {
            let name = path.file_name().unwrap().to_str().unwrap();
            writeln!(code, "    (\"{prefix}/{name}\", include_bytes!({path:?})),").unwrap();
        }
        code.push_str("];\n");
    }
    write_fresh(out.join("lucide.rs"), code);

    // gt catalogs: hash of the English source → message, one file per locale.
    let catalogs = root.join("../web/src/i18n/translations");
    println!("cargo:rerun-if-changed={}", catalogs.display());
    let mut locales: Vec<PathBuf> = fs::read_dir(&catalogs)
        .expect("apps/web/src/i18n/translations")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    locales.sort();
    let mut code = String::from("pub static CATALOGS: &[(&str, &[u8])] = &[\n");
    for path in locales {
        let locale = path.file_stem().unwrap().to_str().unwrap();
        writeln!(code, "    ({locale:?}, include_bytes!({path:?})),").unwrap();
    }
    code.push_str("];\n");
    write_fresh(out.join("i18n.rs"), code);
}

/// Replaces the file rather than writing through it: a `target/` copied with hard links would
/// otherwise share the generated code between checkouts.
fn write_fresh(path: PathBuf, code: String) {
    let _ = fs::remove_file(&path);
    fs::write(path, code).unwrap();
}
