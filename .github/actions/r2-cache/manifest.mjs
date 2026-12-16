import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { FIXTURE_TARGET } from "./common.mjs";

const MANIFEST_FILE = ".cairn-src-manifest.json";

const ROOT_FILES = [
  "Cargo.toml",
  "Cargo.lock",
  "clippy.toml",
  "rust-toolchain.toml",
  ".cargo/config.toml",
];

function manifestPathFor(workspace, targetDir = "target") {
  return path.join(workspace, targetDir, MANIFEST_FILE);
}

function sha256File(absPath) {
  return crypto.createHash("sha256").update(fs.readFileSync(absPath)).digest("hex");
}

function walkFiles(workspace, relDir, out, desktopDirs) {
  const absDir = path.join(workspace, relDir);
  if (!fs.existsSync(absDir)) return;
  const entries = fs.readdirSync(absDir, { withFileTypes: true });
  for (const entry of entries) {
    if (entry.name === ".git" || entry.name === ".nsh" || entry.name === "target" || entry.name === "node_modules") {
      continue;
    }
    const childRel = `${relDir}/${entry.name}`;
    if (childRel === "desktop/tests") continue;
    if (entry.isDirectory()) {
      if (childRel.startsWith("desktop/")) desktopDirs.push(childRel);
      walkFiles(workspace, childRel, out, desktopDirs);
    } else if (entry.isFile()) {
      out.push(childRel);
    }
  }
}

function scanWorkspaceSources(workspace, targetDir) {
  const fixtures = targetDir === FIXTURE_TARGET;
  const roots = fixtures
    ? [...ROOT_FILES, "desktop/nsh.json", "desktop/nsh.lock", "desktop/.nsh/rust/Cargo.lock"]
    : ROOT_FILES;
  const relFiles = roots.filter((rel) => fs.existsSync(path.join(workspace, rel)));
  const desktopDirs = [];
  const dirs = fixtures ? ["crates", "desktop/ext"] : ["crates", "xtask", "assets", "desktop"];
  for (const dir of dirs) walkFiles(workspace, dir, relFiles, desktopDirs);
  relFiles.sort();
  const files = {};
  const wsHasher = crypto.createHash("sha256");
  for (const rel of relFiles) {
    const abs = path.join(workspace, rel);
    const stat = fs.statSync(abs);
    const sha256 = sha256File(abs);
    files[rel] = { sha256, mtimeMs: Math.floor(stat.mtimeMs) };
    wsHasher.update(`${rel}\0${sha256}\n`);
  }
  const clippyHash = files["clippy.toml"] ? files["clippy.toml"].sha256.slice(0, 16) : "none";
  return {
    files,
    desktopDirs,
    clippyHash,
    workspaceSrcHash: wsHasher.digest("hex").slice(0, 16),
  };
}

export function writeWorkspaceManifest(workspace, { buildStartMs, savedAtMs, lockHash, targetDir = "target" }) {
  const scanned = scanWorkspaceSources(workspace, targetDir);
  const manifest = {
    buildStartMs,
    savedAtMs,
    lockHash,
    clippyHash: scanned.clippyHash,
    workspaceSrcHash: scanned.workspaceSrcHash,
    files: scanned.files,
  };
  const outPath = manifestPathFor(workspace, targetDir);
  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, JSON.stringify(manifest), "utf8");
  return scanned;
}

function findEnclosingManifest(workspace, relPath) {
  const parts = relPath.split("/");
  for (let len = parts.length - 1; len >= 1; len--) {
    const candidate = path.join(workspace, ...parts.slice(0, len), "Cargo.toml");
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  const rootManifest = path.join(workspace, "Cargo.toml");
  return fs.existsSync(rootManifest) ? rootManifest : null;
}

export function restoreWorkspaceMtimes(workspace, { targetDir = "target" } = {}) {
  const manifestPath = manifestPathFor(workspace, targetDir);
  const scanned = scanWorkspaceSources(workspace, targetDir);
  if (!fs.existsSync(manifestPath)) {
    return {
      restored: 0,
      modified: 0,
      added: 0,
      deleted: 0,
      skippedReason: "manifest absent",
      workspaceSrcHash: scanned.workspaceSrcHash,
    };
  }

  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  } catch {
    return {
      restored: 0,
      modified: 0,
      added: 0,
      deleted: 0,
      skippedReason: "manifest unreadable",
      workspaceSrcHash: scanned.workspaceSrcHash,
    };
  }

  if (manifest.clippyHash !== scanned.clippyHash) {
    return {
      restored: 0,
      modified: Object.keys(scanned.files).length,
      added: 0,
      deleted: 0,
      skippedReason: "clippy.toml changed",
      workspaceSrcHash: scanned.workspaceSrcHash,
    };
  }

  const prevFiles = manifest.files || {};
  const nowMs = Date.now();
  const buildStartMs = Number(manifest.buildStartMs || manifest.savedAtMs || 0);
  const savedAtMs = Number(manifest.savedAtMs || buildStartMs || 0);
  if (savedAtMs > nowMs + 2_000) {
    return {
      restored: 0,
      modified: Object.keys(scanned.files).length,
      added: 0,
      deleted: 0,
      skippedReason: "clock skew detected",
      workspaceSrcHash: scanned.workspaceSrcHash,
    };
  }
  const safeFreshMs = Math.max(0, Math.min(buildStartMs, nowMs) - 5_000);
  const dirtyDate = new Date(nowMs);

  let restored = 0;
  let modified = 0;
  let added = 0;
  let deleted = 0;
  let desktopChanged = false;
  let desktopFreshMs = safeFreshMs;

  for (const [rel, cur] of Object.entries(scanned.files)) {
    const abs = path.join(workspace, rel);
    const prev = prevFiles[rel];
    if (prev && prev.sha256 === cur.sha256) {
      const targetMs = Math.min(Number(prev.mtimeMs || safeFreshMs), safeFreshMs);
      if (rel.startsWith("desktop/")) desktopFreshMs = Math.min(desktopFreshMs, targetMs);
      const freshDate = new Date(targetMs);
      fs.utimesSync(abs, freshDate, freshDate);
      restored++;
    } else {
      if (rel.startsWith("desktop/")) desktopChanged = true;
      if (prev) modified++;
      else added++;
    }
  }

  const touchedManifests = new Set();
  for (const prevRel of Object.keys(prevFiles)) {
    if (!Object.prototype.hasOwnProperty.call(scanned.files, prevRel)) {
      deleted++;
      if (prevRel.startsWith("desktop/")) desktopChanged = true;
      const crateToml = findEnclosingManifest(workspace, prevRel);
      if (crateToml && !touchedManifests.has(crateToml)) {
        fs.utimesSync(crateToml, dirtyDate, dirtyDate);
        touchedManifests.add(crateToml);
      }
    }
  }

  // Cargo's rerun-if-changed watches directory mtimes as well as the files beneath them.
  if (targetDir !== FIXTURE_TARGET) {
    if (desktopChanged) {
      const hostBuild = path.join(workspace, "crates/cairn-host/build.rs");
      if (fs.existsSync(hostBuild)) fs.utimesSync(hostBuild, dirtyDate, dirtyDate);
    } else {
      // A repacked cache can contain a bundle older than its most recent build start.
      const freshDate = new Date(desktopFreshMs);
      for (const dir of scanned.desktopDirs) fs.utimesSync(path.join(workspace, dir), freshDate, freshDate);
    }
  }

  return {
    restored,
    modified,
    added,
    deleted,
    skippedReason: "",
    workspaceSrcHash: scanned.workspaceSrcHash,
  };
}
