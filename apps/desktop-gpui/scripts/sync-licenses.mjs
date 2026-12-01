// Writes assets/third-party-licenses.json for About > Open source licenses: the server's npm
// packages as the web's manifest builds them, the web packages this binary embeds, and its Rust
// crates (`cargo metadata`). Identical notices are stored once. Run after changing dependencies.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const root = NodePath.join(NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)), "..");
const web = NodeFS.realpathSync(NodePath.join(root, "../web"));
const repo = NodePath.dirname(NodePath.dirname(web));
const { generateThirdPartyLicenseManifest } = await import(
  NodeURL.pathToFileURL(NodePath.join(repo, "scripts/lib/third-party-licenses.ts")).href
);

const NOTICE_FILE = /^(?:licen[cs]e|copying|notice)(?:[._-].*)?$/i;
const NOTICE_EXTENSIONS = new Set([
  "",
  ".md",
  ".txt",
  ".mit",
  ".apache",
  ".apache2",
  ".bsd",
  ".rst",
  ".markdown",
]);
const spdx = (id) => {
  const path = NodePath.join(repo, "third-party-licenses/spdx/v3.28.0", `${id}.json`);
  return NodeFS.existsSync(path) ? JSON.parse(NodeFS.readFileSync(path, "utf8")).licenseText : null;
};

const noticeFiles = (dir) =>
  NodeFS.readdirSync(dir)
    .filter(
      (name) =>
        NOTICE_FILE.test(name) && NOTICE_EXTENSIONS.has(NodePath.extname(name).toLowerCase()),
    )
    .filter((name) => NodeFS.statSync(NodePath.join(dir, name)).isFile())
    .sort();

// Each file stays its own part, so the many identical Apache-2.0 texts are stored once.
const readNotice = (dir) =>
  noticeFiles(dir)
    .map((name) =>
      NodeFS.readFileSync(NodePath.join(dir, name), "utf8").replace(/\r\n/g, "\n").trim(),
    )
    .filter((text) => text.length > 0);

const sourceUrl = (value) => {
  if (typeof value !== "string") return null;
  const url = value.replace(/^git\+/, "").replace(/\.git$/, "");
  return /^https?:\/\//.test(url) ? url : null;
};

// The server and the custom notices, as the web's build lists them for the desktop bundle.
const npm = await generateThirdPartyLicenseManifest({
  configFile: NodePath.join(repo, "third-party-licenses.config.json"),
  packageManifests: [{ bundle: "server", path: NodePath.join(repo, "apps/server/package.json") }],
  bundleName: "desktop",
});

// Web packages compiled into this binary: pele (Mermaid), lucide's icons, @pierre/trees' file
// icons, and the Inter font.
const embedded = ["pele", "lucide-react", "@pierre/trees"].map((name) => {
  const dir = NodeFS.realpathSync(NodePath.join(web, "node_modules", name));
  const pkg = JSON.parse(NodeFS.readFileSync(NodePath.join(dir, "package.json"), "utf8"));
  return {
    bundles: ["desktop"],
    kind: "package",
    license: pkg.license ?? "SEE LICENSE",
    name: pkg.name,
    noticeText: readNotice(dir).length > 0 ? readNotice(dir) : [spdx(pkg.license) ?? ""],
    sourceUrl: sourceUrl(pkg.repository?.url ?? pkg.repository) ?? sourceUrl(pkg.homepage),
    version: pkg.version ?? null,
  };
});
// react-grab's element context, which the Browser surface puts in pages it annotates
// (`scripts/sync-react-grab.mjs`), with the bippy it bundles.
const grab = NodeFS.realpathSync(NodePath.join(root, "../desktop/node_modules/react-grab"));
for (const dir of [grab, NodeFS.realpathSync(NodePath.join(grab, "../bippy"))]) {
  const pkg = JSON.parse(NodeFS.readFileSync(NodePath.join(dir, "package.json"), "utf8"));
  embedded.push({
    bundles: ["desktop"],
    kind: "package",
    license: pkg.license ?? "SEE LICENSE",
    name: pkg.name,
    noticeText: readNotice(dir).length > 0 ? readNotice(dir) : [spdx(pkg.license) ?? ""],
    sourceUrl: sourceUrl(pkg.repository?.url ?? pkg.repository) ?? sourceUrl(pkg.homepage),
    version: pkg.version ?? null,
  });
}
embedded.push({
  bundles: ["desktop"],
  kind: "custom",
  license: "OFL-1.1",
  name: "Inter",
  noticeText: [NodeFS.readFileSync(NodePath.join(root, "assets/fonts/LICENSE.txt"), "utf8").trim()],
  sourceUrl: "https://github.com/rsms/inter",
  version: null,
});

