#!/usr/bin/env node
// Packages the native client into the Electron app's installers: stages the app folder (client,
// Node runtime, server bundle, helpers), then runs electron-builder --prepackaged with Electron's
// own config. `node packaging/build.mjs --platform linux --arch x64 --binary <path>`
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import * as NodeUtil from "node:util";

// oxlint-disable-next-line t3code/no-global-process-runtime -- Standalone packaging tooling has no Effect runtime.
const HOST_PLATFORM = process.platform;
// oxlint-disable-next-line t3code/no-global-process-runtime -- Standalone packaging tooling has no Effect runtime.
const HOST_ARCH = process.arch;

const crateDir = NodePath.resolve(NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)), "..");
const repoRoot = NodePath.resolve(
  NodeFS.realpathSync(NodePath.join(crateDir, "../desktop")),
  "../..",
);
const repo = (...parts) => NodePath.join(repoRoot, ...parts);
const load = (relative) => import(NodeURL.pathToFileURL(repo(relative)).href);
// The packaging tools the Electron build uses come from the scripts workspace.
const scriptsRequire = NodeModule.createRequire(repo("scripts/package.json"));

const LINUX_ICON_SIZES = [16, 22, 24, 32, 48, 64, 128, 256, 512];
const APPIMAGE_TOOLSET = "1.0.3";
const CLIENT_BINARY = "t3-desktop";

// Every shared library the client and Node link, as the Debian package that provides it. The
// GPU and Wayland libraries are opened at runtime, so they are listed by hand.
const DEB_PACKAGES = {
  "libasound.so.2": "libasound2t64 | libasound2",
  "libxcb.so.1": "libxcb1",
  "libxkbcommon.so.0": "libxkbcommon0",
  "libxkbcommon-x11.so.0": "libxkbcommon-x11-0",
  "libgcc_s.so.1": "libgcc-s1",
  "libstdc++.so.6": "libstdc++6",
  "libX11.so.6": "libx11-6",
  "libgtk-3.so.0": "libgtk-3-0t64 | libgtk-3-0",
  "libgdk-3.so.0": "libgtk-3-0t64 | libgtk-3-0",
  "libwebkit2gtk-4.1.so.0": "libwebkit2gtk-4.1-0",
  "libjavascriptcoregtk-4.1.so.0": "libjavascriptcoregtk-4.1-0",
  "libsoup-3.0.so.0": "libsoup-3.0-0",
  "libglib-2.0.so.0": "libglib2.0-0t64 | libglib2.0-0",
  "libgobject-2.0.so.0": "libglib2.0-0t64 | libglib2.0-0",
  "libgio-2.0.so.0": "libglib2.0-0t64 | libglib2.0-0",
  "libcairo.so.2": "libcairo2",
  "libcairo-gobject.so.2": "libcairo-gobject2",
  "libpango-1.0.so.0": "libpango-1.0-0",
  "libpangocairo-1.0.so.0": "libpangocairo-1.0-0",
  "libgdk_pixbuf-2.0.so.0": "libgdk-pixbuf-2.0-0",
  "libatk-1.0.so.0": "libatk1.0-0t64 | libatk1.0-0",
  "libharfbuzz.so.0": "libharfbuzz0b",
};
const GLIBC_LIBRARIES = new Set([
  "libc.so.6",
  "libm.so.6",
  "libdl.so.2",
  "libpthread.so.0",
  "librt.so.1",
  "ld-linux-x86-64.so.2",
  "ld-linux-aarch64.so.1",
]);
const DEB_RUNTIME_DEPENDS = ["libvulkan1", "xdg-utils"];
const DEB_RECOMMENDS = ["libwayland-client0", "libegl1"];

const { values: flags } = NodeUtil.parseArgs({
  options: {
    platform: { type: "string" },
    arch: { type: "string" },
    target: { type: "string" },
    binary: { type: "string" },
    version: { type: "string" },
    "output-dir": { type: "string" },
    "update-url": { type: "string" },
    "helpers-dir": { type: "string" },
    "cache-dir": { type: "string" },
    signed: { type: "boolean", default: false },
    strip: { type: "boolean", default: false },
    "keep-stage": { type: "boolean", default: false },
    "require-helpers": { type: "boolean", default: false },
    verbose: { type: "boolean", default: false },
    help: { type: "boolean", default: false },
  },
});

