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
const TARGET_LAYOUT = "runner-temp-cargo";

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

function sha256Short(data) {
  return crypto.createHash("sha256").update(data).digest("hex").slice(0, 16);
}

function hashFileShort(filePath) {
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

function parseToolchainChannel(workspace) {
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

export class ArchiveProcessError extends Error {
  constructor(message, { code = null, signal = null, stderr = "" } = {}) {
    super(message);
    this.name = "ArchiveProcessError";
    this.code = code;
    this.signal = signal;
    this.stderr = stderr;
  }
}

export function isArchiveProcessError(err) {
  return err instanceof ArchiveProcessError;
}

export function logArchiveFailure(message) {
  console.log(`::error title=R2 Cache Archive Failure::${message}`);
}

const TAR_UTF8_ENV = { LC_ALL: "C.UTF-8", LANG: "C.UTF-8" };

function tarEnv() {
  return { ...process.env, ...TAR_UTF8_ENV };
}

function tarOverride(kind) {
  if (kind === "archive") {
    return process.env.CAIRN_TAR_ARCHIVE_BIN || process.env.CAIRN_TAR_BIN || null;
  }
  return process.env.CAIRN_TAR_EXTRACT_BIN || process.env.CAIRN_TAR_BIN || null;
}

export function tarCandidates(kind) {
  const override = tarOverride(kind);
  if (override) return [override];
  if (process.platform === "win32") {
    const candidates = [
      path.join(process.env.SystemRoot || "C:\\Windows", "System32", "tar.exe"),
      path.join(process.env.ProgramFiles || "C:\\Program Files", "Git", "usr", "bin", "tar.exe"),
    ];
    return candidates.filter((candidate) => fs.existsSync(candidate));
  }
  return ["tar"];
}

function spawnCollect(exe, args, cwd) {
  return new Promise((resolve) => {
    const child = cp.spawn(exe, args, { cwd, stdio: ["ignore", "pipe", "pipe"], env: tarEnv() });
    const stdout = [];
    const stderr = [];
    child.stdout.on("data", (chunk) => stdout.push(chunk));
    child.stderr.on("data", (chunk) => stderr.push(chunk));
    child.on("close", (code, signal) =>
      resolve({ code, signal, stdout: Buffer.concat(stdout), stderr: Buffer.concat(stderr) }),
    );
    child.on("error", (err) => resolve({ code: -1, signal: null, stdout: Buffer.alloc(0), stderr: Buffer.from(err.message) }));
  });
}

async function probeTarExecutable(exe) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-tar-probe-"));
  try {
    const probeName = "probe-测试-é-🚀.txt";
    fs.writeFileSync(path.join(dir, probeName), "probe", "utf8");
    const created = await spawnCollect(exe, ["-cf", "probe.tar", probeName], dir);
    if (created.code !== 0) return false;
    const listed = await spawnCollect(exe, ["-tf", "probe.tar"], dir);
    return listed.code === 0 && listed.stdout.toString("utf8").includes("测试");
  } catch {
    return false;
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

const tarResolutionCache = new Map();

export async function resolveTarExecutable(kind) {
  if (tarResolutionCache.has(kind)) return tarResolutionCache.get(kind);
  const candidates = tarCandidates(kind);
  let chosen = candidates[0] || "tar";
  if (!tarOverride(kind) && candidates.length > 0) {
    for (const candidate of candidates) {
      if (await probeTarExecutable(candidate)) {
        chosen = candidate;
        break;
      }
    }
  }
  tarResolutionCache.set(kind, chosen);
  return chosen;
}

export function formatMiB(bytes) {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export function formatSec(ms) {
  return `${(ms / 1000).toFixed(1)}s`;
}

function waitForProcess(child, label, stderrChunks, { archive = false } = {}) {
  const fail = (message, code = null, signal = null) => {
    const stderr = Buffer.concat(stderrChunks).toString("utf8").trim();
    const detail = stderr ? `: ${stderr.slice(0, 500)}` : "";
    const full = `${message}${detail}`;
    return archive ? new ArchiveProcessError(full, { code, signal, stderr }) : new Error(full);
  };
  return new Promise((resolve, reject) => {
    child.on("error", (err) => reject(fail(`${label} failed to spawn: ${err.message}`)));
    child.on("close", (code, signal) => {
      if (code === 0) {
        resolve();
        return;
      }
      reject(fail(`${label} exited with code=${code} signal=${signal}`, code, signal));
    });
  });
}

export async function createTarArchive(cwd, items, excludes, { tarExe = null, label = "tar archive" } = {}) {
  const exe = tarExe || (await resolveTarExecutable("archive"));
  const args = [];
  for (const pattern of excludes) {
    args.push(`--exclude=${pattern}`);
  }
  args.push("-cf", "-", ...items);
  const tar = cp.spawn(exe, args, {
    cwd,
    stdio: ["ignore", "pipe", "pipe"],
    env: tarEnv(),
  });
  const stderrChunks = [];
  tar.stderr.on("data", (chunk) => stderrChunks.push(chunk));
  const done = waitForProcess(tar, label, stderrChunks, { archive: true });
  done.catch(() => {});
  return { stream: tar.stdout, done, kill: () => tar.kill() };
}

export async function extractTarArchive(readable, destDir, { tarExe = null, label = "tar extract" } = {}) {
  const exe = tarExe || (await resolveTarExecutable("extract"));
  fs.mkdirSync(destDir, { recursive: true });
  const tar = cp.spawn(exe, ["-xf", "-"], {
    cwd: destDir,
    stdio: ["pipe", "ignore", "pipe"],
    env: tarEnv(),
  });
  const stderrChunks = [];
  tar.stderr.on("data", (chunk) => stderrChunks.push(chunk));
  const done = waitForProcess(tar, label, stderrChunks, { archive: true });
  const pipeDone = pipeline(readable, tar.stdin).catch((err) => {
    tar.kill();
    throw err;
  });
  try {
    await Promise.all([pipeDone, done]);
  } catch (err) {
    tar.kill();
    await Promise.allSettled([pipeDone, done]);
    throw err;
  }
}

export async function extractR2Archive(client, key, totalSize, destDir) {
  const decomp = zlib.createZstdDecompress();
  const extracted = extractTarArchive(decomp, destDir, { label: `tar extract (${key})` });
  extracted.catch(() => {});
  try {
    await Promise.all([client.downloadToStream(key, totalSize, decomp), extracted]);
  } catch (err) {
    decomp.destroy(err);
    await Promise.allSettled([extracted]);
    throw err;
  }
}

export async function uploadR2Archive(client, key, cwd, items, excludes, meta) {
  const { stream, done, kill } = await createTarArchive(cwd, items, excludes, {
    label: `tar archive (${key})`,
  });
  const comp = zlib.createZstdCompress({
    params: {
      [zlib.constants.ZSTD_c_compressionLevel]: 3,
    },
  });
  const pipeDone = pipeline(stream, comp).catch((err) => {
    kill();
    comp.destroy(err);
    throw err;
  });
  pipeDone.catch(() => {});

  try {
    return await client.uploadFromStream(key, comp, {
      meta: { ...meta, "archive-format": ARCHIVE_FORMAT },
      beforeCommit: async () => {
        await pipeDone;
        await done;
      },
    });
  } catch (err) {
    kill();
    comp.destroy(err);
    await Promise.allSettled([pipeDone, done]);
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

const ANSI = {
  reset: "\x1b[0m",
  bold: "\x1b[1m",
  dim: "\x1b[2m",
  pass: "\x1b[1;32m",
  fail: "\x1b[1;31m",
  warn: "\x1b[33m",
  accent: "\x1b[36m",
};

export function getOutputMode() {
  const noColor = Boolean(process.env.NO_COLOR);
  if (noColor) return "plain";
  if (process.env.GITHUB_ACTIONS === "true") return "github";
  if (process.stdout.isTTY || (process.env.CLICOLOR_FORCE && process.env.CLICOLOR_FORCE !== "0")) {
    return "terminal";
  }
  return "plain";
}

export function paint(mode, tone, text) {
  if (mode === "plain" || !tone || tone === "normal" || !text) return String(text);
  const code = ANSI[tone];
  return code ? `${code}${text}${ANSI.reset}` : String(text);
}

function stripAnsi(text) {
  return String(text).replace(/\x1b\[[0-9;]*[A-Za-z]/g, "");
}

function charDisplayWidth(cp) {
  if (
    cp < 0x20 ||
    cp === 0x7f ||
    (cp >= 0x0300 && cp <= 0x036f) ||
    (cp >= 0x1ab0 && cp <= 0x1aff) ||
    (cp >= 0x1dc0 && cp <= 0x1dff) ||
    (cp >= 0x20d0 && cp <= 0x20ff) ||
    (cp >= 0xfe20 && cp <= 0xfe2f)
  ) {
    return 0;
  }
  if (
    (cp >= 0x1100 && cp <= 0x115f) ||
    cp === 0x2329 ||
    cp === 0x232a ||
    (cp >= 0x2e80 && cp <= 0x303e) ||
    (cp >= 0x3040 && cp <= 0xa4cf) ||
    (cp >= 0xac00 && cp <= 0xd7a3) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xfe10 && cp <= 0xfe19) ||
    (cp >= 0xfe30 && cp <= 0xfe6f) ||
    (cp >= 0xff00 && cp <= 0xff60) ||
    (cp >= 0xffe0 && cp <= 0xffe6) ||
    (cp >= 0x20000 && cp <= 0x3fffd)
  ) {
    return 2;
  }
  return 1;
}

function displayWidth(text) {
  let width = 0;
  for (const ch of stripAnsi(text)) {
    width += charDisplayWidth(ch.codePointAt(0));
  }
  return width;
}

function padLeft(text, width) {
  const visible = displayWidth(text);
  return visible >= width ? text : `${text}${" ".repeat(width - visible)}`;
}

export function formatTitle(mode, title, subtitle = "") {
  const head = paint(mode, "bold", title);
  return subtitle ? `${head} ${paint(mode, "dim", `(${subtitle})`)}` : head;
}

export function renderTable(mode, headers, rows, { indent = 2, footer = null } = {}) {
  const gap = "  ";
  const prefix = " ".repeat(indent);
  const cols = headers.length;
  const widths = headers.map((h) => displayWidth(h));
  for (const row of rows) {
    for (let i = 0; i < cols; i++) {
      const cell = row[i];
      const text = typeof cell === "object" && cell !== null ? String(cell.text ?? "") : String(cell ?? "");
      const w = displayWidth(text);
      if (w > widths[i]) widths[i] = w;
    }
  }
  if (footer?.tag) {
    const tagWidth = displayWidth(footer.tag);
    if (tagWidth > widths[0]) widths[0] = tagWidth;
  }

  const ruleChar = mode === "plain" ? "-" : "─";
  const tableWidth = widths.reduce((sum, w) => sum + w, 0) + gap.length * Math.max(0, cols - 1);
  const footerWidth = footer
    ? (cols === 1 ? displayWidth(footer.tag) : widths[0]) + gap.length + displayWidth(footer.detail)
    : 0;
  const totalWidth = Math.max(tableWidth, footerWidth);
  const lines = [];

  const headerLine = headers
    .map((h, i) => {
      const styled = paint(mode, "dim", h);
      return i + 1 === cols ? styled : padLeft(styled, widths[i]);
    })
    .join(gap);
  lines.push(`${prefix}${headerLine}`);

  const underlineLine = widths.map((w) => paint(mode, "dim", ruleChar.repeat(w))).join(gap);
  lines.push(`${prefix}${underlineLine}`);

  for (const row of rows) {
    const rowLine = headers
      .map((_, i) => {
        const cell = row[i];
        const raw = typeof cell === "object" && cell !== null ? String(cell.text ?? "") : String(cell ?? "");
        const tone = typeof cell === "object" && cell !== null ? cell.tone : "normal";
        const styled = paint(mode, tone, raw);
        return i + 1 === cols ? styled : padLeft(styled, widths[i]);
      })
      .join(gap);
    lines.push(`${prefix}${rowLine}`);
  }

  lines.push(`${prefix}${paint(mode, "dim", ruleChar.repeat(totalWidth))}`);
  if (footer) {
    const styledTag = paint(mode, footer.tone || "normal", footer.tag);
    if (cols === 1) {
      lines.push(`${prefix}${styledTag}${gap}${footer.detail}`);
    } else {
      lines.push(`${prefix}${padLeft(styledTag, widths[0])}${gap}${footer.detail}`);
    }
  }
  return lines.join("\n");
}
