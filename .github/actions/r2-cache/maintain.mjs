import {
  ARCHIVE_FORMAT,
  R2_PREFIX,
  SOURCE_ARCHIVE_SHARDS,
  appendSummary,
  computeWorkspaceHashes,
  formatMiB,
  formatTitle,
  getOutputMode,
  paint,
  renderTable,
  sourceArchiveKeys,
} from "./common.mjs";
import { R2Client } from "./s3.mjs";

const SCCACHE_PREFIX = "sccache/";
// Cloudflare bills R2 storage in decimal GB; the sccache budget below is also
// decimal, so the budget trips before the 85% decimal-quota warning line.
const FREE_TIER_BYTES = 10_000_000_000;
const FREE_TIER_WARNING_RATIO = 0.85;
const SCCACHE_BUDGET_BYTES = 8_000_000_000;
const LEGACY_PREFIXES = ["cairn/", "cairn-pr/"];
const MUTANTS_SLOT = "windows-mutants";
const RETIRED_TARGET_SLOTS = new Set(["windows-forge-release", "windows-test-desktop-fixtures"]);
const SCCACHE_MAX_AGE_MS = 14 * 24 * 60 * 60 * 1000;
const MUTANTS_RETENTION_MS = 14 * 24 * 60 * 60 * 1000;

const KEEP_ALIVE_PR_SLOTS = new Set([
  "windows-lint",
  "windows-test-engine",
  "windows-test-service-worker",
  "windows-test-desktop",
  "windows-nextest-engine",
  "windows-nextest-service",
  "windows-nextest-desktop",
  "windows-check-desktop",
  "windows-test-desktop-ui",
  "windows-forge-wrapper",
  "windows-forge-release-preflight",
  "windows-release-engine-pr",
  "windows-release-app-pr",
  "windows-release-setup-pr",
  "windows-release-package-test-pr",
  "windows-bench-query-pr",
]);