if (flags.help) {
  console.log(`node packaging/build.mjs [options]
  --platform mac|linux|win     target platform (default: this host)
  --arch x64|arm64             target architecture (default: this host)
  --target <name>              AppImage (also builds the .deb), deb, dmg (also zip), zip, nsis
  --binary <path>              client binary (default: target/<rust target>/release/${CLIENT_BINARY})
  --version <x.y.z>            release version (default: apps/desktop/package.json)
  --output-dir <dir>           where installers go (default: <crate>/release)
  --update-url <url>           generic update feed; writes app-update.yml and the latest*.yml
                               manifests (env: T3CODE_DESKTOP_UPDATE_URL). Without it updates stay off.
  --helpers-dir <dir>          prebuilt t3-resource-monitor, t3-kde-snap-shot, t3-hyprland-snap-shot
  --require-helpers            fail instead of warning when a helper is missing
  --cache-dir <dir>            downloads cache (default: ~/.cache/t3code-desktop-gpui)
  --signed                     sign (macOS Developer ID + notarization, Windows Azure Trusted
                               Signing) from the same secrets the Electron build reads
  --strip                      strip debug symbols from the staged binary
  --keep-stage                 keep the staged app folder`);
  process.exit(0);
}

const hostPlatform = { darwin: "mac", linux: "linux", win32: "win" }[HOST_PLATFORM];
const platform = flags.platform ?? hostPlatform;
const arch = flags.arch ?? (HOST_ARCH === "arm64" ? "arm64" : "x64");
if (!["mac", "linux", "win"].includes(platform)) fail(`Unsupported platform ${platform}.`);
if (!["x64", "arm64"].includes(arch)) fail(`Unsupported arch ${arch}.`);
const target = flags.target ?? { mac: "dmg", linux: "AppImage", win: "nsis" }[platform];
const signed = flags.signed || /^(1|true)$/i.test(process.env.T3CODE_DESKTOP_SIGNED ?? "");
const updateUrl = (flags["update-url"] ?? process.env.T3CODE_DESKTOP_UPDATE_URL ?? "").trim();
const outputDir = NodePath.resolve(flags["output-dir"] ?? NodePath.join(crateDir, "release"));
const cacheDir = NodePath.resolve(
  flags["cache-dir"] ?? NodePath.join(NodeOS.homedir(), ".cache", "t3code-desktop-gpui"),
);
const rustTarget = {
  "mac-arm64": "aarch64-apple-darwin",
  "mac-x64": "x86_64-apple-darwin",
  "linux-arm64": "aarch64-unknown-linux-gnu",
  "linux-x64": "x86_64-unknown-linux-gnu",
  "win-arm64": "aarch64-pc-windows-msvc",
  "win-x64": "x86_64-pc-windows-msvc",
}[`${platform}-${arch}`];
const exe = platform === "win" ? ".exe" : "";

const product = readJson(NodePath.join(crateDir, "packaging/product.json"));
const desktopPackage = readJson(repo("apps/desktop/package.json"));
const rootPackage = readJson(repo("package.json"));
const serverPackage = readJson(repo("apps/server/package.json"));
const version = flags.version ?? desktopPackage.version;

const electronArtifact = await load("scripts/build-desktop-artifact.ts");
const channel = electronArtifact.resolveDesktopUpdateChannel(version);
const preview = electronArtifact.isDesktopPreviewVersion(version);
const productName = channel === "nightly" ? product.nightlyProductName : product.productName;
const icons = product.icons[channel];

function fail(message) {
  console.error(`[desktop-gpui] ${message}`);
  process.exit(1);
}

function log(message) {
  console.log(`[desktop-gpui] ${message}`);
}

function readJson(file) {
  return JSON.parse(NodeFS.readFileSync(file, "utf8"));
}

function run(command, args, options = {}) {
  if (flags.verbose) log(`$ ${command} ${args.join(" ")}`);
  const result = NodeChildProcess.spawnSync(command, args, {
    stdio: options.capture ? ["ignore", "pipe", "inherit"] : "inherit",
    encoding: "utf8",
    shell: HOST_PLATFORM === "win32" && !NodePath.isAbsolute(command),
    ...options,
  });
  if (result.error) fail(`${command}: ${result.error.message}`);
  if (result.status !== 0)
    fail(`${command} ${args.slice(0, 3).join(" ")} exited with ${result.status}.`);
  return result.stdout ?? "";
}

function has(command) {
  const probe =
    HOST_PLATFORM === "win32" ? ["where", [command]] : ["sh", ["-c", `command -v ${command}`]];
  return NodeChildProcess.spawnSync(probe[0], probe[1], { stdio: "ignore" }).status === 0;
}

