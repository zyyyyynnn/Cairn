import cp from "node:child_process";
import fs from "node:fs";
import path from "node:path";

import {
  ARCHIVE_FORMAT,
  R2_PREFIX,
  SOURCES_CORRUPT_STATE,
  TARGET_PLATFORM,
  buildKeys,
  computeWorkspaceHashes,
  exportEnv,
  extractR2Archive,
  formatMiB,
  formatSec,
  formatTitle,
  getInput,
  getOutputMode,
  isMainModule,
  normalizeWorkspaceRelPath,
  parseFallbackSlots,
  parseWorkspaceRelPaths,
  renderTable,
  resolveRustPaths,
  sanitizeSlot,
  saveState,
  warn,
} from "./common.mjs";
import { restoreWorkspaceMtimes } from "./manifest.mjs";
import { R2Client } from "./s3.mjs";

function isVerified(head) {
  return head.exists && head.size > 0 && head.meta["archive-format"] === ARCHIVE_FORMAT;
}

async function restoreToolchain(client, { keys, isPr, toolchainHash, rustupHome, toolchainDirName }) {
  if (process.platform !== "win32") {
    return { hit: false, status: "skip (non-windows)", bytes: 0, ms: 0 };
  }
  const start = Date.now();
  const candidates = isPr
    ? [
        { tier: "main", key: keys.toolchainMain },
        { tier: "pr", key: keys.toolchainPr },
      ]
    : [{ tier: "main", key: keys.toolchainMain }];

  for (const cand of candidates) {
    const head = await client.headObject(cand.key);
    if (!isVerified(head) || head.meta["toolchain-hash"] !== toolchainHash) continue;
    try {
      await extractR2Archive(client, cand.key, head.size, rustupHome);
      const ms = Date.now() - start;
      return {
        hit: true,
        tier: cand.tier,
        status: `hit (${cand.tier}, ${formatMiB(head.size)})`,
        bytes: head.size,
        ms,
      };
    } catch (err) {
      warn(`R2 toolchain restore failed for ${cand.key}; falling back to rustup: ${err.message}`);
      fs.rmSync(path.join(rustupHome, "toolchains", toolchainDirName), { recursive: true, force: true });
      return { hit: false, status: "error (fallback)", bytes: 0, ms: Date.now() - start };
    }
  }
  return { hit: false, status: "miss", bytes: 0, ms: Date.now() - start };
}

function clearCargoSources(cargoHome) {
  for (const rel of ["registry", "git"]) {
    fs.rmSync(path.join(cargoHome, rel), { recursive: true, force: true });
  }
}

export async function restoreSources(client, { keys, isPr, lockHash, cargoHome }) {
  const start = Date.now();
  const candidates = isPr
    ? [
        { tier: "pr", keys: keys.sourcesPr },
        { tier: "main", keys: keys.sourcesMain },
      ]
    : [{ tier: "main", keys: keys.sourcesMain }];

  const probed = [];
  for (const cand of candidates) {
    const heads = await Promise.all(cand.keys.map((key) => client.headObject(key)));
    if (!heads.every(isVerified)) continue;
    const locks = heads.map((head) => head.meta["lock-hash"] || "");
    if (!locks[0] || locks.some((lock) => lock !== locks[0])) continue;
    const bytes = heads.reduce((sum, head) => sum + head.size, 0);
    probed.push({
      ...cand,
      heads,
      lockHash: locks[0],
      bytes,
      savedAt: Math.max(...heads.map((head) => Number(head.meta["saved-at"] || 0))),
    });
  }

  const extractShards = async (entry) => {
    const results = await Promise.allSettled(
      entry.keys.map((key, index) => extractR2Archive(client, key, entry.heads[index].size, cargoHome)),
    );
    const rejected = results.find((result) => result.status === "rejected");
    if (rejected) throw rejected.reason;
  };

  let failedExact = false;
  for (const exact of probed.filter((entry) => entry.lockHash === lockHash)) {
    try {
      await extractShards(exact);
      if (process.env.CARGO_NET_OFFLINE !== "false") exportEnv("CARGO_NET_OFFLINE", "true");
      return {
        hit: true,
        exact: true,
        corrupt: failedExact,
        tier: exact.tier,
        status: `hit (${exact.tier}, ${formatMiB(exact.bytes)}, ${exact.keys.length} shards)`,
        bytes: exact.bytes,
        ms: Date.now() - start,
      };
    } catch (err) {
      warn(`R2 cargo sources restore failed for ${exact.tier}: ${err.message}`);
      clearCargoSources(cargoHome);
      failedExact = true;
    }
  }

  const fallbacks = probed
    .filter((entry) => entry.lockHash !== lockHash)
    .sort((a, b) => b.savedAt - a.savedAt);
  if (fallbacks.length > 0) {
    const latest = fallbacks[0];
    try {
      await extractShards(latest);
      return {
        hit: true,
        exact: false,
        corrupt: failedExact,
        tier: latest.tier,
        status: `hit (${latest.tier}/fallback, ${formatMiB(latest.bytes)}, ${latest.keys.length} shards)`,
        bytes: latest.bytes,
        ms: Date.now() - start,
      };
    } catch (err) {
      warn(`R2 cargo sources fallback restore failed for ${latest.tier}: ${err.message}`);
      clearCargoSources(cargoHome);
      return {
        hit: false,
        exact: false,
        corrupt: true,
        status: "error (fallback)",
        bytes: 0,
        ms: Date.now() - start,
      };
    }
  }
  if (failedExact) {
    return {
      hit: false,
      exact: false,
      corrupt: true,
      status: "error (fallback)",
      bytes: 0,
      ms: Date.now() - start,
    };
  }
  return { hit: false, exact: false, status: "miss", bytes: 0, ms: Date.now() - start };
}

