//! The installed package this binary runs from, as `packaging/build.mjs` lays it out: the
//! resources folder beside the binary (`Contents/Resources` in a macOS bundle) with the Node
//! runtime, the server, `app-update.yml` and `package-type`, as electron-builder writes them for
//! the Electron app.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The binary's path when it started; an update can replace the file under a running process.
static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();

pub fn exe() -> Option<&'static Path> {
    EXE.get_or_init(|| std::env::current_exe().ok().and_then(|exe| exe.canonicalize().ok().or(Some(exe))))
        .as_deref()
}

/// `process.resourcesPath` of a packaged build; `None` when running from a checkout.
pub fn resources() -> Option<&'static Path> {
    static RESOURCES: OnceLock<Option<PathBuf>> = OnceLock::new();
    RESOURCES
        .get_or_init(|| match std::env::var_os("T3CODE_RESOURCES_DIR") {
            Some(dir) => Some(PathBuf::from(dir)).filter(|dir| server_entry_in(dir).exists()),
            None => resources_for(exe()?, cfg!(target_os = "macos")),
        })
        .as_deref()
}

/// The resources folder beside `exe` (`Contents/Resources` for a macOS bundle's binary), when
/// it holds the server.
pub fn resources_for(exe: &Path, mac: bool) -> Option<PathBuf> {
    let parent = exe.parent()?;
    let dir = if mac { parent.parent()?.join("Resources") } else { parent.join("resources") };
    server_entry_in(&dir).exists().then_some(dir)
}

fn server_entry_in(resources: &Path) -> PathBuf {
    resources.join("server").join("dist").join("bin.mjs")
}

/// The bundled server's entry point.
pub fn server_entry() -> Option<PathBuf> {
    resources().map(server_entry_in)
}

/// The Node runtime that runs the bundled server, as Electron runs it as Node.
pub fn node() -> Option<PathBuf> {
    let name = if cfg!(target_os = "windows") { "node.exe" } else { "node" };
    Some(resources()?.join("node").join(name)).filter(|path| path.exists())
}

/// Where electron-updater keeps a feed: `app-update.yml`'s provider and URL.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedConfig {
    pub url: String,
    pub cache_dir_name: String,
}

/// `app-update.yml`, which the build writes only when a feed is configured. Only the generic
/// provider is read; the native build writes no other.
pub fn parse_feed_config(text: &str) -> Option<FeedConfig> {
    let value = super::yaml::parse(text).ok()?;
    if value.get("provider").and_then(|p| p.as_str()) != Some("generic") {
        return None;
    }
    Some(FeedConfig {
        url: value.get("url")?.as_str()?.to_owned(),
        cache_dir_name: value
            .get("updaterCacheDirName")
            .and_then(|n| n.as_str())
            .filter(|n| !n.is_empty() && !n.contains(['/', '\\', '.']))
            .unwrap_or(env!("T3_UPDATER_CACHE_DIR_NAME"))
            .to_owned(),
    })
}

pub fn feed_config() -> Option<FeedConfig> {
    parse_feed_config(&std::fs::read_to_string(resources()?.join("app-update.yml")).ok()?)
}

/// What replaces this install: the format electron-updater picks for the platform.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `$APPIMAGE`, the file the AppImage runtime mounted.
    AppImage(PathBuf),
    /// A `.deb` install, which `resources/package-type` names.
    Deb,
    /// The `.app` bundle, replaced from the release's zip.
    MacApp(PathBuf),
    /// An NSIS install, replaced by running the next installer.
    Nsis,
    /// Linux without an AppImage or `.deb`, which nothing updates.
    Unmanaged,
}