function copyDir(from, to, filter = () => true) {
  NodeFS.cpSync(from, to, {
    recursive: true,
    dereference: true,
    filter: (source) => filter(source),
  });
}

/** The flat maps of pnpm-workspace.yaml the staged install takes over. */
function readWorkspaceMaps() {
  const maps = { catalog: {}, overrides: {}, patchedDependencies: {}, allowBuilds: {} };
  let section = null;
  const scalar = (text) => {
    const value = text.replace(/\s+#.*$/, "").trim();
    if (/^(["']).*\1$/.test(value)) return value.slice(1, -1);
    if (value === "true") return true;
    if (value === "false") return false;
    return value;
  };
  for (const line of NodeFS.readFileSync(repo("pnpm-workspace.yaml"), "utf8").split(/\r?\n/)) {
    if (/^\S/.test(line)) {
      const key = line.replace(/:.*$/, "");
      section = Object.hasOwn(maps, key) ? key : null;
      continue;
    }
    const entry = /^ {2}(?!\s)("[^"]+"|'[^']+'|[^:#][^:]*?):\s*(.+)$/.exec(line);
    if (section && entry) maps[section][scalar(entry[1])] = scalar(entry[2]);
  }
  return maps;
}

/** A nodejs.org download, checked against the release's SHASUMS256.txt. */
async function nodeArchive() {
  const nodeVersion = rootPackage.engines.node;
  const nodePlatform = { mac: "darwin", linux: "linux", win: "win" }[platform];
  const name = `node-v${nodeVersion}-${nodePlatform}-${arch}`;
  const file = `${name}.${platform === "win" ? "zip" : "tar.xz"}`;
  const dir = NodePath.join(cacheDir, "node", `v${nodeVersion}`);
  NodeFS.mkdirSync(dir, { recursive: true });
  const base = `https://nodejs.org/dist/v${nodeVersion}`;
  const download = async (fileName) => {
    const destination = NodePath.join(dir, fileName);
    if (NodeFS.existsSync(destination)) return destination;
    log(`Downloading ${base}/${fileName}`);
    const response = await fetch(`${base}/${fileName}`);
    if (!response.ok) fail(`${base}/${fileName}: HTTP ${response.status}`);
    NodeFS.writeFileSync(`${destination}.part`, Buffer.from(await response.arrayBuffer()));
    NodeFS.renameSync(`${destination}.part`, destination);
    return destination;
  };
  const sums = NodeFS.readFileSync(await download("SHASUMS256.txt"), "utf8");
  const expected = sums
    .split("\n")
    .find((line) => line.endsWith(`  ${file}`))
    ?.split(" ")[0];
  if (!expected) fail(`SHASUMS256.txt lists no ${file}.`);
  const archive = await download(file);
  const { createHash } = await import("node:crypto");
  const actual = createHash("sha256").update(NodeFS.readFileSync(archive)).digest("hex");
  if (actual !== expected) {
    NodeFS.rmSync(archive, { force: true });
    fail(`${file} has SHA-256 ${actual}, not ${expected}.`);
  }
  return { archive, name };
}

/** Node beside the server, as the Electron app runs its server with Electron as Node. */
async function stageNode(resources) {
  const { archive, name } = await nodeArchive();
  const nodeDir = NodePath.join(resources, "node");
  NodeFS.mkdirSync(nodeDir, { recursive: true });
  const unpack = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "t3code-gpui-node-"));
  const entries =
    platform === "win"
      ? [`${name}/node.exe`, `${name}/LICENSE`]
      : [`${name}/bin/node`, `${name}/LICENSE`];
  if (archive.endsWith(".zip") && HOST_PLATFORM !== "win32")
    run("unzip", ["-q", "-o", archive, ...entries, "-d", unpack]);
  else if (archive.endsWith(".zip"))
    run(NodePath.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe"), [
      "-xf",
      archive,
      "-C",
      unpack,
      ...entries,
    ]);
  else run("tar", ["-xf", archive, "-C", unpack, ...entries]);
  const binary = NodePath.join(nodeDir, `node${exe}`);
  NodeFS.copyFileSync(
    NodePath.join(unpack, platform === "win" ? `${name}/node.exe` : `${name}/bin/node`),
    binary,
  );
  NodeFS.copyFileSync(NodePath.join(unpack, `${name}/LICENSE`), NodePath.join(nodeDir, "LICENSE"));
  NodeFS.rmSync(unpack, { recursive: true, force: true });
  if (platform !== "win") NodeFS.chmodSync(binary, 0o755);
  if (platform === "linux") bundleLibatomic(binary, nodeDir);
  return binary;
}

/** Node links libatomic.so.1, which minimal installs lack; the CLI archive carries it the same way. */
function bundleLibatomic(binary, nodeDir) {
  if (!has("patchelf"))
    fail("patchelf is required to bundle libatomic for Node (apt-get install patchelf).");
  const source = /libatomic\.so\.1 => (\/\S+)/.exec(run("ldd", [binary], { capture: true }))?.[1];
  if (!source)
    fail(`ldd did not resolve libatomic.so.1 for ${binary}. Install libatomic1 on the build host.`);
  const lib = NodePath.join(nodeDir, "lib");
  NodeFS.mkdirSync(lib, { recursive: true });
  NodeFS.copyFileSync(source, NodePath.join(lib, "libatomic.so.1"));
  const owner = run("dpkg-query", ["-S", NodeFS.realpathSync(source)], { capture: true });
  const [, qualified, pkg] = /^(([^:\s]+)(?::[^:\s]+)?): /.exec(owner) ?? [];
  const [pkgVersion, sourcePackage, sourceVersion] = run(
    "dpkg-query",
    ["-W", "-f=${Version} ${source:Package} ${source:Version}", qualified],
    { capture: true },
  )
    .trim()
    .split(" ");
  const header = `libatomic.so.1 is copied from the package ${pkg} ${pkgVersion}.\nSource: ${sourcePackage} ${sourceVersion}`;
  NodeFS.writeFileSync(
    NodePath.join(lib, "libatomic.so.1.LICENSE"),
    `${header}\n\n${NodeFS.readFileSync(repo("scripts/licenses/libatomic.LICENSE"), "utf8")}`,
  );
  // RUNPATH is not inherited by the server's child processes, unlike LD_LIBRARY_PATH.
  run("patchelf", ["--set-rpath", "$ORIGIN/lib", binary]);
}

/** The server bundle with its web client and the runtime packages it loads from disk. */
async function stageServer(resources) {
  const dist = repo("apps/server/dist");
  if (
    !NodeFS.existsSync(NodePath.join(dist, "bin.mjs")) ||
    !NodeFS.existsSync(NodePath.join(dist, "client/index.html"))
  ) {
    fail("apps/server/dist is not built. Run `vp run --filter t3 build` first.");
  }
  const serverDir = NodePath.join(resources, "server");
  copyDir(dist, NodePath.join(serverDir, "dist"), (source) => !source.endsWith(".map"));
  // The server also serves the web app, branded for the release's track like Electron's.
  run(process.execPath, [
    repo("scripts/apply-web-brand-assets.ts"),
    channel === "nightly" ? "nightly" : "production",
    NodePath.join(serverDir, "dist/client"),
  ]);

  const { selectCliRuntimeExternalDependencies } = await load(
    "scripts/lib/cli-external-packages.ts",
  );
  const { resolveCatalogDependencies } = await load("scripts/lib/resolve-catalog.ts");
  const workspace = readWorkspaceMaps();
  const serverDependencies = resolveCatalogDependencies(
    serverPackage.dependencies,
    workspace.catalog,
    "apps/server",
  );
  const dependencies = {
    ...selectCliRuntimeExternalDependencies(serverDependencies),
    ...electronArtifact.resolveFffNativeDependencies(
      platform,
      arch,
      serverDependencies["@ff-labs/fff-node"],
    ),
  };
  const patchedDependencies = electronArtifact.createStagePatchedDependencies(
    workspace.patchedDependencies,
    dependencies,
  );
  NodeFS.writeFileSync(
    NodePath.join(serverDir, "package.json"),
    `${JSON.stringify({ name: "t3-runtime", version, private: true, packageManager: rootPackage.packageManager, dependencies }, null, 2)}\n`,
  );
  // JSON is YAML, so the staged workspace file needs no YAML encoder.
  NodeFS.writeFileSync(
    NodePath.join(serverDir, "pnpm-workspace.yaml"),
    `${JSON.stringify({
      ...electronArtifact.createStageWorkspaceConfig({
        platform,
        arch,
        allowBuilds: workspace.allowBuilds,
        patchedDependencies,
        overrides: resolveCatalogDependencies(
          workspace.overrides,
          workspace.catalog,
          "apps/server",
        ),
      }),
      nodeLinker: "hoisted",
    })}\n`,
  );
  if (Object.keys(patchedDependencies).length > 0)
    copyDir(repo("patches"), NodePath.join(serverDir, "patches"));
  log("Installing the server's runtime packages...");
  run("vp", [...electronArtifact.STAGE_INSTALL_ARGS], { cwd: serverDir });

  const platformKey = `${{ mac: "darwin", linux: "linux", win: "win32" }[platform]}-${arch}`;
  const prebuilds = NodePath.join(serverDir, "node_modules/node-pty/prebuilds");
  const foreign = NodeFS.existsSync(prebuilds)
    ? NodeFS.readdirSync(prebuilds).filter((entry) => entry !== platformKey)
    : [];
  for (const entry of [
    "package.json",
    "pnpm-workspace.yaml",
    "pnpm-lock.yaml",
    "patches",
    "node_modules/.pnpm",
    "node_modules/.modules.yaml",
    "node_modules/.pnpm-workspace-state-v1.json",
    "node_modules/.bin",
    ...foreign.map((entry) => `node_modules/node-pty/prebuilds/${entry}`),
  ]) {
    NodeFS.rmSync(NodePath.join(serverDir, entry), { recursive: true, force: true });
  }
  const removeBins = (dir) => {
    for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
      const child = NodePath.join(dir, entry.name);
      if (entry.name === ".bin") NodeFS.rmSync(child, { recursive: true, force: true });
      else if (entry.isDirectory()) removeBins(child);
    }
  };
  if (NodeFS.existsSync(NodePath.join(serverDir, "node_modules")))
    removeBins(NodePath.join(serverDir, "node_modules"));
  return serverDir;
}