async function selectBestTargetCandidate(client, slot, { isPr, configHash, lockHash, targetDir }) {
  const probeList = isPr
    ? [
        { tier: "pr", slot, key: `${R2_PREFIX}/target/pr/${slot}.tar.zst` },
        { tier: "main", slot, key: `${R2_PREFIX}/target/main/${slot}.tar.zst` },
      ]
    : [{ tier: "main", slot, key: `${R2_PREFIX}/target/main/${slot}.tar.zst` }];

  const heads = await Promise.all(
    probeList.map(async (item) => ({ ...item, head: await client.headObject(item.key) })),
  );
  const compatible = heads.filter(
    (entry) =>
      isVerified(entry.head) &&
      entry.head.meta["config-hash"] === configHash &&
      (entry.head.meta["target-dir"] || "target") === targetDir,
  );
  if (compatible.length === 0) return null;

  compatible.sort((a, b) => {
    const aExact = a.head.meta["lock-hash"] === lockHash ? 1 : 0;
    const bExact = b.head.meta["lock-hash"] === lockHash ? 1 : 0;
    if (aExact !== bExact) return bExact - aExact;
    const aSaved = Number(a.head.meta["saved-at"] || 0);
    const bSaved = Number(b.head.meta["saved-at"] || 0);
    if (aSaved !== bSaved) return bSaved - aSaved;
    return a.tier === "pr" ? -1 : 1;
  });

  return compatible[0];
}

async function restoreTarget(
  client,
  { slot, fallbackSlots, isPr, configHash, lockHash, workspace, targetDir, extraTargetPaths },
) {
  const start = Date.now();
  let best = await selectBestTargetCandidate(client, slot, { isPr, configHash, lockHash, targetDir });
  let fromFallback = false;

  if (!best) {
    for (const fbSlot of fallbackSlots) {
      const candidate = await selectBestTargetCandidate(client, fbSlot, {
        isPr,
        configHash,
        lockHash,
        targetDir,
      });
      if (candidate) {
        best = candidate;
        fromFallback = true;
        break;
      }
    }
  }

  if (!best) {
    return {
      hit: false,
      fromFallback: false,
      tier: "",
      lockHash: "",
      wsHash: "",
      configHash: "",
      status: "miss",
      bytes: 0,
      ms: Date.now() - start,
      mtime: null,
    };
  }

  try {
    await extractR2Archive(client, best.key, best.head.size, workspace);
    const mtime = restoreWorkspaceMtimes(workspace, { targetDir });
    const ms = Date.now() - start;
    const matchKind = fromFallback
      ? `sibling:${best.slot}`
      : best.head.meta["lock-hash"] === lockHash
        ? "exact"
        : "lock-fallback";
    return {
      hit: true,
      fromFallback,
      tier: best.tier,
      lockHash: best.head.meta["lock-hash"] || "",
      wsHash: best.head.meta["ws-hash"] || "",
      configHash: best.head.meta["config-hash"] || "",
      status: `hit (${best.tier}/${matchKind}, ${formatMiB(best.head.size)})`,
      bytes: best.head.size,
      ms,
      mtime,
    };
  } catch (err) {
    warn(`R2 target restore failed for ${best.key}; starting with clean ${targetDir}/: ${err.message}`);
    for (const rel of [targetDir, ...extraTargetPaths]) {
      fs.rmSync(path.join(workspace, rel), { recursive: true, force: true });
    }
    return {
      hit: false,
      fromFallback: false,
      tier: "",
      lockHash: "",
      wsHash: "",
      configHash: "",
      status: `error (clean ${targetDir})`,
      bytes: 0,
      ms: Date.now() - start,
      mtime: null,
    };
  }
}

