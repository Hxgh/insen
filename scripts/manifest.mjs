import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const { version } = JSON.parse(readFileSync("apps/desk/package.json", "utf8"));
const name = `Insen-${version}-arm64.dmg`;
const bytes = readFileSync(`dist/${name}`);
const digest = "sha256:" + createHash("sha256").update(bytes).digest("hex");
const release = {
  tag_name: "v" + version, draft: false, prerelease: false,
  body: process.env.RELEASE_NOTES || "",
  assets: [{ name, size: bytes.length, digest }],
};
writeFileSync("dist/latest.json", JSON.stringify(release, null, 2) + "\n");
writeFileSync(`dist/${name}.sha256`, digest.slice(7) + "  " + name + "\n");