/** The native helpers Electron ships in resources: the resource monitor and Linux capture. */
function stageHelpers(resources, serverDir) {
  const candidates = (crate, binary) => [
    ...(flags["helpers-dir"] ? [NodePath.join(flags["helpers-dir"], binary)] : []),
    repo("native", crate, "target", rustTarget, "release", binary),
    repo("native", crate, "target", "release", binary),
  ];
  const place = (crate, binary, destination) => {
    const found = candidates(crate, binary).find((candidate) => NodeFS.existsSync(candidate));
    if (!found) {
      const message = `No ${binary}; build native/${crate} or pass --helpers-dir.`;
      if (flags["require-helpers"]) fail(message);
      console.warn(`[desktop-gpui] warning: ${message}`);
      return;
    }
    NodeFS.mkdirSync(NodePath.dirname(destination), { recursive: true });
    NodeFS.copyFileSync(found, destination);
    if (platform !== "win") NodeFS.chmodSync(destination, 0o755);
  };
  // The server finds `../resource-monitor/<binary>` beside its dist folder.
  place(
    "resource-monitor",
    `t3-resource-monitor${exe}`,
    NodePath.join(serverDir, "resource-monitor", `t3-resource-monitor${exe}`),
  );
  if (platform !== "linux") return;
  place(
    "kde-snap-shot",
    "t3-kde-snap-shot",
    NodePath.join(resources, "kde-capture/t3-kde-snap-shot"),
  );
  place(
    "hyprland-snap-shot",
    "t3-hyprland-snap-shot",
    NodePath.join(resources, "hyprland-capture/t3-hyprland-snap-shot"),
  );
  copyDir(
    repo("native/hyprland-snap-shot/protocols"),
    NodePath.join(resources, "hyprland-capture/protocols"),
  );
  const gnome = readJson(repo("apps/desktop/gnome-extension/bundle.json"));
  for (const file of gnome.files) {
    NodeFS.mkdirSync(NodePath.join(resources, "gnome-extension"), { recursive: true });
    NodeFS.copyFileSync(
      repo("apps/desktop/gnome-extension", file),
      NodePath.join(resources, "gnome-extension", file),
    );
  }
}

