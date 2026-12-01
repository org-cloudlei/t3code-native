// Writes assets/page/element-context.js: react-grab's `getElementContext` from the copy
// apps/desktop ships, which Electron's preview preload inlines into the page (`PageWorld.ts`).
// Run after updating react-grab in apps/desktop: `node scripts/sync-react-grab.mjs`.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const root = NodePath.join(NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)), "..");
const desktop = NodePath.join(root, "../desktop");
const requireFromDesktop = NodeModule.createRequire(NodePath.join(desktop, "package.json"));
const vitePlus = NodePath.dirname(requireFromDesktop.resolve("vite-plus/package.json"));
const pack = JSON.parse(NodeFS.readFileSync(NodePath.join(vitePlus, "package.json"), "utf8"))
  .exports["./pack"];
const { Rolldown } = await import(NodeURL.pathToFileURL(NodePath.join(vitePlus, pack.import)).href);
const grab = NodePath.dirname(requireFromDesktop.resolve("react-grab/package.json"));
const { version } = JSON.parse(NodeFS.readFileSync(NodePath.join(grab, "package.json"), "utf8"));

const entry = NodePath.join(root, "target", "react-grab-entry.mjs");
NodeFS.mkdirSync(NodePath.dirname(entry), { recursive: true });
// `PageWorld.ts`'s `elementContext`: only plain fields cross back out of the page.
NodeFS.writeFileSync(
  entry,
  `import { getElementContext } from ${JSON.stringify(NodePath.join(grab, "dist/primitives.js"))};
window.__t3ElementContext = async (element) => {
  const context = await getElementContext(element);
  return {
    selector: context.selector,
    htmlPreview: context.htmlPreview,
    componentName: context.componentName,
    styles: context.styles,
    stack: context.stack?.map((frame) => ({
      functionName: frame.functionName,
      fileName: frame.fileName,
      lineNumber: frame.lineNumber,
      columnNumber: frame.columnNumber,
    })),
  };
};
`,
);
const bundle = await Rolldown.rolldown({ input: entry, platform: "browser" });
try {
  const { output } = await bundle.generate({ format: "iife", minify: true });
  const license = NodeFS.readFileSync(NodePath.join(grab, "LICENSE"), "utf8").trim();
  const header = `/* react-grab ${version} (getElementContext), bundled by scripts/sync-react-grab.mjs.\n${license}\n*/\n`;
  const out = NodePath.join(root, "assets/page/element-context.js");
  NodeFS.writeFileSync(out, `${header}if (!window.__t3ElementContext) {\n${output[0].code}}\n`);
  console.log(`${NodePath.relative(root, out)}: ${NodeFS.statSync(out).size} bytes`);
} finally {
  await bundle.close();
  NodeFS.rmSync(entry);
}
