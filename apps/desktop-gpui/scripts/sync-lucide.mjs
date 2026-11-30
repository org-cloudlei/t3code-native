// Writes assets/lucide/*.svg from the lucide-react version apps/web ships, with the web's 1.75
// stroke (`apps/web/src/index.css`), for every `Lucide::Name` the native client references.
// Run after adding an icon: `node scripts/sync-lucide.mjs`.
import * as NodeModule from "node:module";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const root = NodePath.join(NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)), "..");
const require = NodeModule.createRequire(NodePath.join(root, "../web/package.json"));
const esm = NodePath.join(
  NodePath.dirname(require.resolve("lucide-react/package.json")),
  "dist/esm",
);
const index = NodeFS.readFileSync(NodePath.join(esm, "lucide-react.js"), "utf8");

const fileByName = new Map();
for (const match of index.matchAll(/export \{([^}]*)\} from '\.\/icons\/([^']+)\.js'/g)) {
  for (const alias of match[1].matchAll(/default as (\w+)/g)) fileByName.set(alias[1], match[2]);
}

const used = new Set();
const walk = (dir) => {
  for (const entry of NodeFS.readdirSync(dir)) {
    const path = NodePath.join(dir, entry);
    if (NodeFS.statSync(path).isDirectory()) walk(path);
    else if (path.endsWith(".rs")) {
      const text = NodeFS.readFileSync(path, "utf8");
      for (const m of text.matchAll(/Lucide::([A-Z][A-Za-z0-9]*)/g)) used.add(m[1]);
      // Icons gpui-kit's `IconName` lacks are referenced by path, as `"icons/trash-2.svg"`.
      for (const m of text.matchAll(/"icons\/([a-z0-9-]+)\.svg"/g)) {
        used.add(
          m[1]
            .split("-")
            .map((part) => part[0].toUpperCase() + part.slice(1))
            .join(""),
        );
      }
    }
  }
};
walk(NodePath.join(root, "src"));

// gpui-kit-assets names `IconName::Undo2` after `icons/undo-2.svg`.
const stem = (name) =>
  name
    .replace(/([a-z0-9])([A-Z])/g, "$1-$2")
    .replace(/([a-zA-Z])(\d)/g, "$1-$2")
    .toLowerCase();
const attr = (key) => key.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);

const out = NodePath.join(root, "assets/lucide");
NodeFS.rmSync(out, { recursive: true, force: true });
NodeFS.mkdirSync(out, { recursive: true });
const missing = [];
for (const name of [...used].sort()) {
  const file = fileByName.get(name);
  if (!file) {
    missing.push(name);
    continue;
  }
  const { __iconNode } = await import(
    NodeURL.pathToFileURL(NodePath.join(esm, "icons", `${file}.js`)).href
  );
  const children = __iconNode
    .map(([tag, attrs]) => {
      const rest = Object.entries(attrs)
        .filter(([key]) => key !== "key")
        .map(([key, value]) => `${attr(key)}="${value}"`)
        .join(" ");
      return `<${tag} ${rest}/>`;
    })
    .join("");
  NodeFS.writeFileSync(
    NodePath.join(out, `${stem(name)}.svg`),
    `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">${children}</svg>\n`,
  );
}
if (missing.length) {
  console.error(`not in lucide-react: ${missing.join(", ")}`);
  process.exit(1);
}
console.log(`wrote ${used.size} icons`);