function stageClient(destination) {
  const binary = NodePath.resolve(
    flags.binary ??
      [
        NodePath.join(crateDir, "target", rustTarget, "release", `${CLIENT_BINARY}${exe}`),
        NodePath.join(crateDir, "target/release", `${CLIENT_BINARY}${exe}`),
      ].find((candidate) => NodeFS.existsSync(candidate)) ??
      fail(
        `No client binary; build it with \`cargo build --release --target ${rustTarget}\` or pass --binary.`,
      ),
  );
  NodeFS.mkdirSync(NodePath.dirname(destination), { recursive: true });
  if (flags.strip && platform !== "win") run("strip", ["--strip-debug", "-o", destination, binary]);
  else NodeFS.copyFileSync(binary, destination);
  if (platform !== "win") NodeFS.chmodSync(destination, 0o755);
}

/** The hicolor sizes Electron's packages install, from the track's icon. */
async function stageLinuxIcons(buildDir) {
  const sharp = scriptsRequire("sharp");
  const iconsDir = NodePath.join(buildDir, "icons");
  NodeFS.mkdirSync(iconsDir, { recursive: true });
  for (const size of LINUX_ICON_SIZES) {
    await sharp(repo(icons.linux))
      .resize(size, size)
      .png()
      .toFile(NodePath.join(iconsDir, `${size}x${size}.png`));
  }
}

