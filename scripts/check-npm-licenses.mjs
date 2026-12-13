#!/usr/bin/env node
// Fails if any production npm dependency (what ships in the app bundle) has a
// license outside the allowlist. No third-party dependencies on purpose.
import { execSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const ALLOWED = new Set([
  "MIT",
  "Apache-2.0",
  "BSD-2-Clause",
  "BSD-3-Clause",
  "ISC",
  "0BSD",
  "MPL-2.0",
  "Unicode-3.0",
  "CC0-1.0",
]);

/** Accepts `A OR B` if any side is allowed, `A AND B` only if both are. */
function allowed(expr) {
  const e = expr.replace(/[()]/g, "").trim();
  if (e.includes(" OR ")) return e.split(" OR ").some(allowed);
  if (e.includes(" AND ")) return e.split(" AND ").every(allowed);
  return ALLOWED.has(e);
}

// Fixed command string, no user input: safe to run through the shell.
const tree = JSON.parse(
  execSync("npm ls --omit=dev --all --json --long", {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  }),
);

const seen = new Map();
(function walk(deps) {
  for (const [name, info] of Object.entries(deps ?? {})) {
    if (!info.path || seen.has(info.path)) continue;
    let license = "UNKNOWN";
    try {
      const pkg = JSON.parse(readFileSync(join(info.path, "package.json"), "utf8"));
      license = typeof pkg.license === "string" ? pkg.license : (pkg.license?.type ?? "UNKNOWN");
    } catch {}
    seen.set(info.path, { name: `${name}@${info.version}`, license });
    walk(info.dependencies);
  }
})(tree.dependencies);

const bad = [...seen.values()].filter(
  (p) => !p.name.startsWith("@visual-search/") && !allowed(p.license),
);
if (bad.length) {
  console.error("Disallowed npm licenses:");
  for (const p of bad) console.error(`  ${p.name}: ${p.license}`);
  process.exit(1);
}
console.log(`npm licenses ok (${seen.size} production packages)`);