pub fn kind() -> Kind {
    if cfg!(target_os = "macos") {
        return exe()
            .and_then(|exe| exe.ancestors().find(|dir| dir.extension().is_some_and(|e| e == "app")))
            .map_or(Kind::Unmanaged, |bundle| Kind::MacApp(bundle.to_owned()));
    }
    if cfg!(target_os = "windows") {
        return Kind::Nsis;
    }
    if let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from)
        && appimage.is_absolute()
    {
        return Kind::AppImage(appimage);
    }
    let deb = resources()
        .and_then(|dir| std::fs::read_to_string(dir.join("package-type")).ok())
        .is_some_and(|kind| kind.trim() == "deb");
    if deb { Kind::Deb } else { Kind::Unmanaged }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_server_and_node_beside_each_platforms_binary() {
        let root = std::env::temp_dir().join(format!("t3-package-{}", uuid::Uuid::new_v4()));
        let lay_out = |resources: &Path| {
            std::fs::create_dir_all(resources.join("server/dist")).unwrap();
            std::fs::write(resources.join("server/dist/bin.mjs"), "").unwrap();
        };
        let deb = root.join("opt/T3 Code (Beta)");
        lay_out(&deb.join("resources"));
        assert_eq!(resources_for(&deb.join("t3code"), false), Some(deb.join("resources")));
        let app = root.join("T3 Code (Beta).app/Contents");
        lay_out(&app.join("Resources"));
        assert_eq!(resources_for(&app.join("MacOS/T3 Code (Beta)"), true), Some(app.join("Resources")));
        assert_eq!(resources_for(&root.join("checkout/target/debug/t3-desktop"), false), None);
        assert_eq!(
            server_entry_in(&deb.join("resources")),
            root.join("opt/T3 Code (Beta)/resources/server/dist/bin.mjs")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `product.json` keeps the Electron app's identity: its build script and package name the
    /// same ids, names, metadata and usage descriptions.
    #[test]
    fn product_identity_matches_the_electron_build() {
        let product: serde_json::Value = serde_json::from_str(include_str!("../../packaging/product.json")).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../desktop");
        let script = std::fs::read_to_string(root.join("../../scripts/build-desktop-artifact.ts")).unwrap();
        let package: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("package.json")).unwrap()).unwrap();
        assert_eq!(product["productName"], package["productName"]);
        let quoted = |key: &str| format!("\"{}\"", product[key].as_str().unwrap());
        for key in ["appId", "nightlyProductName", "executableName", "desktopName", "description", "synopsis", "maintainer", "license", "homepage", "author"] {
            assert!(script.contains(&quoted(key)), "{key} differs from scripts/build-desktop-artifact.ts");
        }
        for name in [&product["artifactName"], &product["nightlyArtifactName"]] {
            assert!(script.contains(&format!("\"{}-${{arch}}.${{ext}}\"", name.as_str().unwrap())));
        }
        assert!(script.contains(&format!("category: \"{}\"", product["mac"]["category"].as_str().unwrap())));
        for (key, value) in product["mac"]["infoPlist"].as_object().unwrap() {
            if let Some(text) = value.as_str() {
                assert!(script.contains(&format!("{key}:\n          \"{text}\"")), "{key} differs");
            }
        }
        assert!(script.contains("schemes: [\"t3code\", \"t3code-dev\"]"));
        assert_eq!(product["protocols"][0]["schemes"], serde_json::json!(["t3code", "t3code-dev"]));
    }

    #[test]
    fn reads_the_generic_feed_electron_builder_writes() {
        let config = "provider: generic\nurl: https://example.com/feed\nupdaterCacheDirName: t3code-updater\n";
        assert_eq!(
            parse_feed_config(config),
            Some(FeedConfig { url: "https://example.com/feed".into(), cache_dir_name: "t3code-updater".into() })
        );
        let unnamed = parse_feed_config("provider: generic\nurl: http://localhost:3000\nupdaterCacheDirName: ../x\n").unwrap();
        assert_eq!(unnamed.cache_dir_name, env!("T3_UPDATER_CACHE_DIR_NAME"));
        assert_eq!(parse_feed_config("owner: pingdotgg\nrepo: t3code\nprovider: github\n"), None);
        assert_eq!(parse_feed_config("provider: generic\n"), None);
    }
}