/** Every library an ELF file in the app needs, mapped to the packages that provide them. */
function debDepends(appDir, glibcMinimum) {
  const needed = new Set();
  const walk = (dir) => {
    for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
      const file = NodePath.join(dir, entry.name);
      if (entry.isDirectory()) walk(file);
      else if (
        entry.isFile() &&
        (file.endsWith(`/${product.executableName}`) || file.endsWith("/node/node"))
      ) {
        for (const match of run("readelf", ["-d", file], { capture: true }).matchAll(
          /\(NEEDED\)\s+Shared library: \[([^\]]+)\]/g,
        )) {
          needed.add(match[1]);
        }
      }
    }
  };
  walk(appDir);
  const bundled = new Set(["libatomic.so.1"]);
  const unknown = [...needed].filter(
    (lib) => !GLIBC_LIBRARIES.has(lib) && !bundled.has(lib) && !DEB_PACKAGES[lib],
  );
  if (unknown.length > 0)
    fail(
      `Add the Debian packages for ${unknown.join(", ")} to DEB_PACKAGES in packaging/build.mjs.`,
    );
  const packages = new Set(
    [...needed].flatMap((lib) => (DEB_PACKAGES[lib] ? [DEB_PACKAGES[lib]] : [])),
  );
  return [...packages].toSorted().concat(DEB_RUNTIME_DEPENDS, [`libc6 (>= ${glibcMinimum})`]);
}

/** The bundle's Info.plist: Electron's `mac.extendInfo`, protocols and identity. */
function macInfoPlist() {
  const plist = scriptsRequire("plist");
  const protocols = [
    ...product.protocols.map((p) => ({ ...p, role: "Editor" })),
    product.mac.webProtocol,
  ];
  return plist.build({
    CFBundleDevelopmentRegion: "en",
    CFBundleDisplayName: productName,
    CFBundleExecutable: productName,
    CFBundleIconFile: "icon.icns",
    CFBundleIdentifier: product.appId,
    CFBundleInfoDictionaryVersion: "6.0",
    CFBundleName: productName,
    CFBundlePackageType: "APPL",
    CFBundleShortVersionString: version,
    CFBundleVersion: version,
    LSApplicationCategoryType: product.mac.category,
    LSMinimumSystemVersion: product.mac.minimumSystemVersion,
    NSHighResolutionCapable: true,
    NSPrincipalClass: "NSApplication",
    NSSupportsAutomaticGraphicsSwitching: true,
    CFBundleURLTypes: protocols.map((p) => ({
      CFBundleURLName: p.name,
      CFBundleURLSchemes: p.schemes,
      CFBundleTypeRole: p.role,
    })),
    ...product.mac.infoPlist,
  });
}

function macIcons(resources, stage) {
  const iconset = NodePath.join(stage, "icon.iconset");
  NodeFS.mkdirSync(iconset, { recursive: true });
  for (const size of [16, 32, 128, 256, 512]) {
    run("sips", [
      "-z",
      `${size}`,
      `${size}`,
      repo(icons.mac),
      "--out",
      NodePath.join(iconset, `icon_${size}x${size}.png`),
    ]);
    run("sips", [
      "-z",
      `${size * 2}`,
      `${size * 2}`,
      repo(icons.mac),
      "--out",
      NodePath.join(iconset, `icon_${size}x${size}@2x.png`),
    ]);
  }
  run("iconutil", ["-c", "icns", iconset, "-o", NodePath.join(resources, "icon.icns")]);
}

function macDmgBackground(buildDir) {
  const source = repo("apps/desktop/resources/dmg", `dmg-background-${channel}.svg`);
  NodeFS.mkdirSync(NodePath.join(buildDir, "dmg"), { recursive: true });
  for (const [suffix, width, height] of [
    ["", 640, 432],
    ["@2x", 1280, 864],
  ]) {
    run("sips", [
      "-s",
      "format",
      "png",
      "-z",
      `${height}`,
      `${width}`,
      source,
      "--out",
      NodePath.join(buildDir, "dmg", `dmg-background-${channel}${suffix}.png`),
    ]);
  }
}

