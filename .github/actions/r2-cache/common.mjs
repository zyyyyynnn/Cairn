import crypto from "node:crypto";
import cp from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import zlib from "node:zlib";

export const R2_PREFIX = "ci-cache";
export const TARGET_PLATFORM = "x86_64-pc-windows-msvc";
export const ARCHIVE_FORMAT = "tar-zstd-verified";
export const TARGET_LAYOUT = "runner-temp-cargo";

export function computeWorkspaceHashes(workspace) {
  const toolchainHash = hashFileShort(path.join(workspace, "rust-toolchain.toml"));
  const lockHash = hashFileShort(path.join(workspace, "Cargo.lock"));
  const cargoConfigHash = hashFileShort(path.join(workspace, ".cargo", "config.toml"));
  const configHash = sha256Short(`${toolchainHash}:${cargoConfigHash}:${TARGET_LAYOUT}`);
  return { toolchainHash, lockHash, configHash };
}

export function getInput(name, fallback = "") {
  const key = `INPUT_${name.replace(/ /g, "_").toUpperCase()}`;
  const value = process.env[key];
  return value === undefined ? fallback : value.trim();
}

export function getState(name, fallback = "") {
  const value = process.env[`STATE_${name}`];
  return value === undefined ? fallback : value;
}

function appendFileCommand(envVar, name, value) {
  const filePath = process.env[envVar];
  if (!filePath) return;
  const text = String(value);
  if (!text.includes("\n") && !text.includes("\r")) {
    fs.appendFileSync(filePath, `${name}=${text}\n`, "utf8");
    return;
  }
  const delimiter = `EOF_${crypto.randomBytes(12).toString("hex")}`;
  fs.appendFileSync(filePath, `${name}<<${delimiter}\n${text}\n${delimiter}\n`, "utf8");
}

export function saveState(name, value) {
  appendFileCommand("GITHUB_STATE", name, value);
}

export function exportEnv(name, value) {
  appendFileCommand("GITHUB_ENV", name, value);
}

export function appendSummary(markdown) {
  const summaryPath = process.env.GITHUB_STEP_SUMMARY;
  if (!summaryPath) return;
  fs.appendFileSync(summaryPath, `${markdown}\n`, "utf8");
}

export function warn(message) {
  console.log(`::warning::${message}`);
}

export function sha256Short(data) {
  return crypto.createHash("sha256").update(data).digest("hex").slice(0, 16);
}

export function hashFileShort(filePath) {
  if (!fs.existsSync(filePath)) return "missing";
  return sha256Short(fs.readFileSync(filePath));
}

export function sanitizeSlot(raw) {
  return raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

export function parseFallbackSlots(raw, primarySlot) {
  if (!raw) return [];
  const seen = new Set([primarySlot]);
  const out = [];
  for (const token of raw.split(/[\s,]+/)) {
    const slot = sanitizeSlot(token);
    if (slot && !seen.has(slot)) {
      seen.add(slot);
      out.push(slot);
    }
  }
  return out;
}

export function parseToolchainChannel(workspace) {
  const tomlPath = path.join(workspace, "rust-toolchain.toml");
  const content = fs.readFileSync(tomlPath, "utf8");
  const match = content.match(/^\s*channel\s*=\s*"([^"]+)"/m);
  if (!match) {
    throw new Error(`Could not resolve toolchain channel from ${tomlPath}`);
  }
  return match[1];
}

export function resolveRustPaths(workspace) {
  const home = os.homedir();
  const cargoHome = process.env.CARGO_HOME || path.join(home, ".cargo");
  const rustupHome = process.env.RUSTUP_HOME || path.join(home, ".rustup");
  const channel = parseToolchainChannel(workspace);
  const toolchainDirName = `${channel}-${TARGET_PLATFORM}`;
  return { cargoHome, rustupHome, channel, toolchainDirName };
}

export function archiveTarExecutable() {
  if (process.platform === "win32") {
    const candidates = [
      process.env.CAIRN_TAR_ARCHIVE_BIN,
      process.env.CAIRN_TAR_BIN,
      path.join(process.env.ProgramFiles || "C:\\Program Files", "Git", "usr", "bin", "tar.exe"),
      path.join(process.env.SystemRoot || "C:\\Windows", "System32", "tar.exe"),
    ];
    for (const candidate of candidates) {
      if (candidate && fs.existsSync(candidate)) return candidate;
    }
  }
  return "tar";
}

