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
    product_identity(&root);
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
    write_fresh(out.join("lucide_all.rs"), lucide_all(&root));

    // gt catalogs: hash of the English source → message, one zlib stream per locale (the JSON is
    // 9 MB; compressed it is 3 MB of the binary, and only the active locale is ever inflated).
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
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut encoder, &fs::read(&path).unwrap()).unwrap();
        let packed = out.join(format!("catalog-{locale}.zlib"));
        let _ = fs::remove_file(&packed);
        fs::write(&packed, encoder.finish().unwrap()).unwrap();
        writeln!(code, "    ({locale:?}, include_bytes!({packed:?})),").unwrap();
    }
    code.push_str("];\n");
    write_fresh(out.join("i18n.rs"), code);

    // SSH environments run `packages/ssh`'s remote shell and Node scripts, taken from their
    // source as written so the two clients launch remote servers the same way.
    // Through `../desktop`, as above, so a copy of the crate beside linked app folders builds.
    let tunnel = root.join("../desktop/../../packages/ssh/src/tunnel.ts");
    println!("cargo:rerun-if-changed={}", tunnel.display());
    let source = fs::read_to_string(&tunnel).expect("packages/ssh/src/tunnel.ts");
    let mut code = String::new();
    for name in [
        "REMOTE_PICK_PORT_SCRIPT",
        "REMOTE_WAIT_READY_SCRIPT",
        "REMOTE_NODE_ENV_SCRIPT",
        "REMOTE_RUNNER_SCRIPT",
        "REMOTE_MANAGED_SERVER_RUNNING_SCRIPT",
        "REMOTE_ENSURE_T3_HOME_SCRIPT",
        "REMOTE_LAUNCH_SCRIPT",
        "REMOTE_PAIRING_SCRIPT",
        "REMOTE_STOP_SCRIPT",
    ] {
        let script = template_literal(&source, name).unwrap_or_else(|| panic!("{name} in tunnel.ts"));
        writeln!(code, "pub const {name}: &str = {script:?};").unwrap();
    }
    write_fresh(out.join("ssh_scripts.rs"), code);
}

/// The text of `const NAME = `...``: a template literal without interpolations, with its
/// escapes undone.
fn template_literal(source: &str, name: &str) -> Option<String> {
    let start = source.find(&format!("const {name} = `"))? + name.len() + 10;
    let mut out = String::new();
    let mut chars = source[start..].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '`' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '\n' => {}
                other => out.push(other),
            },
            '$' if chars.peek() == Some(&'{') => panic!("{name} interpolates; it cannot be copied"),
            other => out.push(other),
        }
    }
    None
}

/// The names and ids `packaging/product.json` gives the app, as `T3_<KEY>` variables, so the
/// packages and the running app read the same product identity.
fn product_identity(root: &std::path::Path) {
    let path = root.join("packaging/product.json");
    println!("cargo:rerun-if-changed={}", path.display());
    let text = fs::read_to_string(&path).expect("packaging/product.json");
    for (key, var) in [
        ("appId", "T3_APP_ID"),
        ("displayName", "T3_DISPLAY_NAME"),
        ("desktopName", "T3_DESKTOP_NAME"),
        ("productName", "T3_PRODUCT_NAME"),
        ("nightlyProductName", "T3_NIGHTLY_PRODUCT_NAME"),
        ("executableName", "T3_EXECUTABLE_NAME"),
        ("updaterCacheDirName", "T3_UPDATER_CACHE_DIR_NAME"),
        ("releaseRepository", "T3_RELEASE_REPOSITORY"),
    ] {
        let value = text
            .lines()
            .find_map(|line| line.trim().strip_prefix(&format!("\"{key}\":")))
            .and_then(|value| value.trim().trim_end_matches(',').trim().strip_prefix('"'))
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or_else(|| panic!("a top-level \"{key}\" string in packaging/product.json"));
        println!("cargo:rustc-env={var}={value}");
    }
}

/// Replaces the file rather than writing through it: a `target/` copied with hard links would
/// otherwise share the generated code between checkouts.
fn write_fresh(path: PathBuf, code: String) {
    let _ = fs::remove_file(&path);
    fs::write(path, code).unwrap();
}