/** Electron's `createBuildConfig`, for a prepackaged native app. */
function builderConfig(buildDir, depends) {
  const publish =
    updateUrl && !preview
      ? [
          {
            provider: "generic",
            url: updateUrl,
            ...(channel === "nightly" ? { channel: "nightly" } : {}),
          },
        ]
      : null;
  const config = {
    appId: product.appId,
    productName,
    artifactName: `${product.artifactName}-\${version}-\${arch}.\${ext}`,
    electronVersion: desktopPackage.dependencies.electron,
    npmRebuild: false,
    directories: { output: outputDir, buildResources: buildDir },
    publish,
  };
  if (platform === "linux") {
    // Pin the static AppImage runtime so hosts with only FUSE 3 do not need libfuse2.
    config.toolsets = { appimage: APPIMAGE_TOOLSET };
    config.linux = {
      target: target === "AppImage" ? ["AppImage", "deb"] : [target],
      executableName: product.executableName,
      icon: "icons",
      category: product.linux.category,
      synopsis: product.synopsis,
      maintainer: product.maintainer,
      protocols: product.protocols,
      desktop: { entry: { StartupWMClass: product.desktopName } },
    };
    // electron-updater replaces an AppImage in place only when its name has no x.y.z version.
    if (publish) {
      config.appImage = {
        artifactName: `${channel === "nightly" ? product.nightlyArtifactName : product.artifactName}-\${arch}.\${ext}`,
      };
    }
    config.deb = {
      fpm: [
        `${repo(product.linux.metainfo)}=/usr/share/metainfo/${NodePath.basename(product.linux.metainfo)}`,
        `${repo("LICENSE")}=/usr/share/doc/${product.executableName}/copyright`,
      ],
      depends,
      recommends: DEB_RECOMMENDS,
    };
  }
  if (platform === "mac") {
    const entitlements = NodePath.join(crateDir, "packaging/mac/entitlements.plist");
    config.mac = {
      target: target === "dmg" ? ["dmg", "zip"] : [target],
      icon: "icon.icns",
      category: product.mac.category,
      entitlements,
      entitlementsInherit: entitlements,
      ...(signed ? { sign: repo("scripts/sign-macos.ts") } : {}),
    };
    if (target === "dmg") {
      config.dmg = {
        // Finder caches DMG backgrounds by volume name; give each installer its own.
        title: `${productName} ${version} Installer`,
        background: `dmg/dmg-background-${channel}.png`,
        window: { width: 640, height: 432 },
        contents: [
          { x: 166, y: 214, type: "file" },
          { x: 474, y: 214, type: "link", path: "/Applications" },
        ],
        iconSize: 120,
        iconTextSize: 12,
      };
    }
  }
  if (platform === "win") {
    config.nsis = {
      differentialPackage: true,
      include: repo("apps/desktop/resources/installer.nsh"),
    };
    const win = {
      target: [target],
      icon: "icon.ico",
      signExts: [".node", ".dll"],
      signAndEditExecutable: true,
    };
    if (signed && HOST_PLATFORM === "win32") {
      win.azureSignOptions = {
        publisherName: process.env.AZURE_TRUSTED_SIGNING_PUBLISHER_NAME,
        endpoint: process.env.AZURE_TRUSTED_SIGNING_ENDPOINT,
        certificateProfileName: process.env.AZURE_TRUSTED_SIGNING_CERTIFICATE_PROFILE_NAME,
        codeSigningAccountName: process.env.AZURE_TRUSTED_SIGNING_ACCOUNT_NAME,
        fileDigest: process.env.AZURE_TRUSTED_SIGNING_FILE_DIGEST ?? "SHA256",
        timestampDigest: process.env.AZURE_TRUSTED_SIGNING_TIMESTAMP_DIGEST ?? "SHA256",
        timestampRfc3161:
          process.env.AZURE_TRUSTED_SIGNING_TIMESTAMP_RFC3161 ??
          "http://timestamp.acs.microsoft.com",
      };
    } else if (signed) {
      win.signtoolOptions = {
        sign: repo("scripts/lib/windows-jsign.ts"),
        signingHashAlgorithms: ["sha256"],
        publisherName: [process.env.AZURE_TRUSTED_SIGNING_PUBLISHER_NAME],
      };
    }
    config.win = win;
  }
  return config;
}

