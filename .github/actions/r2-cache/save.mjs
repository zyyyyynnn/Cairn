import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  ARCHIVE_FORMAT,
  SOURCE_ARCHIVE_SHARDS,
  appendSummary,
  buildKeys,
  formatMiB,
  formatSec,
  formatTitle,
  getInput,
  getOutputMode,
  getState,
  isArchiveProcessError,
  logArchiveFailure,
  normalizeWorkspaceRelPath,
  parseWorkspaceRelPaths,
  renderTable,
  resolveRustPaths,
  targetCacheProfile,
  uploadR2Archive,
  warn,
} from "./common.mjs";
import { writeWorkspaceManifest } from "./manifest.mjs";
import { R2Client } from "./s3.mjs";

export function buildTargetExcludes(targetDir = "target", extraTargetPaths = []) {
  const profile = targetCacheProfile(targetDir);
  const roots = [profile.targetDir, ...extraTargetPaths.map((rel) => normalizeWorkspaceRelPath(rel))];
  const excludes = new Set(["*.pdb"]);
  for (const root of roots) {
    excludes.add(`${root}/doc`);
    excludes.add(`${root}/tmp`);
    excludes.add(`${root}/nextest`);
    excludes.add(`${root}/forge`);
    excludes.add(`${root}/*/incremental`);
    excludes.add(`${root}/*/*/incremental`);
    excludes.add(`${root}/.rustc_info.json`);
  }
  for (const extra of profile.extraExcludes) excludes.add(extra);
  return [...excludes];
}

const TARGET_EXCLUDES = buildTargetExcludes("target");

export const SOURCES_EXCLUDES = [
  "registry/src/*/.github",
  "registry/src/*/*/.github",
  "git/checkouts/*/*/.github",
];

export function classifySaveFailure(err, failOnArchiveError) {
  if (!isArchiveProcessError(err)) return { kind: "warn" };
  return failOnArchiveError ? { kind: "archive-fail", exitCode: 1 } : { kind: "archive-warn" };
}

export function archiveErrorInputEnabled() {
  const value = getInput("fail-on-archive-error", "true").toLowerCase();
  return !["false", "0", "no"].includes(value);
}

export { TARGET_EXCLUDES, hasTargetWritesSince };

async function hasMatchingRemote(client, keys, metaKey, expectedValue) {
  for (const key of keys) {
    const head = await client.headObject(key);
    if (
      head.exists &&
      head.size > 0 &&
      head.meta["archive-format"] === ARCHIVE_FORMAT &&
      head.meta[metaKey] === expectedValue
    ) {
      return true;
    }
  }
  return false;
}

async function saveToolchain(client, { keys, isPr, toolchainHash, toolchainHit, rustupHome, toolchainDirName }) {
  if (process.platform !== "win32") return "skip (non-windows)";
  if (toolchainHit) return "skip (hit)";

  const tcRoot = path.join(rustupHome, "toolchains", toolchainDirName);
  if (!fs.existsSync(path.join(tcRoot, "bin", "rustc.exe"))) {
    return "skip (not installed)";
  }

  const probeKeys = isPr ? [keys.toolchainMain, keys.toolchainPr] : [keys.toolchainMain];
  if (await hasMatchingRemote(client, probeKeys, "toolchain-hash", toolchainHash)) {
    return "skip (present)";
  }

  const items = [];
  for (const sub of ["bin", "lib", "libexec", "etc"]) {
    if (fs.existsSync(path.join(tcRoot, sub))) {
      items.push(`toolchains/${toolchainDirName}/${sub}`);
    }
  }
  if (fs.existsSync(path.join(rustupHome, "update-hashes", toolchainDirName))) {
    items.push(`update-hashes/${toolchainDirName}`);
  }
  if (items.length === 0) return "skip (empty)";

  const start = Date.now();
  const res = await uploadR2Archive(client, keys.toolchainWrite, rustupHome, items, [], {
    "toolchain-hash": toolchainHash,
    "saved-at": String(Date.now()),
  });
  return `uploaded ${formatMiB(res.bytes)} (${res.parts}p, ${formatSec(Date.now() - start)})`;
}

