#!/usr/bin/env node
// Collects the license texts of everything compiled into the app for this
// system: `node scripts/third-party-licenses.mjs <output file>`.
// No third-party dependencies on purpose.
import { execFileSync, execSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const output = process.argv[2];
if (!output) {
  console.error("usage: third-party-licenses.mjs <output file>");
  process.exit(1);
}

const LICENSE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)/i;
const maxBuffer = 256 * 1024 * 1024;

function texts(dir) {
  return readdirSync(dir, { withFileTypes: true })
    .filter((entry) => entry.isFile() && LICENSE_FILE.test(entry.name))
    .map((entry) => readFileSync(join(dir, entry.name), "utf8").replace(/\r\n/g, "\n").trim());
}

/** Crates reachable from the app through normal (not build or dev) dependencies. */
function crates() {
  const host = /^host: (.+)$/m.exec(execFileSync("rustc", ["-vV"], { encoding: "utf8" }))[1];
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--format-version", "1", "--locked", "--filter-platform", host],
      { encoding: "utf8", maxBuffer },
    ),
  );
  const packages = new Map(metadata.packages.map((p) => [p.id, p]));
  const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));
  const seen = new Set();
  const queue = metadata.packages.filter((p) => p.name === "lassofind").map((p) => p.id);
  while (queue.length > 0) {
    const id = queue.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    for (const dep of nodes.get(id).deps) {
      if (dep.dep_kinds.some((kind) => kind.kind === null)) queue.push(dep.pkg);
    }
  }
  return [...seen]
    .map((id) => packages.get(id))
    .filter((p) => p.source !== null)
    .map((p) => ({ ...p, dir: dirname(p.manifest_path) }));
}

/** Production npm packages, plus Svelte, whose runtime is bundled into the UI. */
function npmPackages() {
  // Fixed command string, no user input: safe to run through the shell.
  const paths = execSync("npm ls --omit=dev --all --parseable", { encoding: "utf8", maxBuffer })
    .split(/\r?\n/)
    .filter((path) => /[\\/]node_modules[\\/]/.test(path));
  paths.push(join("node_modules", "svelte"));
  return paths
    .map((dir) => ({ ...JSON.parse(readFileSync(join(dir, "package.json"), "utf8")), dir }))
    .filter((p) => p.name !== "@lassofind/desktop");
}

const byText = new Map();
const withoutText = [];
for (const p of [...crates(), ...npmPackages()]) {
  const source = p.repository?.url ?? p.repository ?? p.homepage ?? "";
  const label = `${p.name} ${p.version} (${p.license ?? "see text"}) ${source}`.trim();
  const found = texts(p.dir);
  if (found.length === 0) withoutText.push(label);
  for (const text of found) byText.set(text, [...(byText.get(text) ?? []), label]);
}

const rule = "=".repeat(80);
const sections = [...byText]
  .map(
    ([text, labels]) => `${rule}\n${[...new Set(labels)].sort().join("\n")}\n${rule}\n\n${text}\n`,
  )
  .sort();
const intro =
  "Lassofind includes the components below. Their source code is at the listed addresses\n" +
  "and, for Rust crates, on https://crates.io.\n";
const rest = `${rule}\nPackages that ship no license file\n${rule}\n\n${withoutText.sort().join("\n")}\n`;

mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, [intro, ...sections, rest].join("\n"));
console.log(`${output}: ${byText.size} texts, ${withoutText.length} packages without a file`);
