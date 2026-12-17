import { createHash } from "node:crypto";
import { existsSync, lstatSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

function fail(message) {
  console.error(message);
  process.exit(1);
}

const args = process.argv.slice(2);
let outDir = "dist";
let versionArg = "";
const explicitAssets = [];

for (let i = 0; i < args.length; i++) {
  const arg = args[i];
  if (arg === "--out-dir") {
    const val = args[++i];
    if (!val) fail("缺少 --out-dir 参数值");
    outDir = val;
  } else if (arg === "--asset") {
    const val = args[++i];
    if (!val) fail("缺少 --asset 参数值");
    explicitAssets.push(val);
  } else if (arg === "--version") {
    const val = args[++i];
    if (!val) fail("缺少 --version 参数值");
    versionArg = val;
  } else {
    fail("Usage: node scripts/manifest.mjs [--out-dir <dir>] [--asset <name>]... [--version <X.Y.Z>]");
  }
}

const pkg = JSON.parse(readFileSync("apps/desk/package.json", "utf8"));
const version = (versionArg || pkg.version || "").trim();
if (!/^\d+\.\d+\.\d+$/.test(version)) {
  fail(`无效的版本号: ${version}`);
}

const repo = (process.env.GITHUB_REPOSITORY || "Hxgh/insen").trim();
if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repo)) {
  fail(`无效的仓库名: ${repo}`);
}

const tag = (process.env.RELEASE_TAG || `v${version}`).trim();
if (!tag || /\s/.test(tag)) {
  fail(`无效的发布标签: ${tag}`);
}

const notes = (process.env.RELEASE_NOTES || "").trim();

const outStat = lstatSync(outDir, { throwIfNoEntry: false });
if (!outStat || outStat.isSymbolicLink() || !outStat.isDirectory()) {
  fail(`输出目录不可用: ${outDir}`);
}

const knownAssets = [
  [`Insen-${version}-arm64.dmg`, "darwin-aarch64-dmg"],
  [`Insen-${version}-arm64-unsigned.dmg`, "darwin-aarch64-unsigned-dmg"],
];
const platformByName = new Map(knownAssets);

let assetNames;
if (explicitAssets.length) {
  assetNames = [];
  for (const raw of explicitAssets) {
    if (raw.includes("/") || raw.includes("\\") || raw === ".." || basename(raw) !== raw) {
      fail(`无效的资产文件名: ${raw}`);
    }
    if (!platformByName.has(raw)) {
      fail(`不支持的资产文件名（与当前版本 ${version} 不匹配）: ${raw}`);
    }
    if (!assetNames.includes(raw)) {
      assetNames.push(raw);
    }
  }
} else {
  assetNames = knownAssets.map(([name]) => name).filter((name) => existsSync(join(outDir, name)));
}

if (!assetNames.length) {
  fail(`在 ${outDir} 中未找到版本 ${version} 的 DMG 产物`);
}

const sumsLines = [];
const platforms = {};
for (const name of assetNames) {
  const fullPath = join(outDir, name);
  const stat = lstatSync(fullPath, { throwIfNoEntry: false });
  if (!stat || stat.isSymbolicLink() || !stat.isFile()) {
    fail(`产物不可用或为符号链接: ${fullPath}`);
  }
  const bytes = readFileSync(fullPath);
  if (bytes.length === 0) {
    fail(`产物为空文件: ${fullPath}`);
  }
  const sha256 = createHash("sha256").update(bytes).digest("hex").toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(sha256)) {
    fail(`SHA-256 校验值无效: ${name}`);
  }
  const platformKey = platformByName.get(name);
  platforms[platformKey] = {
    url: `https://github.com/${repo}/releases/download/${tag}/${name}`,
    sha256,
    size: bytes.length,
  };
  sumsLines.push(`${sha256}  ${name}`);
}

const manifest = {
  version,
  tag,
  pub_date: new Date().toISOString(),
  notes,
  url: `https://github.com/${repo}/releases/tag/${tag}`,
  platforms,
};

writeFileSync(join(outDir, "SHA256SUMS.txt"), sumsLines.join("\n") + "\n");
writeFileSync(join(outDir, "latest.json"), JSON.stringify(manifest, null, 2) + "\n");