export function sourceArchiveShards(cargoHome) {
  const meta = [];
  for (const rel of ["registry/index", "git/db", "git/checkouts"]) {
    if (fs.existsSync(path.join(cargoHome, rel))) meta.push(rel);
  }
  const buckets = [[], []];
  const bucketFor = (rel) => crypto.createHash("sha1").update(rel).digest()[0] % buckets.length;
  const distributeChildren = (rootRel) => {
    const rootAbs = path.join(cargoHome, rootRel);
    if (!fs.existsSync(rootAbs)) return false;
    let distributed = false;
    for (const registry of fs.readdirSync(rootAbs, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const registryRel = `${rootRel}/${registry.name}`;
      if (!registry.isDirectory()) {
        meta.push(registryRel);
        continue;
      }
      let children;
      try {
        children = fs.readdirSync(path.join(rootAbs, registry.name), { withFileTypes: true });
      } catch {
        meta.push(registryRel);
        continue;
      }
      children.sort((a, b) => a.name.localeCompare(b.name));
      let count = 0;
      for (const child of children) {
        const childRel = `${registryRel}/${child.name}`;
        buckets[bucketFor(childRel)].push(childRel);
        count++;
      }
      if (count === 0) meta.push(registryRel);
      distributed = distributed || count > 0;
    }
    return distributed;
  };

  const sawCache = distributeChildren("registry/cache");
  const sawSrc = distributeChildren("registry/src");
  if (!sawCache && fs.existsSync(path.join(cargoHome, "registry/cache"))) meta.push("registry/cache");
  if (!sawSrc && fs.existsSync(path.join(cargoHome, "registry/src"))) meta.push("registry/src");
  const shardItems = [meta, buckets[0], buckets[1]];
  return SOURCE_ARCHIVE_SHARDS.map((name, index) => ({ name, items: shardItems[index] }));
}

async function sourcesPresentForLock(client, keySets, lockHash) {
  for (const keys of keySets) {
    const heads = await Promise.all(keys.map((key) => client.headObject(key)));
    if (
      heads.every(
        (head) =>
          head.exists &&
          head.size > 0 &&
          head.meta["archive-format"] === ARCHIVE_FORMAT &&
          head.meta["lock-hash"] === lockHash,
      )
    ) {
      return true;
    }
  }
  return false;
}

async function saveSources(client, { keys, isPr, lockHash, sourcesHit, cargoHome }) {
  if (sourcesHit) return "skip (hit)";

  const required = ["registry/index", "registry/cache", "registry/src"];
  for (const rel of required) {
    if (!fs.existsSync(path.join(cargoHome, rel))) {
      return `skip (missing ${rel})`;
    }
  }

  const probeKeySets = isPr ? [keys.sourcesMain, keys.sourcesPr] : [keys.sourcesMain];
  if (await sourcesPresentForLock(client, probeKeySets, lockHash)) {
    return "skip (present)";
  }

  const shards = sourceArchiveShards(cargoHome);
  const savedAt = String(Date.now());
  const start = Date.now();
  let uploadedBytes = 0;
  let uploadedParts = 0;
  let uploadedShards = 0;
  for (let index = 0; index < shards.length; index++) {
    const key = keys.sourcesWrite[index];
    const head = await client.headObject(key);
    if (
      head.exists &&
      head.size > 0 &&
      head.meta["archive-format"] === ARCHIVE_FORMAT &&
      head.meta["lock-hash"] === lockHash
    ) {
      continue;
    }
    const res = await uploadR2Archive(client, key, cargoHome, shards[index].items, SOURCES_EXCLUDES, {
      "lock-hash": lockHash,
      "saved-at": savedAt,
      "source-shard": shards[index].name,
    });
    uploadedBytes += res.bytes;
    uploadedParts += res.parts;
    uploadedShards++;
  }
  if (uploadedShards === 0) return "skip (present)";
  return `uploaded ${formatMiB(uploadedBytes)} (${uploadedParts}p, ${formatSec(Date.now() - start)})`;
}

function isDocOnlyFingerprintDirectory(dir, entries) {
  if (path.basename(dir) !== "fingerprint") return false;
  let hasDoc = false;
  for (const entry of entries) {
    if (entry.name.startsWith("doc-")) {
      hasDoc = true;
    } else if (entry.name !== "invoked.timestamp" || !entry.isFile()) {
      return false;
    }
  }
  return hasDoc;
}

function hasArtifactWritesSince(dir, thresholdMs, depth = 0, seen = new Set()) {
  let key;
  try {
    key = fs.realpathSync(dir);
  } catch {
    return true;
  }
  if (seen.has(key)) return false;
  seen.add(key);
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return true;
  }
  if (isDocOnlyFingerprintDirectory(dir, entries)) return false;
  for (const entry of entries) {
    if (
      depth === 0 &&
      (entry.name.startsWith(".cargo-") ||
        entry.name === ".forge-fp-scan" ||
        entry.name.endsWith(".d") ||
        entry.name.startsWith("doc-") ||
        entry.name === ".cairn-src-manifest.json" ||
        entry.name === ".rustc_info.json" ||
        entry.name === ".rustdoc_fingerprint.json" ||
        entry.name === "CACHEDIR.TAG" ||
        entry.name === "doc" ||
        entry.name === "tmp" ||
        entry.name === "nextest" ||
        entry.name === "incremental")
    ) {
      continue;
    }
    const full = path.join(dir, entry.name);
    let stat;
    try {
      stat = fs.statSync(full);
    } catch {
      return true;
    }
    if (stat.isFile()) {
      if (
        !entry.name.endsWith(".pdb") &&
        !(path.basename(dir) === "fingerprint" && entry.name.startsWith("doc-")) &&
        entry.name !== ".rustdoc_fingerprint.json" &&
        stat.mtimeMs >= thresholdMs
      ) {
        return true;
      }
    } else if (stat.isDirectory()) {
      if (hasArtifactWritesSince(full, thresholdMs, depth + 1, seen)) return true;
    }
  }
  return false;
}

