// node scripts/licences.mjs : writes THIRD_PARTY_LICENSES.txt, the licence
// texts of every package that ends up inside Breeze. Run it after a change of
// dependencies.
import { execSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const run = (c) => execSync(c, { encoding: "utf8", maxBuffer: 1 << 28 });
const texts = new Map();
const bare = [];
const add = (name, licence, dir) => {
  const files = readdirSync(dir).filter((f) => /^(licen[sc]e|copying|notice|unlicense)/i.test(f) && !/\.(rs|js|spdx)$/i.test(f));
  if (!files.length) bare.push(`${name} (${licence})`);
  for (const f of files) {
    let t;
    try {
      t = readFileSync(join(dir, f), "utf8").replace(/\r/g, "").trim();
    } catch {
      continue; // a folder
    }
    const key = t.replace(/\s+/g, " ");
    if (!texts.has(key)) texts.set(key, { t, who: new Set() });
    texts.get(key).who.add(name);
  }
};

const target = "x86_64-pc-windows-msvc";
const used = new Set(run(`cargo tree -p breeze --target ${target} -e normal --prefix none --format "{p}"`).split("\n").map((l) => l.split(" ").slice(0, 2).join(" ")));
for (const p of JSON.parse(run(`cargo metadata --format-version 1 --filter-platform ${target}`)).packages)
  if (p.source && used.has(`${p.name} v${p.version}`)) add(`${p.name} ${p.version}`, p.license, dirname(p.manifest_path));

const seen = new Set();
const npm = (name) => {
  const dir = join("node_modules", name);
  if (seen.has(name) || !existsSync(dir)) return;
  seen.add(name);
  const p = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
  add(`${p.name} ${p.version}`, p.license, dir);
  Object.keys(p.dependencies ?? {}).forEach(npm);
};
Object.keys(JSON.parse(readFileSync("package.json", "utf8")).dependencies).forEach(npm);

const line = "=".repeat(78);
let out = "Breeze contains the packages below. Each stands under the licence that follows its name.\n";
for (const { t, who } of [...texts.values()].sort((a, b) => b.who.size - a.who.size)) out += `\n${line}\n${[...who].join(", ")}\n${line}\n\n${t}\n`;
if (bare.length) out += `\n${line}\nThese name their licence but bring no text of their own:\n${line}\n\n${bare.join("\n")}\n`;
writeFileSync("THIRD_PARTY_LICENSES.txt", out);
console.log(`${texts.size} texts, ${bare.length} without one`);