/** electron-builder treats empty signing variables as enabled; the Electron build scrubs them too. */
function builderEnv() {
  const env = {
    ...process.env,
    npm_config_user_agent: electronArtifact.resolvePackageManagerUserAgent(
      rootPackage.packageManager,
    ),
  };
  for (const [key, value] of Object.entries(env)) if (value === "") delete env[key];
  if (platform === "linux") env.XZ_DEFAULTS = "-T0";
  if (platform === "win") {
    delete env.CSC_LINK;
    delete env.CSC_KEY_PASSWORD;
  }
  if (!signed) {
    env.CSC_IDENTITY_AUTO_DISCOVERY = "false";
    for (const key of [
      "CSC_LINK",
      "CSC_KEY_PASSWORD",
      "APPLE_API_KEY",
      "APPLE_API_KEY_ID",
      "APPLE_API_ISSUER",
    ])
      delete env[key];
  }
  if (flags.verbose)
    env.DEBUG = [
      env.DEBUG,
      "electron-builder",
      ...(platform === "mac" ? ["electron-osx-sign*", "electron-notarize*"] : []),
    ]
      .filter(Boolean)
      .join(",");
  return env;
}

const stage = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "t3code-gpui-stage-"));
try {
  log(
    `Packaging ${productName} ${version} for ${platform}/${arch} (${target})${updateUrl ? `, updates from ${updateUrl}` : ", updates off"}.`,
  );
  const appDir = NodePath.join(stage, "app");
  const buildDir = NodePath.join(stage, "build");
  NodeFS.mkdirSync(buildDir, { recursive: true });
  const bundle = NodePath.join(appDir, `${productName}.app`, "Contents");
  const resources =
    platform === "mac" ? NodePath.join(bundle, "Resources") : NodePath.join(appDir, "resources");
  NodeFS.mkdirSync(resources, { recursive: true });

  const binaryName = { linux: product.executableName, win: `${productName}.exe`, mac: productName }[
    platform
  ];
  stageClient(
    platform === "mac"
      ? NodePath.join(bundle, "MacOS", binaryName)
      : NodePath.join(appDir, binaryName),
  );
  await stageNode(resources);
  const serverDir = await stageServer(resources);
  stageHelpers(resources, serverDir);
  NodeFS.copyFileSync(
    NodePath.join(resources, "node/LICENSE"),
    NodePath.join(platform === "mac" ? resources : appDir, "LICENSE.node.txt"),
  );

  let depends = [];
  if (platform === "linux") {
    const { removeSharedWriteAccess } = await load("scripts/linux-after-pack.ts");
    const { scanGlibcNeeds } = await load("scripts/linux-glibc.ts");
    await removeSharedWriteAccess(appDir);
    const { minimum } = await scanGlibcNeeds(appDir);
    depends = debDepends(appDir, minimum);
    await stageLinuxIcons(buildDir);
  }
  if (platform === "mac") {
    NodeFS.writeFileSync(NodePath.join(bundle, "Info.plist"), macInfoPlist());
    NodeFS.writeFileSync(NodePath.join(bundle, "PkgInfo"), "APPL????");
    macIcons(resources, stage);
    if (target === "dmg") macDmgBackground(buildDir);
  }
  if (platform === "win")
    NodeFS.copyFileSync(repo(icons.windows), NodePath.join(buildDir, "icon.ico"));

  const project = NodePath.join(stage, "project");
  NodeFS.mkdirSync(project, { recursive: true });
  NodeFS.writeFileSync(
    NodePath.join(project, "package.json"),
    `${JSON.stringify(
      {
        name: product.executableName,
        version,
        description: product.description,
        license: product.license,
        homepage: product.homepage,
        author: product.author,
        private: true,
        build: builderConfig(buildDir, depends),
      },
      null,
      2,
    )}\n`,
  );
  NodeFS.mkdirSync(outputDir, { recursive: true });
  const cliFlag = { mac: "--mac", linux: "--linux", win: "--win" }[platform];
  run(
    "vp",
    [
      "exec",
      "--filter",
      "@t3tools/desktop",
      "--",
      "electron-builder",
      "--projectDir",
      project,
      "--prepackaged",
      appDir,
      cliFlag,
      `--${arch}`,
      "--publish",
      "never",
    ],
    {
      cwd: repoRoot,
      env: builderEnv(),
    },
  );
  const produced = NodeFS.readdirSync(outputDir).filter(
    (file) =>
      /\.(AppImage|deb|dmg|zip|exe|blockmap|yml)$/.test(file) && file !== "builder-debug.yml",
  );
  log(`Wrote ${produced.map((file) => NodePath.join(outputDir, file)).join(", ")}`);
} finally {
  if (flags["keep-stage"]) log(`Kept the stage at ${stage}`);
  else NodeFS.rmSync(stage, { recursive: true, force: true });
}
