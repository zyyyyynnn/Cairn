import crypto from "node:crypto";
import cp from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";

export const R2_PREFIX = "ci-cache";
export const TARGET_PLATFORM = "x86_64-pc-windows-msvc";
export const ARCHIVE_FORMAT = "tar-zstd-verified";
export const SOURCE_ARCHIVE_SHARDS = ["meta", "src-a", "src-b"];
export const SOURCES_CORRUPT_STATE = "sources_corrupt";

export function sourceArchiveKeys(tier) {
  return SOURCE_ARCHIVE_SHARDS.map((shard) => `${R2_PREFIX}/sources/${tier}/windows-x64-${shard}.tar.zst`);
}

function realPathOrSelf(filePath) {
  try {
    return fs.realpathSync(filePath);
  } catch {
    return filePath;
  }
}

export function isMainModule(metaUrl) {
  if (!process.argv[1]) return false;
  const candidate = realPathOrSelf(path.resolve(process.argv[1]));
  const self = realPathOrSelf(fileURLToPath(metaUrl));
  return process.platform === "win32"
    ? candidate.toLowerCase() === self.toLowerCase()
    : candidate === self;
}
const TARGET_LAYOUT = "runner-temp-cargo";
const NSH_TARGETS = new Map([
  ["desktop/target", {
    generated: "desktop/.nsh/rust",
    hostProfile: "debug",
    cargoProfile: ".github/nsh-fixture-cargo.toml",
    scanDirs: ["crates", "desktop/ext", "xtask"],
    scanRoots: ["assets/icons/cairn.ico"],
  }],
  ["target/bindings", {
    generated: "desktop/.nsh/rust-describe",
    hostProfile: "describe",
    scanDirs: ["crates", "desktop/ext"],
    scanRoots: [],
  }],
]);

export function targetCacheProfile(targetDir = "target") {
  const normalized = normalizeWorkspaceRelPath(targetDir, "target");
  const nsh = NSH_TARGETS.get(normalized);
  const extraExcludes = [];
  if (nsh) {
    // NSH validates the linked hosts against .built. Bindings still need Cargo's debug check graph.
    const host = `${normalized}/${nsh.hostProfile}`;
    extraExcludes.push(`${host}/build`, `${host}/deps`, `${host}/.fingerprint`, `${host}/examples`);
    for (const other of ["release", "runner", "web", "web-dev", "describe"]) {
      if (other !== nsh.hostProfile) extraExcludes.push(`${normalized}/${other}`);
    }
  }
  return {
    targetDir: normalized,
    nsh,
    extraExcludes,
    scanRoots: nsh ? ["desktop/nsh.json", "desktop/nsh.lock", `${nsh.generated}/Cargo.lock`, ...nsh.scanRoots] : [],
    scanDirs: nsh?.scanDirs ?? ["crates", "xtask", "assets", "desktop"],
  };
}

