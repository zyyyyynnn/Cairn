import path from "node:path";

import {
  ARCHIVE_FORMAT,
  R2_PREFIX,
  appendSummary,
  formatMiB,
  hashFileShort,
  sha256Short,
} from "./common.mjs";
import { R2Client } from "./s3.mjs";

const KEEP_ALIVE_PR_SLOTS = new Set([
  "windows-release-engine-pr",
  "windows-release-app-pr",
  "windows-release-setup-pr",
  "windows-bench-query-pr",
]);

function classifyObject(key, head, { toolchainHash, lockHash, configHash }) {
  if (!key.startsWith(`${R2_PREFIX}/`)) {
    return { action: "delete", reason: "legacy prefix" };
  }
  if (!head.exists || head.size <= 0 || head.meta["archive-format"] !== ARCHIVE_FORMAT) {
    return { action: "delete", reason: "unverified format" };
  }

  if (key.startsWith(`${R2_PREFIX}/toolchain/`)) {
    if (head.meta["toolchain-hash"] !== toolchainHash) {
      return { action: "delete", reason: "stale toolchain" };
    }
    return key.startsWith(`${R2_PREFIX}/toolchain/main/`)
      ? { action: "refresh", reason: "active main toolchain" }
      : { action: "keep", reason: "active pr toolchain" };
  }

  if (key.startsWith(`${R2_PREFIX}/sources/`)) {
    if (head.meta["lock-hash"] !== lockHash) {
      return { action: "delete", reason: "stale lockfile sources" };
    }
    return key.startsWith(`${R2_PREFIX}/sources/main/`)
      ? { action: "refresh", reason: "active main sources" }
      : { action: "keep", reason: "active pr sources" };
  }

  if (key.startsWith(`${R2_PREFIX}/target/main/`)) {
    if (head.meta["config-hash"] !== configHash) {
      return { action: "delete", reason: "stale main config" };
    }
    return { action: "refresh", reason: "active main target" };
  }

  if (key.startsWith(`${R2_PREFIX}/target/pr/`)) {
    if (head.meta["config-hash"] !== configHash) {
      return { action: "delete", reason: "stale pr config" };
    }
    const slot = key.slice(`${R2_PREFIX}/target/pr/`.length).replace(/\.tar\.zst$/, "");
    if (KEEP_ALIVE_PR_SLOTS.has(slot)) {
      return { action: "refresh", reason: "active pr-only target" };
    }
    return { action: "keep", reason: "active pr target" };
  }

  return { action: "delete", reason: "unknown key" };
}

async function runPool(items, concurrency, fn) {
  let index = 0;
  const workers = Array.from({ length: Math.min(concurrency, items.length) }, async () => {
    while (index < items.length) {
      const current = items[index++];
      await fn(current);
    }
  });
  await Promise.all(workers);
}

async function main() {
  const bucket = (process.env.R2_BUCKET || "").trim();
  const endpoint = (process.env.R2_ENDPOINT || "").trim();
  const accessKeyId = (process.env.R2_ACCESS_KEY_ID || "").trim();
  const secretAccessKey = (process.env.R2_SECRET_ACCESS_KEY || "").trim();
  if (!bucket || !endpoint || !accessKeyId || !secretAccessKey) {
    console.log("R2 credentials not configured; skipping R2 maintenance.");
    return;
  }

  const workspace = process.env.GITHUB_WORKSPACE || process.cwd();
  const toolchainHash = hashFileShort(path.join(workspace, "rust-toolchain.toml"));
  const lockHash = hashFileShort(path.join(workspace, "Cargo.lock"));
  const cargoConfigHash = hashFileShort(path.join(workspace, ".cargo", "config.toml"));
  const configHash = sha256Short(`${toolchainHash}:${cargoConfigHash}`);

  const client = new R2Client({ endpoint, bucket, accessKeyId, secretAccessKey });
  try {
    const objects = await client.listObjects("");
    const totalBytesBefore = objects.reduce((sum, obj) => sum + obj.size, 0);

    let refreshed = 0;
    let kept = 0;
    let deleted = 0;
    let deletedBytes = 0;
    let remainingBytes = 0;

    await runPool(objects, 8, async (obj) => {
      if (!obj.key.startsWith(`${R2_PREFIX}/`)) {
        await client.deleteObject(obj.key);
        deleted++;
        deletedBytes += obj.size;
        return;
      }
      const head = await client.headObject(obj.key);
      const decision = classifyObject(obj.key, head, { toolchainHash, lockHash, configHash });
      if (decision.action === "delete") {
        await client.deleteObject(obj.key);
        deleted++;
        deletedBytes += obj.size;
        return;
      }
      remainingBytes += obj.size;
      if (decision.action === "refresh") {
        await client.copyObjectInPlace(obj.key, head.meta);
        refreshed++;
      } else {
        kept++;
      }
    });

    const summary = [
      "### Cloudflare R2 Cache Maintenance",
      "",
      "| Metric | Value |",
      "| --- | --- |",
      `| Scanned objects | ${objects.length} (${formatMiB(totalBytesBefore)}) |`,
      `| Refreshed (TTL keep-alive) | ${refreshed} |`,
      `| Kept as-is | ${kept} |`,
      `| Deleted (legacy/stale) | ${deleted} (${formatMiB(deletedBytes)}) |`,
      `| Active R2 storage | ${formatMiB(remainingBytes)} |`,
    ].join("\n");

    console.log(summary);
    appendSummary(summary);
  } finally {
    client.destroy();
  }
}

main().catch((err) => {
  console.error(`R2 maintenance failed: ${err.message}`);
  process.exit(1);
});