export function extractTarExecutable() {
  if (process.platform === "win32") {
    const candidates = [
      process.env.CAIRN_TAR_EXTRACT_BIN,
      process.env.CAIRN_TAR_BIN,
      path.join(process.env.SystemRoot || "C:\\Windows", "System32", "tar.exe"),
      path.join(process.env.ProgramFiles || "C:\\Program Files", "Git", "usr", "bin", "tar.exe"),
    ];
    for (const candidate of candidates) {
      if (candidate && fs.existsSync(candidate)) return candidate;
    }
  }
  return "tar";
}

export function formatMiB(bytes) {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export function formatSec(ms) {
  return `${(ms / 1000).toFixed(1)}s`;
}

function waitForProcess(child, label, stderrChunks) {
  return new Promise((resolve, reject) => {
    child.on("error", (err) => reject(new Error(`${label} failed to spawn: ${err.message}`)));
    child.on("close", (code, signal) => {
      if (code === 0) {
        resolve();
        return;
      }
      const stderr = Buffer.concat(stderrChunks).toString("utf8").trim();
      const detail = stderr ? `: ${stderr.slice(0, 500)}` : "";
      reject(new Error(`${label} exited with code=${code} signal=${signal}${detail}`));
    });
  });
}

export async function extractR2Archive(client, key, totalSize, destDir) {
  fs.mkdirSync(destDir, { recursive: true });
  const tar = cp.spawn(extractTarExecutable(), ["-xf", "-"], {
    cwd: destDir,
    stdio: ["pipe", "ignore", "pipe"],
  });
  const stderrChunks = [];
  tar.stderr.on("data", (chunk) => stderrChunks.push(chunk));

  const decomp = zlib.createZstdDecompress();
  const tarExit = waitForProcess(tar, `tar extract (${key})`, stderrChunks);
  const pipeDone = pipeline(decomp, tar.stdin).catch((err) => {
    tar.kill();
    throw err;
  });

  try {
    await Promise.all([
      client.downloadToStream(key, totalSize, decomp),
      pipeDone,
      tarExit,
    ]);
  } catch (err) {
    tar.kill();
    await Promise.allSettled([pipeDone, tarExit]);
    throw err;
  }
}

export async function uploadR2Archive(client, key, cwd, items, excludes, meta) {
  const args = [];
  for (const pattern of excludes) {
    args.push(`--exclude=${pattern}`);
  }
  args.push("-cf", "-", ...items);

  const tar = cp.spawn(archiveTarExecutable(), args, {
    cwd,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const stderrChunks = [];
  tar.stderr.on("data", (chunk) => stderrChunks.push(chunk));

  const comp = zlib.createZstdCompress({
    params: {
      [zlib.constants.ZSTD_c_compressionLevel]: 3,
    },
  });

  const tarExit = waitForProcess(tar, `tar archive (${key})`, stderrChunks);
  const pipeDone = pipeline(tar.stdout, comp).catch((err) => {
    tar.kill();
    comp.destroy(err);
    throw err;
  });
  tarExit.catch(() => {});
  pipeDone.catch(() => {});

  try {
    return await client.uploadFromStream(key, comp, {
      meta: { ...meta, "archive-format": ARCHIVE_FORMAT },
      beforeCommit: async () => {
        await pipeDone;
        await tarExit;
      },
    });
  } catch (err) {
    tar.kill();
    comp.destroy(err);
    await Promise.allSettled([pipeDone, tarExit]);
    throw err;
  }
}

export function buildKeys({ slot, isPr }) {
  const writeTier = isPr ? "pr" : "main";
  return {
    writeTier,
    toolchainMain: `${R2_PREFIX}/toolchain/main/windows-x64.tar.zst`,
    toolchainPr: `${R2_PREFIX}/toolchain/pr/windows-x64.tar.zst`,
    toolchainWrite: `${R2_PREFIX}/toolchain/${writeTier}/windows-x64.tar.zst`,
    sourcesMain: `${R2_PREFIX}/sources/main/windows-x64.tar.zst`,
    sourcesPr: `${R2_PREFIX}/sources/pr/windows-x64.tar.zst`,
    sourcesWrite: `${R2_PREFIX}/sources/${writeTier}/windows-x64.tar.zst`,
    targetMain: `${R2_PREFIX}/target/main/${slot}.tar.zst`,
    targetPr: `${R2_PREFIX}/target/pr/${slot}.tar.zst`,
    targetWrite: `${R2_PREFIX}/target/${writeTier}/${slot}.tar.zst`,
  };
}