function classifyObject(key, head, { toolchainHash, lockHash, configHash, mainHashes }) {
  if (!head.exists || head.size <= 0 || head.meta["archive-format"] !== ARCHIVE_FORMAT) {
    return { action: "delete", reason: "unverified format" };
  }

  if (key.startsWith(`${R2_PREFIX}/toolchain/`)) {
    if (head.meta["toolchain-hash"] !== toolchainHash) {
      return { action: "delete", reason: "stale toolchain" };
    }
    if (!key.startsWith(`${R2_PREFIX}/toolchain/main/`) && mainHashes.toolchain === head.meta["toolchain-hash"]) {
      return { action: "delete", reason: "duplicate of main toolchain" };
    }
    return key.startsWith(`${R2_PREFIX}/toolchain/main/`)
      ? { action: "refresh", reason: "active main toolchain" }
      : { action: "keep", reason: "active pr toolchain" };
  }

  if (key.startsWith(`${R2_PREFIX}/sources/`)) {
    const fileName = key.slice(key.lastIndexOf("/") + 1);
    const shard = fileName.replace(/^windows-x64-/, "").replace(/\.tar\.zst$/, "");
    if (!SOURCE_ARCHIVE_SHARDS.includes(shard)) {
      return { action: "delete", reason: "retired sources archive" };
    }
    if (head.meta["lock-hash"] !== lockHash) {
      return { action: "delete", reason: "stale lockfile sources" };
    }
    if (!key.startsWith(`${R2_PREFIX}/sources/main/`) && mainHashes.sources === head.meta["lock-hash"]) {
      return { action: "delete", reason: "duplicate of main sources" };
    }
    return key.startsWith(`${R2_PREFIX}/sources/main/`)
      ? { action: "refresh", reason: "active main sources" }
      : { action: "keep", reason: "active pr sources" };
  }

  if (key.startsWith(`${R2_PREFIX}/target/main/`)) {
    if (head.meta["config-hash"] !== configHash) {
      return { action: "delete", reason: "stale main config" };
    }
    const slot = key.slice(`${R2_PREFIX}/target/main/`.length).replace(/\.tar\.zst$/, "");
    if (RETIRED_TARGET_SLOTS.has(slot)) {
      return { action: "delete", reason: "retired target slot" };
    }
    if (slot === MUTANTS_SLOT) {
      const savedAtMs = Number(head.meta?.["saved-at"] || 0);
      const modifiedMs =
        parseLastModifiedMs(head.lastModified) ||
        (Number.isFinite(savedAtMs) && savedAtMs > 0 ? savedAtMs : 0);
      if (modifiedMs > 0 && Date.now() - modifiedMs > MUTANTS_RETENTION_MS) {
        return { action: "delete", reason: "stale mutants target" };
      }
      return {
        action: "keep",
        reason:
          modifiedMs > 0
            ? "mutants target within retention"
            : "mutants target retained (timestamp unknown)",
      };
    }
    return { action: "refresh", reason: "active main target" };
  }

  if (key.startsWith(`${R2_PREFIX}/target/pr/`)) {
    if (head.meta["config-hash"] !== configHash) {
      return { action: "delete", reason: "stale pr config" };
    }
    const slot = key.slice(`${R2_PREFIX}/target/pr/`.length).replace(/\.tar\.zst$/, "");
    if (RETIRED_TARGET_SLOTS.has(slot)) {
      return { action: "delete", reason: "retired target slot" };
    }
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

function parseLastModifiedMs(value) {
  const ms = Date.parse(value || "");
  return Number.isFinite(ms) ? ms : 0;
}

async function pruneSccache(client, sccacheObjects, ciCacheBytes) {
  const now = Date.now();
  const toDelete = [];
  const survivors = [];

  for (const obj of sccacheObjects) {
    const modifiedMs = parseLastModifiedMs(obj.lastModified);
    if (modifiedMs > 0 && now - modifiedMs > SCCACHE_MAX_AGE_MS) {
      toDelete.push(obj);
    } else {
      survivors.push(obj);
    }
  }

  let remainingBytes = survivors.reduce((sum, obj) => sum + obj.size, 0);
  survivors.sort((a, b) => parseLastModifiedMs(a.lastModified) - parseLastModifiedMs(b.lastModified));
  for (const obj of survivors) {
    if (ciCacheBytes + remainingBytes <= SCCACHE_BUDGET_BYTES) break;
    toDelete.push(obj);
    remainingBytes -= obj.size;
  }

  let pruned = 0;
  let prunedBytes = 0;
  const failures = [];
  for (let i = 0; i < toDelete.length; i += 1000) {
    const batch = toDelete.slice(i, i + 1000);
    const batchLabel = `batch ${i / 1000 + 1}`;
    try {
      const result = await client.deleteObjects(batch.map((obj) => obj.key));
      const deletedKeys = new Set(result.deletedKeys || []);
      pruned += deletedKeys.size;
      prunedBytes += batch
        .filter((obj) => deletedKeys.has(obj.key))
        .reduce((sum, obj) => sum + obj.size, 0);
      for (const failure of result.failures) {
        failures.push(`${batchLabel}: ${failure.key}: ${failure.code}`);
      }
    } catch (err) {
      failures.push(`${batchLabel}: ${err.message}`);
    }
  }
  if (failures.length > 0) {
    throw new Error(`sccache prune failures: ${failures.join("; ")}`);
  }

  return { pruned, prunedBytes, remainingBytes };
}

async function main() {
  const bucket = (process.env.R2_BUCKET || "").trim();
  const endpoint = (process.env.R2_ENDPOINT || "").trim();
  const accessKeyId = (process.env.R2_ACCESS_KEY_ID || "").trim();
  const secretAccessKey = (process.env.R2_SECRET_ACCESS_KEY || "").trim();
  const mode = getOutputMode();
  if (!bucket || !endpoint || !accessKeyId || !secretAccessKey) {
    console.log(`${formatTitle(mode, "Cloudflare R2 Cache Maintenance")}\n`);
    console.log(`  ${paint(mode, "dim", "SKIP")}  R2 credentials not configured`);
    return;
  }

  const workspace = process.env.GITHUB_WORKSPACE || process.cwd();
  const { toolchainHash, lockHash, configHashFor } = computeWorkspaceHashes(workspace);

  const client = new R2Client({ endpoint, bucket, accessKeyId, secretAccessKey });
  try {
    const objects = await client.listObjects("");
    const totalBytesBefore = objects.reduce((sum, obj) => sum + obj.size, 0);
    const ciCacheObjects = objects.filter((obj) => obj.key.startsWith(`${R2_PREFIX}/`));
    const sccacheObjects = objects.filter((obj) => obj.key.startsWith(SCCACHE_PREFIX));
    const legacyObjects = objects.filter((obj) => LEGACY_PREFIXES.some((prefix) => obj.key.startsWith(prefix)));
    const unknownObjects = objects.filter(
      (obj) =>
        !obj.key.startsWith(`${R2_PREFIX}/`) &&
        !obj.key.startsWith(SCCACHE_PREFIX) &&
        !LEGACY_PREFIXES.some((prefix) => obj.key.startsWith(prefix)),
    );
    const unknownBytes = unknownObjects.reduce((sum, obj) => sum + obj.size, 0);
    if (unknownObjects.length > 0) {
      console.log(
        `::warning::Retained ${unknownObjects.length} unknown R2 object(s) outside registered prefixes (${formatMiB(unknownBytes)}); samples: ${unknownObjects.slice(0, 5).map((obj) => obj.key).join(", ")}`,
      );
    }

    let refreshed = 0;
    let kept = 0;
    let deleted = 0;
    let deletedBytes = 0;
    let remainingBytes = 0;

    for (let i = 0; i < legacyObjects.length; i += 1000) {
      const batch = legacyObjects.slice(i, i + 1000);
      const result = await client.deleteObjects(batch.map((obj) => obj.key));
      const deletedKeys = new Set(result.deletedKeys || []);
      deleted += deletedKeys.size;
      deletedBytes += batch
        .filter((obj) => deletedKeys.has(obj.key))
        .reduce((sum, obj) => sum + obj.size, 0);
      if (result.failures.length > 0) {
        throw new Error(
          `legacy object batch delete failures: ${result.failures.map((failure) => `${failure.key}: ${failure.code}`).join("; ")}`,
        );
      }
    }

    const mainToolchainHead = await client.headObject(`${R2_PREFIX}/toolchain/main/windows-x64.tar.zst`);
    const mainSourceHeads = await Promise.all(sourceArchiveKeys("main").map((key) => client.headObject(key)));
    const mainSourceLocks = mainSourceHeads.map((head) => (head.exists ? head.meta["lock-hash"] || null : null));
    const mainSourcesHash =
      mainSourceLocks.every((lock) => lock && lock === mainSourceLocks[0]) ? mainSourceLocks[0] : null;
    const mainHashes = {
      toolchain: mainToolchainHead.exists ? mainToolchainHead.meta["toolchain-hash"] || null : null,
      sources: mainSourcesHash,
    };

    await runPool(ciCacheObjects, 8, async (obj) => {
      const head = await client.headObject(obj.key);
      const configHash = configHashFor(head.meta?.["target-dir"]);
      const decision = classifyObject(obj.key, head, { toolchainHash, lockHash, configHash, mainHashes });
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

    const sccache = await pruneSccache(client, sccacheObjects, remainingBytes + unknownBytes);
    const totalActiveBytes = remainingBytes + sccache.remainingBytes + unknownBytes;
    const quotaPercent = ((totalActiveBytes / FREE_TIER_BYTES) * 100).toFixed(1);
    if (totalActiveBytes / FREE_TIER_BYTES > FREE_TIER_WARNING_RATIO) {
      console.log(
        `::warning::Active R2 storage ${formatMiB(totalActiveBytes)} exceeds the free-tier warning threshold (${quotaPercent}%)`,
      );
    }

    const pluralObj = (n) => `${n} ${n === 1 ? "object" : "objects"}`;
    const rows = [
      ["Scanned", `${pluralObj(objects.length)} (${formatMiB(totalBytesBefore)})`],
      ["Refreshed", `${pluralObj(refreshed)} (TTL keep-alive)`],
      ["Kept", pluralObj(kept)],
      ["Deleted", `${pluralObj(deleted)} (${formatMiB(deletedBytes)} legacy/stale)`],
      ["sccache pruned", `${pluralObj(sccache.pruned)} (${formatMiB(sccache.prunedBytes)} LRU)`],
      ["Active ci-cache", formatMiB(remainingBytes)],
      ["Active sccache", formatMiB(sccache.remainingBytes)],
      ["Active total", `${formatMiB(totalActiveBytes)} (${quotaPercent}% of free tier)`],
      ["Unknown retained", `${unknownObjects.length} objects (${formatMiB(unknownBytes)})`],
    ];

    console.log(`${formatTitle(mode, "Cloudflare R2 Cache Maintenance")}\n`);
    console.log(
      renderTable(mode, ["METRIC", "VALUE"], rows, {
        indent: 2,
        footer: {
          tag: "PASS",
          tone: "pass",
          detail: `Active R2 storage ${formatMiB(totalActiveBytes)} (${quotaPercent}% of free tier, ${deleted} deleted, ${sccache.pruned} sccache pruned)`,
        },
      }),
    );

    const summary = [
      "### Cloudflare R2 Cache Maintenance",
      "",
      "| Metric | Value |",
      "| --- | --- |",
      ...rows.map(([metric, value]) => `| ${metric} | ${value} |`),
    ].join("\n");

    appendSummary(summary);
  } finally {
    client.destroy();
  }
}

main().catch((err) => {
  const mode = getOutputMode();
  console.error(`${paint(mode, "fail", "FAIL")}  Cloudflare R2 Cache Maintenance\n  ${err.message}`);
  if (mode === "github") {
    console.error(`::error title=R2 Cache Maintenance::${String(err.message).replace(/\r?\n/g, "%0A")}`);
  }
  process.exit(1);
});