function populateCargoSources(workspace) {
  const start = Date.now();
  const result = cp.spawnSync(
    "cargo",
    [
      "metadata",
      "--locked",
      "--filter-platform",
      TARGET_PLATFORM,
      "--format-version",
      "1",
    ],
    { cwd: workspace, stdio: ["ignore", "ignore", "pipe"], encoding: "utf8" },
  );
  const elapsedMs = Date.now() - start;
  if (result.status !== 0) {
    const detail = (result.stderr || "").trim();
    warn(`cargo metadata pre-fetch exited with status ${result.status}${detail ? `: ${detail}` : ""}; continuing build.`);
    return { ok: false, ms: elapsedMs };
  }
  return { ok: true, ms: elapsedMs };
}

async function main() {
  const totalStart = Date.now();
  const workspace = process.env.GITHUB_WORKSPACE || process.cwd();
  const sharedKey = getInput("shared-key");
  const fallbackKeysRaw = getInput("fallback-keys");
  const targetDir = normalizeWorkspaceRelPath(getInput("target-dir", "target"), "target");
  const extraTargetPaths = parseWorkspaceRelPaths(getInput("extra-target-paths", ""), targetDir);
  const bucket = getInput("r2-bucket");
  const endpoint = getInput("r2-endpoint");
  const accessKeyId = getInput("r2-access-key-id");
  const secretAccessKey = getInput("r2-secret-access-key");

  if (!sharedKey || !bucket || !endpoint || !accessKeyId || !secretAccessKey) {
    throw new Error("Missing required R2 cache inputs.");
  }

  const slot = sanitizeSlot(sharedKey);
  const fallbackSlots = parseFallbackSlots(fallbackKeysRaw, slot);
  const isPr = process.env.GITHUB_EVENT_NAME === "pull_request";
  const keys = buildKeys({ slot, isPr });
  const { cargoHome, rustupHome, toolchainDirName } = resolveRustPaths(workspace);

  const { toolchainHash, lockHash, configHashFor } = computeWorkspaceHashes(workspace);
  const configHash = configHashFor(targetDir);

  const client = new R2Client({ endpoint, bucket, accessKeyId, secretAccessKey });
  let tcRes = { hit: false, status: "miss", bytes: 0, ms: 0 };
  let srcRes = { hit: false, status: "miss", bytes: 0, ms: 0 };
  let tgtRes = {
    hit: false,
    fromFallback: false,
    tier: "",
    lockHash: "",
    wsHash: "",
    configHash: "",
    status: "miss",
    bytes: 0,
    ms: 0,
    mtime: null,
  };

  try {
    [tcRes, srcRes, tgtRes] = await Promise.all([
      restoreToolchain(client, { keys, isPr, toolchainHash, rustupHome, toolchainDirName }),
      restoreSources(client, { keys, isPr, lockHash, cargoHome }),
      restoreTarget(client, {
        slot,
        fallbackSlots,
        isPr,
        configHash,
        lockHash,
        workspace,
        targetDir,
        extraTargetPaths,
      }),
    ]);
  } catch (err) {
    warn(`R2 cache restore encountered an error; continuing without cache: ${err.message}`);
  } finally {
    client.destroy();
  }

  let prefetchRes = null;
  if (!srcRes.exact) {
    prefetchRes = populateCargoSources(workspace);
    if (prefetchRes.ok) {
      srcRes = {
        ...srcRes,
        ms: srcRes.ms + prefetchRes.ms,
        status: srcRes.hit
          ? `${srcRes.status} + pre-fetched`
          : `miss (pre-fetched ${formatSec(prefetchRes.ms)})`,
      };
    } else if (!srcRes.hit) {
      srcRes = {
        ...srcRes,
        ms: srcRes.ms + prefetchRes.ms,
        status: "miss (pre-fetch failed)",
      };
    }
  }

  const buildStartMs = Date.now();
  const totalMs = buildStartMs - totalStart;

  const mtimeNote = tgtRes.mtime
    ? tgtRes.mtime.skippedReason
      ? `skipped (${tgtRes.mtime.skippedReason})`
      : `${tgtRes.mtime.restored} fresh, ${tgtRes.mtime.modified} modified, ${tgtRes.mtime.added} added, ${tgtRes.mtime.deleted} deleted`
    : "n/a";

  const mode = getOutputMode();
  const layerRow = (name, res) => {
    let badge = { text: "MISS", tone: "warn" };
    let detail = "cold build";
    if (res.hit) {
      badge = { text: "HIT", tone: "pass" };
      const paren = res.status.match(/^hit \((.+)\)$/);
      detail = paren ? paren[1].replace(", ", " · ") : res.status;
    } else if (res.status.startsWith("miss (")) {
      const paren = res.status.match(/^miss \((.+)\)$/);
      detail = paren ? `cold build · ${paren[1]}` : "cold build";
    } else if (res.status.startsWith("skip")) {
      badge = { text: "SKIP", tone: "dim" };
      detail = res.status.replace(/^skip\s*\((.+)\)$/, "$1");
    } else if (res.status.startsWith("error")) {
      badge = { text: "WARN", tone: "warn" };
      detail = res.status;
    }
    return [badge, name, formatSec(res.ms), detail];
  };

  const wsBadge = tgtRes.mtime
    ? tgtRes.mtime.skippedReason
      ? { text: "SKIP", tone: "dim" }
      : { text: "FRESH", tone: "pass" }
    : { text: "SKIP", tone: "dim" };

  const hits = [tcRes, srcRes, tgtRes].filter((r) => r.hit).length;
  const footer =
    hits === 3
      ? { tag: "PASS", tone: "pass", detail: `3/3 cache layers hit (${formatSec(totalMs)} wall)` }
      : { tag: "INFO", tone: "accent", detail: `${hits}/3 cache layers hit (${formatSec(totalMs)} wall)` };

  console.log(`${formatTitle(mode, "R2 Cache Restore", `${slot} · tier=${keys.writeTier}`)}\n`);
  console.log(
    renderTable(
      mode,
      ["STATUS", "LAYER", "ELAPSED", "DETAIL"],
      [
        layerRow("Toolchain", tcRes),
        layerRow("Sources", srcRes),
        layerRow("Target", tgtRes),
        [wsBadge, "Workspace", "-", mtimeNote],
      ],
      { indent: 2, footer },
    ),
  );

  saveState("slot", slot);
  saveState("target_dir", targetDir);
  saveState("extra_target_paths", extraTargetPaths.join(","));
  saveState("toolchain_hash", toolchainHash);
  saveState("lock_hash", lockHash);
  saveState("config_hash", configHash);
  saveState("build_start_ms", String(buildStartMs));
  saveState("toolchain_hit", String(tcRes.hit));
  saveState("sources_exact", String(srcRes.exact === true));
  saveState(SOURCES_CORRUPT_STATE, String(srcRes.corrupt === true));
  saveState("target_from_fallback", String(tgtRes.fromFallback));
  saveState("target_restored_tier", tgtRes.tier);
  saveState("target_restored_lock_hash", tgtRes.lockHash);
  saveState("target_restored_ws_hash", tgtRes.wsHash);
  saveState("target_restored_config_hash", tgtRes.configHash);
  saveState("restore_tc_status", `${tcRes.status} (${formatSec(tcRes.ms)})`);
  saveState("restore_src_status", `${srcRes.status} (${formatSec(srcRes.ms)})`);
  saveState("restore_tgt_status", `${tgtRes.status} (${formatSec(tgtRes.ms)})`);
  saveState("restore_mtime_note", mtimeNote);
  saveState("restore_total_ms", String(totalMs));
}

if (isMainModule(import.meta.url)) {
  main().catch((err) => {
    warn(`R2 cache restore aborted gracefully: ${err.message}`);
  });
}