function hasTargetWritesSince(targetDir, thresholdMs) {
  if (!fs.existsSync(targetDir)) return false;
  const profileDirs = [];
  let scanFailed = false;
  const collect = (dir, depth) => {
    let entries;
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      scanFailed = true;
      return;
    }
    for (const entry of entries) {
      if (!entry.isDirectory() && !entry.isSymbolicLink()) continue;
      const candidate = path.join(dir, entry.name);
      let stat;
      try {
        stat = fs.statSync(candidate);
      } catch {
        scanFailed = true;
        continue;
      }
      if (!stat.isDirectory()) continue;
      if (
        fs.existsSync(path.join(candidate, "deps")) ||
        fs.existsSync(path.join(candidate, ".fingerprint")) ||
        fs.existsSync(path.join(candidate, "build"))
      ) {
        profileDirs.push(candidate);
      } else if (depth < 2) {
        collect(candidate, depth + 1);
      }
    }
  };
  collect(targetDir, 0);
  if (scanFailed) return true;
  for (const profileDir of profileDirs) {
    if (hasArtifactWritesSince(profileDir, thresholdMs, 0)) {
      return true;
    }
  }
  return false;
}

export async function saveTarget(
  client,
  {
    keys,
    isPr,
    workspace,
    targetDir,
    extraTargetPaths,
    buildStartMs,
    configHash,
    lockHash,
    fromFallback,
    restoredTier,
    restoredLockHash,
    restoredWsHash,
    restoredConfigHash,
  },
) {
  const profile = targetCacheProfile(targetDir);
  const normalizedTargetDir = profile.targetDir;
  const targetDirAbs = path.join(workspace, normalizedTargetDir);
  if (!fs.existsSync(targetDirAbs)) return `skip (no ${normalizedTargetDir}/)`;

  const reusable =
    !fromFallback &&
    restoredConfigHash === configHash &&
    restoredLockHash === lockHash &&
    (restoredTier === keys.writeTier || (isPr && restoredTier === "main"));
  if (reusable && !profile.nsh && !hasTargetWritesSince(targetDirAbs, buildStartMs)) {
    return "skip (unchanged)";
  }
  const savedAtMs = Date.now();
  const scanned = writeWorkspaceManifest(workspace, {
    buildStartMs,
    savedAtMs,
    lockHash,
    targetDir: normalizedTargetDir,
  });
  if (reusable && profile.nsh && restoredWsHash === scanned.workspaceSrcHash) {
    return "skip (unchanged)";
  }

  const items = [
    normalizedTargetDir,
    ...extraTargetPaths.filter((rel) => fs.existsSync(path.join(workspace, rel))),
  ];
  const excludes = buildTargetExcludes(normalizedTargetDir, extraTargetPaths);
  const start = Date.now();
  const res = await uploadR2Archive(client, keys.targetWrite, workspace, items, excludes, {
    "config-hash": configHash,
    "lock-hash": lockHash,
    "ws-hash": scanned.workspaceSrcHash,
    "target-dir": normalizedTargetDir,
    "saved-at": String(savedAtMs),
  });
  return `uploaded ${formatMiB(res.bytes)} (${res.parts}p, ${formatSec(Date.now() - start)})`;
}

