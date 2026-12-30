// Run by `chy` in the folder of the app: `node - <dev|release> <out>`.
// Builds every component in views/react/ to a file of its own. What they
// share, such as React itself, goes into files the browser loads once.
import { readdirSync, readFileSync, mkdirSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative } from "node:path";
import { pathToFileURL } from "node:url";

const [mode, out] = process.argv.slice(2);
const app = process.cwd();
const root = join(app, "views", "react");
const require = createRequire(join(app, "package.json"));
const { build } = await import(pathToFileURL(require.resolve("esbuild")).href).then((m) => m.default ?? m);

const slashes = (path) => path.replaceAll("\\", "/");
const files = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(join(dir, e.name)) : [join(dir, e.name)]));
const components = files(root).filter((f) => /\.[jt]sx$/.test(f) && !/\.(test|spec|stories)\.[jt]sx$/.test(f));
const names = new Map(components.map((f) => [slashes(relative(root, f)).replace(/\.[jt]sx$/, ""), f]));

const start = `
import { createElement } from "react";
import { createRoot } from "react-dom/client";
export default (name, Component) => (el) => {
  if (!Component) throw new Error("views/react/" + name + " needs \`export default function ...\`");
  const root = createRoot(el);
  return { render: (props) => root.render(createElement(Component, props)), unmount: () => root.unmount() };
};`;

// `import { api } from "chyabrung"`
const api = `
async function send(method, url, data) {
  const token = /(?:^|; )chy_csrf=([^;]*)/.exec(document.cookie);
  const headers = { accept: "application/json" };
  if (token && new URL(url, location.href).origin === location.origin) headers["x-csrf-token"] = token[1];
  const isForm = data instanceof FormData;
  if (data !== undefined && !isForm) headers["content-type"] = "application/json";
  const res = await fetch(url, { method, headers, body: data === undefined || isForm ? data : JSON.stringify(data) });
  const text = await res.text();
  let body = text;
  try { body = text ? JSON.parse(text) : null; } catch {}
  if (res.ok) return body;
  const problem = (body && body.error) || {};
  const error = new Error(problem.message || "The server answered " + res.status);
  error.status = res.status;
  error.fields = (problem.details && problem.details.fields) || {};
  throw error;
}
export const api = {
  get: (url) => send("GET", url),
  post: (url, data) => send("POST", url, data),
  put: (url, data) => send("PUT", url, data),
  patch: (url, data) => send("PATCH", url, data),
  delete: (url) => send("DELETE", url),
};
export const go = (url) => window.chy.go(url);
export const refresh = () => window.chy.refresh();
export const toast = (message, look) => window.chy.toast(message, look);`;

const chyabrung = {
  name: "chyabrung",
  setup(build) {
    build.onResolve({ filter: /^chy-component:/ }, (a) => ({ path: a.path.slice(14), namespace: "chy-component" }));
    build.onLoad({ filter: /.*/, namespace: "chy-component" }, ({ path }) => {
      const file = slashes(relative(app, names.get(path)));
      const name = JSON.stringify(file.replace("views/react/", ""));
      return {
        contents: `import start from "chy-start"; import * as file from ${JSON.stringify("./" + file)}; export default start(${name}, file.default);`,
        resolveDir: app,
      };
    });
    build.onResolve({ filter: /^(chy-start|chyabrung)$/ }, (a) => ({ path: a.path, namespace: "chy" }));
    build.onLoad({ filter: /.*/, namespace: "chy" }, ({ path }) => ({ contents: path === "chyabrung" ? api : start, resolveDir: app }));
  },
};

let result;
try {
  result = await build({
    absWorkingDir: app,
    entryPoints: [...names.keys()].map((name) => ({ in: `chy-component:${name}`, out: name })),
    bundle: true,
    splitting: true,
    format: "esm",
    target: "es2022",
    jsx: "automatic",
    jsxDev: mode !== "release",
    minify: mode === "release",
    sourcemap: mode === "release" ? false : "linked",
    define: { "process.env.NODE_ENV": JSON.stringify(mode === "release" ? "production" : "development") },
    loader: Object.fromEntries("png jpg jpeg gif webp avif svg woff woff2 ttf mp3 mp4".split(" ").map((e) => ["." + e, "file"])),
    logOverride: { "import-is-undefined": "silent" },
    outdir: join(app, out),
    entryNames: "[dir]/[name]-[hash]",
    chunkNames: "shared/[name]-[hash]",
    assetNames: "files/[name]-[hash]",
    publicPath: "/_chy/react",
    metafile: true,
    write: false,
    logLevel: "warning",
    plugins: [chyabrung],
  });
} catch (e) {
  // esbuild has shown its errors.
  if (!e.errors) console.error(e);
  process.exit(1);
}

const dir = join(app, out);
const inOut = (path) => slashes(relative(dir, join(app, path)));
const manifest = {};
for (const [path, file] of Object.entries(result.metafile.outputs)) {
  const name = /^chy-component:(.*)$/.exec(file.entryPoint ?? "")?.[1];
  if (name && names.has(name)) manifest[name] = { js: inOut(path), css: file.cssBundle ? inOut(file.cssBundle) : null };
}
const list = JSON.stringify(manifest, null, 2) + "\n";
const listFile = join(dir, "manifest.json");
const before = existsSync(listFile) ? readFileSync(listFile, "utf8") : "";
for (const file of result.outputFiles) {
  if (existsSync(file.path)) continue;
  mkdirSync(dirname(file.path), { recursive: true });
  writeFileSync(file.path, file.contents);
}
// The list comes after the files it names, and old files go last.
if (before !== list) writeFileSync(listFile, list);
const current = new Set([listFile, ...result.outputFiles.map((f) => f.path)]);
for (const file of files(dir)) if (!current.has(file)) rmSync(file);
if (before !== list) console.log("built");