// Rust crates: what the binary links, on any target it builds for.
const metadata = JSON.parse(
  NodeChildProcess.execFileSync(
    "cargo",
    ["metadata", "--format-version", "1", "--manifest-path", NodePath.join(root, "Cargo.toml")],
    {
      maxBuffer: 1 << 30,
    },
  ).toString(),
);
const packages = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
const rootId = metadata.resolve.root;
const linked = new Set();
const walk = (id) => {
  for (const dep of nodes.get(id)?.deps ?? []) {
    if (!dep.dep_kinds.some((kind) => kind.kind === null)) continue;
    if (linked.has(dep.pkg)) continue;
    linked.add(dep.pkg);
    walk(dep.pkg);
  }
};
walk(rootId);
const crates = [...linked]
  .map((id) => packages.get(id))
  .map((pkg) => {
    const dir = NodePath.dirname(pkg.manifest_path);
    const license = pkg.license ?? (pkg.license_file ? "SEE LICENSE FILE" : "UNKNOWN");
    let noticeText = readNotice(dir);
    if (noticeText.length === 0 && pkg.license_file) {
      noticeText = [NodeFS.readFileSync(NodePath.join(dir, pkg.license_file), "utf8").trim()];
    }
    if (noticeText.length === 0) {
      // No file shipped with the crate: the texts its SPDX expression names.
      noticeText = (license.match(/[A-Za-z0-9.-]+/g) ?? []).map((id) => spdx(id)).filter(Boolean);
    }
    if (noticeText.length === 0) {
      noticeText = [`Licensed under ${license}.`];
    }
    return {
      bundles: ["desktop"],
      kind: "package",
      license,
      name: pkg.name,
      noticeText,
      sourceUrl: sourceUrl(pkg.repository) ?? sourceUrl(pkg.homepage),
      version: pkg.version,
    };
  });

const key = (entry) => JSON.stringify([entry.kind, entry.name, entry.version]);
const byKey = new Map();
const npmEntries = npm.entries.map((entry) => ({ ...entry, noticeText: [entry.noticeText] }));
for (const entry of [...npmEntries, ...embedded, ...crates]) {
  const existing = byKey.get(key(entry));
  if (existing) {
    existing.bundles = [...new Set([...existing.bundles, ...entry.bundles])].sort();
  } else {
    byKey.set(key(entry), { ...entry, bundles: [...entry.bundles].sort() });
  }
}
const entries = [...byKey.values()].sort(
  (a, b) =>
    a.name.localeCompare(b.name) ||
    (a.version ?? "").localeCompare(b.version ?? "") ||
    a.kind.localeCompare(b.kind),
);

const texts = [];
const textIndex = new Map();
const intern = (text) => {
  if (!textIndex.has(text)) {
    textIndex.set(text, texts.length);
    texts.push(text);
  }
  return textIndex.get(text);
};
const manifest = {
  schemaVersion: 1,
  texts: [],
  entries: entries.map(({ noticeText, ...entry }) => ({
    ...entry,
    notice: noticeText.map(intern),
  })),
};
manifest.texts = texts;
NodeFS.writeFileSync(
  NodePath.join(root, "assets/third-party-licenses.json"),
  `${JSON.stringify(manifest)}\n`,
);
console.log(`wrote ${entries.length} notices (${texts.length} distinct texts)`);