/// Every Lucide icon the web's project icon picker offers (`lib/lucideIconByName.ts`), read from
/// the lucide-react apps/web ships: each icon file's SVG children, the canonical names in
/// `Object.keys(icons)` order, and every export name (aliases included) for saved overrides.
fn lucide_all(root: &std::path::Path) -> String {
    let esm = root.join("../web/node_modules/lucide-react/dist/esm");
    println!("cargo:rerun-if-changed={}", esm.join("lucide-react.js").display());
    let read = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
    let exports = |text: &str| -> Vec<(String, String)> {
        text.lines()
            .filter_map(|line| {
                let names = line.strip_prefix("export { ")?.split_once(" } from './")?;
                let file = names.1.strip_prefix("icons/").unwrap_or(names.1);
                let file = file.split_once(".js'")?.0.to_owned();
                Some(
                    names
                        .0
                        .split(", ")
                        .filter_map(|n| n.strip_prefix("default as "))
                        .map(|n| (n.to_owned(), file.clone()))
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .collect()
    };
    let mut aliases = exports(&read(esm.join("lucide-react.js")));
    aliases.sort();
    aliases.dedup();
    let mut canonical = exports(&read(esm.join("icons/index.js")));
    canonical.sort();
    let mut files: Vec<String> = canonical.iter().map(|(_, f)| f.clone()).collect();
    files.extend(aliases.iter().map(|(_, f)| f.clone()));
    files.sort();
    files.dedup();
    let mut code = String::from("pub static LUCIDE_ALL_FILES: &[(&str, &str)] = &[\n");
    for file in &files {
        if let Some(svg) = icon_node(&read(esm.join(format!("icons/{file}.js")))) {
            writeln!(code, "    ({file:?}, {svg:?}),").unwrap();
        }
    }
    code.push_str("];\npub static LUCIDE_ALL_NAMES: &[(&str, &str)] = &[\n");
    for (pascal, file) in &canonical {
        writeln!(code, "    ({:?}, {file:?}),", kebab(pascal)).unwrap();
    }
    code.push_str("];\npub static LUCIDE_ALL_ALIASES: &[(&str, &str)] = &[\n");
    for (pascal, file) in &aliases {
        writeln!(code, "    ({pascal:?}, {file:?}),").unwrap();
    }
    code.push_str("];\n");
    code
}

/// `toKebabName`: `Code2` is `code-2`, `ArrowDown01` is `arrow-down-01`.
fn kebab(pascal: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let chars: Vec<char> = pascal.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        if chars[i].is_ascii_uppercase() {
            i += 1;
        } else if chars[i].is_ascii_digit() {
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
        } else {
            i += 1;
            continue;
        }
        while i < chars.len() && chars[i].is_ascii_lowercase() {
            i += 1;
        }
        parts.push(chars[start..i].iter().collect::<String>().to_lowercase());
    }
    parts.join("-")
}

/// An icon file's `__iconNode` as SVG children, `key` dropped and attributes in kebab case.
fn icon_node(source: &str) -> Option<String> {
    let start = source.find("const __iconNode = [")? + "const __iconNode = [".len();
    let text: Vec<char> = source[start..].chars().collect();
    let mut i = 0;
    let skip = |i: &mut usize| {
        while *i < text.len() && (text[*i].is_whitespace() || text[*i] == ',') {
            *i += 1;
        }
    };
    let string = |i: &mut usize| -> Option<String> {
        if text.get(*i) != Some(&'"') {
            return None;
        }
        *i += 1;
        let begin = *i;
        while *i < text.len() && text[*i] != '"' {
            *i += 1;
        }
        let value: String = text[begin..*i].iter().collect();
        *i += 1;
        Some(value)
    };
    let mut svg = String::new();
    loop {
        skip(&mut i);
        match text.get(i)? {
            ']' => break,
            '[' => i += 1,
            _ => return None,
        }
        skip(&mut i);
        let tag = string(&mut i)?;
        skip(&mut i);
        if text.get(i) != Some(&'{') {
            return None;
        }
        i += 1;
        let mut attributes = String::new();
        loop {
            skip(&mut i);
            if text.get(i) == Some(&'}') {
                i += 1;
                break;
            }
            let key = if text.get(i) == Some(&'"') {
                string(&mut i)?
            } else {
                let begin = i;
                while i < text.len() && (text[i].is_alphanumeric() || text[i] == '_') {
                    i += 1;
                }
                text[begin..i].iter().collect()
            };
            while i < text.len() && (text[i].is_whitespace() || text[i] == ':') {
                i += 1;
            }
            let value = match string(&mut i) {
                Some(value) => value,
                None => {
                    let begin = i;
                    while i < text.len() && !matches!(text[i], ',' | '}') && !text[i].is_whitespace() {
                        i += 1;
                    }
                    text[begin..i].iter().collect()
                }
            };
            if key != "key" {
                let mut name = String::new();
                for c in key.chars() {
                    if c.is_ascii_uppercase() {
                        name.push('-');
                        name.push(c.to_ascii_lowercase());
                    } else {
                        name.push(c);
                    }
                }
                write!(attributes, " {name}=\"{value}\"").unwrap();
            }
        }
        skip(&mut i);
        if text.get(i) != Some(&']') {
            return None;
        }
        i += 1;
        write!(svg, "<{tag}{attributes}/>").unwrap();
    }
    Some(svg)
}
