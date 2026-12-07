import cp from "node:child_process";
import fs from "node:fs";
import path from "node:path";

import {
  ARCHIVE_FORMAT,
  R2_PREFIX,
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
  parseFallbackSlots,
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

async function restoreToolchain(client, { keys, isPr, toolchainHash, rustupHome, toolchainDirName, skip }) {
  if (process.platform !== "win32") {
    return { hit: false, status: "skip (non-windows)", bytes: 0, ms: 0 };
  }
  if (skip) {
    return { hit: true, tier: "github-cache", status: "hit (github-cache)", bytes: 0, ms: 0 };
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

async function restoreSources(client, { keys, isPr, lockHash, cargoHome, skip, exactFromGithubCache }) {
  const start = Date.now();
  if (skip) {
    return {
      hit: true,
      exact: exactFromGithubCache,
      tier: "github-cache",
      status: exactFromGithubCache ? "hit (github-cache, exact)" : "hit (github-cache, prefix)",
      bytes: 0,
      ms: 0,
    };
  }
  const candidates = isPr
    ? [
        { tier: "main", key: keys.sourcesMain },
        { tier: "pr", key: keys.sourcesPr },
      ]
    : [{ tier: "main", key: keys.sourcesMain }];

  const probed = [];
  for (const cand of candidates) {
    const head = await client.headObject(cand.key);
    if (isVerified(head)) {
      probed.push({ ...cand, head });
    }
  }

  const exact = probed.find((entry) => entry.head.meta["lock-hash"] === lockHash);
  if (exact) {
    try {
      await extractR2Archive(client, exact.key, exact.head.size, cargoHome);
      exportEnv("CARGO_NET_OFFLINE", "true");
      const ms = Date.now() - start;
      return {
        hit: true,
        exact: true,
        tier: exact.tier,
        status: `hit (${exact.tier}, ${formatMiB(exact.head.size)})`,
        bytes: exact.head.size,
        ms,
      };
    } catch (err) {
      warn(`R2 cargo sources restore failed for ${exact.key}: ${err.message}`);
      return { hit: false, exact: false, status: "error (fallback)", bytes: 0, ms: Date.now() - start };
    }
  }

  if (probed.length > 0) {
    probed.sort((a, b) => Number(b.head.meta["saved-at"] || 0) - Number(a.head.meta["saved-at"] || 0));
    const latest = probed[0];
    try {
      await extractR2Archive(client, latest.key, latest.head.size, cargoHome);
      const ms = Date.now() - start;
      return {
        hit: true,
        exact: false,
        tier: latest.tier,
        status: `hit (${latest.tier}/fallback, ${formatMiB(latest.head.size)})`,
        bytes: latest.head.size,
        ms,
      };
    } catch (err) {
      warn(`R2 cargo sources fallback restore failed for ${latest.key}: ${err.message}`);
      return { hit: false, exact: false, status: "error (fallback)", bytes: 0, ms: Date.now() - start };
    }
  }
  return { hit: false, exact: false, status: "miss", bytes: 0, ms: Date.now() - start };
}

async function selectBestTargetCandidate(client, slot, { isPr, configHash, lockHash }) {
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
    (entry) => isVerified(entry.head) && entry.head.meta["config-hash"] === configHash,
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

async function restoreTarget(client, { slot, fallbackSlots, isPr, configHash, lockHash, workspace }) {
  const start = Date.now();
  let best = await selectBestTargetCandidate(client, slot, { isPr, configHash, lockHash });
  let fromFallback = false;

  if (!best) {
    for (const fbSlot of fallbackSlots) {
      const candidate = await selectBestTargetCandidate(client, fbSlot, {
        isPr,
        configHash,
        lockHash,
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
    const mtime = restoreWorkspaceMtimes(workspace);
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
    warn(`R2 target restore failed for ${best.key}; starting with clean target/: ${err.message}`);
    fs.rmSync(path.join(workspace, "target"), { recursive: true, force: true });
    return {
      hit: false,
      fromFallback: false,
      tier: "",
      lockHash: "",
      wsHash: "",
      configHash: "",
      status: "error (clean target)",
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
  const skipToolchainRestore = getInput("skip-toolchain-restore", "false") === "true";
  const skipSourcesRestore = getInput("skip-sources-restore", "false") === "true";
  const sourcesExactFromGithubCache = getInput("sources-exact", "false") === "true";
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

  const { toolchainHash, lockHash, configHash } = computeWorkspaceHashes(workspace);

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
      restoreToolchain(client, { keys, isPr, toolchainHash, rustupHome, toolchainDirName, skip: skipToolchainRestore }),
      restoreSources(client, { keys, isPr, lockHash, cargoHome, skip: skipSourcesRestore, exactFromGithubCache: sourcesExactFromGithubCache }),
      restoreTarget(client, { slot, fallbackSlots, isPr, configHash, lockHash, workspace }),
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
  saveState("toolchain_hash", toolchainHash);
  saveState("lock_hash", lockHash);
  saveState("config_hash", configHash);
  saveState("build_start_ms", String(buildStartMs));
  saveState("toolchain_hit", String(tcRes.hit));
  saveState("sources_hit", String(srcRes.hit));
  saveState("sources_exact", String(srcRes.exact === true));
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

main().catch((err) => {
  warn(`R2 cache restore aborted gracefully: ${err.message}`);
});