export function computeWorkspaceHashes(workspace) {
  const toolchainHash = hashFileShort(path.join(workspace, "rust-toolchain.toml"));
  const lockHash = hashFileShort(path.join(workspace, "Cargo.lock"));
  const cargoConfigHash = hashFileShort(path.join(workspace, ".cargo", "config.toml"));
  const configHash = sha256Short(`${toolchainHash}:${cargoConfigHash}:${TARGET_LAYOUT}`);
  const modules = hashFileShort(path.join(workspace, "desktop", "nsh.lock"));
  const host = hashFileShort(path.join(workspace, "crates", "cairn-host", "Cargo.toml"));
  const compiler = hashFileShort(path.join(workspace, "scripts", "install-forge.ps1"));
  const nshHashes = new Map();
  for (const [dir, { generated, hostProfile, cargoProfile }] of NSH_TARGETS) {
    const tuning = cargoProfile ? hashFileShort(path.join(workspace, cargoProfile)) : "";
    nshHashes.set(dir, sha256Short(`${configHash}:${modules}:${host}:${generated}:${hostProfile}:${tuning}`));
  }
  const buildHash = sha256Short(`${configHash}:${compiler}`);
  return {
    toolchainHash,
    lockHash,
    configHashFor: (targetDir) => {
      try {
        return nshHashes.get(normalizeWorkspaceRelPath(targetDir, "target")) ?? buildHash;
      } catch {
        return null;
      }
    },
  };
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

export function normalizeWorkspaceRelPath(raw, fallback = "") {
  const cleaned = String(raw || "").trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  if (!cleaned) return fallback;
  if (/^[a-zA-Z]:/.test(cleaned) || cleaned.startsWith("/")) {
    throw new Error(`Cache path must be workspace-relative: ${raw}`);
  }
  const parts = cleaned.split("/").filter((part) => part.length > 0 && part !== ".");
  if (parts.length === 0 || parts.some((part) => part === "..")) {
    throw new Error(`Cache path must stay inside workspace: ${raw}`);
  }
  return parts.join("/");
}

export function parseWorkspaceRelPaths(raw, primaryPath = "") {
  if (!raw) return [];
  const seen = new Set(primaryPath ? [normalizeWorkspaceRelPath(primaryPath)] : []);
  const out = [];
  for (const token of String(raw).split(/[\r\n,]+/)) {
    const trimmed = token.trim();
    if (!trimmed) continue;
    const normalized = normalizeWorkspaceRelPath(trimmed);
    if (normalized && !seen.has(normalized)) {
      seen.add(normalized);
      out.push(normalized);
    }
  }
  return out;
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
  const oneLine = String(message).replace(/\s*\r?\n\s*/g, " ");
  console.log(`::error title=R2 Cache Archive Failure::${oneLine}`);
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

function spawnCollect(exe, args, cwd, input = null) {
  return new Promise((resolve) => {
    const child = cp.spawn(exe, args, { cwd, stdio: ["pipe", "pipe", "pipe"], env: tarEnv() });
    const stdout = [];
    const stderr = [];
    child.stdout.on("data", (chunk) => stdout.push(chunk));
    child.stderr.on("data", (chunk) => stderr.push(chunk));
    child.on("close", (code, signal) =>
      resolve({ code, signal, stdout: Buffer.concat(stdout), stderr: Buffer.concat(stderr) }),
    );
    child.on("error", (err) => resolve({ code: -1, signal: null, stdout: Buffer.alloc(0), stderr: Buffer.from(err.message) }));
    if (input) child.stdin.end(input);
    else child.stdin.end();
  });
}

export async function probeTarExecutable(exe) {
  let dir = null;
  try {
    dir = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-tar-probe-"));
    const probeRel = path.join("sub", "probe-测试-é-🚀.txt");
    fs.mkdirSync(path.join(dir, "sub", ".github"), { recursive: true });
    fs.writeFileSync(path.join(dir, probeRel), "probe-content", "utf8");
    fs.writeFileSync(path.join(dir, "sub", ".github", "probe-exclude.txt"), "excluded", "utf8");
    const created = await spawnCollect(exe, ["--exclude=sub/.github", "-cf", "-", "sub"], dir);
    if (created.code !== 0 || created.stdout.length === 0) return false;
    const outDir = path.join(dir, "out");
    fs.mkdirSync(outDir, { recursive: true });
    const extracted = await spawnCollect(exe, ["-xf", "-"], outDir, created.stdout);
    if (extracted.code !== 0) return false;
    const restored = path.join(outDir, probeRel);
    const contentOk = fs.readFileSync(restored).equals(Buffer.from("probe-content", "utf8"));
    const excludedAbsent = !fs.existsSync(path.join(outDir, "sub", ".github", "probe-exclude.txt"));
    return contentOk && excludedAbsent;
  } catch {
    return false;
  } finally {
    if (dir) {
      try {
        fs.rmSync(dir, { recursive: true, force: true });
      } catch {
        // Probe cleanup is best-effort; a locked temp dir must not fail resolution.
      }
    }
  }
}

const tarResolutionCache = new Map();

export function resolveTarExecutable(kind) {
  if (!tarResolutionCache.has(kind)) {
    const resolution = (async () => {
      const candidates = tarCandidates(kind);
      let chosen;
      let source;
      if (tarOverride(kind)) {
        chosen = candidates[0] || "tar";
        source = "override";
      } else if (candidates.length === 0) {
        chosen = "tar";
        source = "fallback";
      } else {
        chosen = candidates[candidates.length - 1];
        source = "fallback";
        for (const candidate of candidates) {
          let ok = false;
          try {
            ok = await probeTarExecutable(candidate);
          } catch {
            ok = false;
          }
          if (ok) {
            chosen = candidate;
            source = "probe";
            break;
          }
        }
      }
      try {
        console.log(`tar (${kind}): ${chosen} [${source}]`);
      } catch {
        // Diagnostic logging must never fail tar resolution.
      }
      return chosen;
    })();
    tarResolutionCache.set(kind, resolution);
  }
  return tarResolutionCache.get(kind);
}

export function formatMiB(bytes) {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export function formatSec(ms) {
  return `${(ms / 1000).toFixed(1)}s`;
}

function waitForProcess(child, label, stderrChunks) {
  const fail = (message, code = null, signal = null) => {
    const stderr = Buffer.concat(stderrChunks).toString("utf8").trim();
    const detail = stderr ? `: ${stderr.slice(0, 500)}` : "";
    return new ArchiveProcessError(`${message}${detail}`, { code, signal, stderr });
  };
  return new Promise((resolve, reject) => {
    child.on("error", (err) => reject(fail(`${label} failed to spawn: ${err.message}`, err.code ?? null)));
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
  if (items.length === 0) {
    return {
      stream: Readable.from([Buffer.alloc(10240)]),
      done: Promise.resolve(),
      kill: () => {},
    };
  }
  const exe = tarExe || (await resolveTarExecutable("archive"));
  const args = [];
  for (const pattern of excludes) {
    args.push(`--exclude=${pattern}`);
  }
  for (const item of items) {
    if (/[\r\n]/.test(item)) {
      throw new Error(`${label}: archive item contains a newline: ${JSON.stringify(item)}`);
    }
  }
  const listDir = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-tar-list-"));
  const listFile = path.join(listDir, "items.txt");
  fs.writeFileSync(listFile, `${items.join("\n")}\n`, "utf8");
  args.push("-cf", "-", "-T", listFile);
  let tar;
  try {
    tar = cp.spawn(exe, args, {
      cwd,
      stdio: ["ignore", "pipe", "pipe"],
      env: tarEnv(),
    });
  } catch (err) {
    fs.rmSync(listDir, { recursive: true, force: true });
    throw err;
  }
  const stderrChunks = [];
  tar.stderr.on("data", (chunk) => stderrChunks.push(chunk));
  const done = waitForProcess(tar, label, stderrChunks).finally(() => {
    fs.rmSync(listDir, { recursive: true, force: true });
  });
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
  const done = waitForProcess(tar, label, stderrChunks);
  const [pipeResult, tarResult] = await Promise.allSettled([
    pipeline(readable, tar.stdin),
    done,
  ]);
  if (tarResult.status === "rejected") {
    tar.kill();
    throw tarResult.reason;
  }
  if (pipeResult.status === "rejected") {
    const code = pipeResult.reason?.code;
    if (code !== "ERR_STREAM_PREMATURE_CLOSE" && code !== "EPIPE") {
      throw pipeResult.reason;
    }
  }
}

export async function extractR2Archive(client, key, totalSize, destDir) {
  const decomp = zlib.createZstdDecompress();
  const download = client.downloadToStream(key, totalSize, decomp);
  const extracted = extractTarArchive(decomp, destDir, { label: `tar extract (${key})` });
  const [downloadResult, extractResult] = await Promise.allSettled([download, extracted]);
  if (extractResult.status === "rejected") {
    decomp.destroy();
    throw extractResult.reason;
  }
  if (downloadResult.status === "rejected") {
    const code = downloadResult.reason?.code;
    if (code !== "ERR_STREAM_PREMATURE_CLOSE" && code !== "EPIPE") {
      decomp.destroy();
      throw downloadResult.reason;
    }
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
        await done;
        await pipeDone;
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
    slot,
    writeTier,
    toolchainMain: `${R2_PREFIX}/toolchain/main/windows-x64.tar.zst`,
    toolchainPr: `${R2_PREFIX}/toolchain/pr/windows-x64.tar.zst`,
    toolchainWrite: `${R2_PREFIX}/toolchain/${writeTier}/windows-x64.tar.zst`,
    sourcesMain: sourceArchiveKeys("main"),
    sourcesPr: sourceArchiveKeys("pr"),
    sourcesWrite: sourceArchiveKeys(writeTier),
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