function writeSummary({ slot, writeTier, tcSave, srcSave, tgtSave, saveMs }) {
  const tcRestore = getState("restore_tc_status", "n/a");
  const srcRestore = getState("restore_src_status", "n/a");
  const tgtRestore = getState("restore_tgt_status", "n/a");
  const mtimeNote = getState("restore_mtime_note", "n/a");
  const restoreMs = Number(getState("restore_total_ms", "0"));

  const lines = [
    `### R2 Cache (${slot} · ${writeTier})`,
    "",
    "| Layer | Restore | Save |",
    "| --- | --- | --- |",
    `| Toolchain | ${tcRestore} | ${tcSave} |`,
    `| Cargo sources | ${srcRestore} | ${srcSave} |`,
    `| Target | ${tgtRestore} | ${tgtSave} |`,
    "",
    `Workspace mtimes: ${mtimeNote} · Restore wall: ${formatSec(restoreMs)} · Save wall: ${formatSec(saveMs)}`,
  ];
  appendSummary(lines.join("\n"));
}

async function main() {
  const start = Date.now();
  const workspace = process.env.GITHUB_WORKSPACE || process.cwd();
  const slot = getState("slot");
  if (!slot) return;

  const isPr = process.env.GITHUB_EVENT_NAME === "pull_request";
  const keys = buildKeys({ slot, isPr });
  const saveCache = getInput("save-cache", "true") === "true";

  if (!saveCache) {
    const mode = getOutputMode();
    const roRows = [
      [{ text: "SKIP", tone: "dim" }, "Toolchain", "-", "readonly"],
      [{ text: "SKIP", tone: "dim" }, "Sources", "-", "readonly"],
      [{ text: "SKIP", tone: "dim" }, "Target", "-", "readonly"],
    ];
    console.log(`${formatTitle(mode, "R2 Cache Save", `${slot} · tier=readonly`)}\n`);
    console.log(
      renderTable(mode, ["STATUS", "LAYER", "ELAPSED", "DETAIL"], roRows, {
        indent: 2,
        footer: { tag: "PASS", tone: "pass", detail: "read-only mode, 0 uploads (0.0s wall)" },
      }),
    );
    writeSummary({
      slot,
      writeTier: "readonly",
      tcSave: "skip (readonly)",
      srcSave: "skip (readonly)",
      tgtSave: "skip (readonly)",
      saveMs: 0,
    });
    return;
  }

  const bucket = getInput("r2-bucket");
  const endpoint = getInput("r2-endpoint");
  const accessKeyId = getInput("r2-access-key-id");
  const secretAccessKey = getInput("r2-secret-access-key");
  if (!bucket || !endpoint || !accessKeyId || !secretAccessKey) return;

  const toolchainHash = getState("toolchain_hash");
  const targetDir = normalizeWorkspaceRelPath(getState("target_dir", "target"), "target");
  const extraTargetPaths = parseWorkspaceRelPaths(getState("extra_target_paths", ""), targetDir);
  const lockHash = getState("lock_hash");
  const configHash = getState("config_hash");
  const buildStartMs = Number(getState("build_start_ms", String(Date.now())));
  const toolchainHit = getState("toolchain_hit") === "true";
  const sourcesHit = getState("sources_exact") === "true";
  const fromFallback = getState("target_from_fallback") === "true";
  const restoredTier = getState("target_restored_tier");
  const restoredLockHash = getState("target_restored_lock_hash");
  const restoredWsHash = getState("target_restored_ws_hash");
  const restoredConfigHash = getState("target_restored_config_hash");
  const { cargoHome, rustupHome, toolchainDirName } = resolveRustPaths(workspace);

  const client = new R2Client({ endpoint, bucket, accessKeyId, secretAccessKey });
  const failOnArchiveError = archiveErrorInputEnabled();
  const reportLayerFailure = (label, err) => {
    const clean = String(err.message).replace(/\s*\n\s*/g, " ").replaceAll("|", "\\|");
    const classified = classifySaveFailure(err, failOnArchiveError);
    if (classified.kind === "archive-fail") {
      logArchiveFailure(`${label} save failed: ${err.message}`);
      process.exitCode = classified.exitCode;
      return `archive-error (${clean})`;
    }
    warn(`${label} save failed; continuing: ${clean}`);
    return `error (${clean})`;
  };
  let tcSave = "skip";
  let srcSave = "skip";
  let tgtSave = "skip";

  try {
    try {
      tcSave = await saveToolchain(client, {
        keys,
        isPr,
        toolchainHash,
        toolchainHit,
        rustupHome,
        toolchainDirName,
      });
    } catch (err) {
      tcSave = reportLayerFailure("R2 toolchain", err);
    }

    try {
      srcSave = await saveSources(client, {
        keys,
        isPr,
        lockHash,
        sourcesHit,
        cargoHome,
      });
    } catch (err) {
      srcSave = reportLayerFailure("R2 cargo sources", err);
    }

    try {
      tgtSave = await saveTarget(client, {
        keys,
        isPr,
        workspace,
        targetDir,
        extraTargetPaths,
        buildStartMs,
        configHash,
        lockHash,
        fromFallback,
        restoredTier,
        restoredLockHash,
        restoredWsHash,
        restoredConfigHash,
      });
    } catch (err) {
      tgtSave = reportLayerFailure("R2 target", err);
    }
  } finally {
    client.destroy();
  }

  const saveMs = Date.now() - start;
  const mode = getOutputMode();
  const saveRow = (name, raw) => {
    const up = raw.match(/^uploaded ([^(]+) \((\d+p), ([^)]+)\)$/);
    if (up) {
      return [{ text: "SAVED", tone: "pass" }, name, up[3], `${up[1]} · ${up[2]}`];
    }
    const skip = raw.match(/^skip \((.+)\)$/);
    if (skip) {
      return [{ text: "SKIP", tone: "dim" }, name, "-", skip[1]];
    }
    if (raw.startsWith("archive-error")) {
      return [{ text: "FAIL", tone: "fail" }, name, "-", raw];
    }
    if (raw.startsWith("error")) {
      return [{ text: "WARN", tone: "warn" }, name, "-", raw];
    }
    return [{ text: "SKIP", tone: "dim" }, name, "-", raw];
  };

  const saveRows = [saveRow("Toolchain", tcSave), saveRow("Sources", srcSave), saveRow("Target", tgtSave)];
  const savedCount = saveRows.filter((row) => row[0].text === "SAVED").length;
  const warnCount = saveRows.filter((row) => row[0].text === "WARN").length;
  const failCount = saveRows.filter((row) => row[0].text === "FAIL").length;
  const footer =
    failCount > 0
      ? {
          tag: "FAIL",
          tone: "fail",
          detail: `${savedCount} saved, ${failCount} archive-failed, ${warnCount} failed (${formatSec(saveMs)} wall)`,
        }
      : warnCount > 0
        ? { tag: "WARN", tone: "warn", detail: `${savedCount} saved, ${warnCount} failed (${formatSec(saveMs)} wall)` }
      : {
          tag: "PASS",
          tone: "pass",
          detail:
            savedCount === 0
              ? `unchanged, 0 uploads (${formatSec(saveMs)} wall)`
              : `${savedCount} ${savedCount === 1 ? "layer" : "layers"} saved (${formatSec(saveMs)} wall)`,
        };

  console.log(`${formatTitle(mode, "R2 Cache Save", `${slot} · tier=${keys.writeTier}`)}\n`);
  console.log(
    renderTable(mode, ["STATUS", "LAYER", "ELAPSED", "DETAIL"], saveRows, { indent: 2, footer }),
  );
  writeSummary({ slot, writeTier: keys.writeTier, tcSave, srcSave, tgtSave, saveMs });
}

function entryRealPath(filePath) {
  try {
    return fs.realpathSync(filePath);
  } catch {
    return filePath;
  }
}

const entryCandidate = process.argv[1] ? entryRealPath(path.resolve(process.argv[1])) : "";
const entrySelf = entryRealPath(fileURLToPath(import.meta.url));
const isEntryPoint =
  Boolean(entryCandidate) &&
  (process.platform === "win32"
    ? entryCandidate.toLowerCase() === entrySelf.toLowerCase()
    : entryCandidate === entrySelf);

if (isEntryPoint) {
  main().catch((err) => {
    if (isArchiveProcessError(err) && archiveErrorInputEnabled()) {
      logArchiveFailure(`R2 cache save aborted: ${err.message}`);
      process.exitCode = 1;
      return;
    }
    warn(`R2 cache save aborted gracefully: ${err.message}`);
  });
}
