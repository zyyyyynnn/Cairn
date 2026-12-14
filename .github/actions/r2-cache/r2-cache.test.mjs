import assert from "node:assert/strict";
import cp from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { Readable, Writable } from "node:stream";
import { pipeline } from "node:stream/promises";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import zlib from "node:zlib";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

import {
  ArchiveProcessError,
  createTarArchive,
  extractR2Archive,
  extractTarArchive,
  isArchiveProcessError,
  normalizeWorkspaceRelPath,
  parseWorkspaceRelPaths,
  probeTarExecutable,
  resolveTarExecutable,
  tarCandidates,
  uploadR2Archive,
} from "./common.mjs";
import { restoreWorkspaceMtimes, writeWorkspaceManifest } from "./manifest.mjs";

const {
  SOURCES_EXCLUDES,
  TARGET_EXCLUDES,
  buildTargetExcludes,
  classifySaveFailure,
  hasTargetWritesSince,
} = await import("./save.mjs");

const EMOJI_RS = "测试-é-🚀.rs";
const EMOJI_MD = "bug-report-🐛.md";

function collectStream(readable) {
  const chunks = [];
  const sink = new Writable({
    write(chunk, _encoding, callback) {
      chunks.push(Buffer.from(chunk));
      callback();
    },
  });
  return pipeline(readable, sink).then(() => Buffer.concat(chunks));
}

function writeFixture(root) {
  const files = new Map([
    ["registry/src/index.crates.io-test/sample-crate/src/lib.rs", "pub fn lib() {}\n"],
    [`registry/src/index.crates.io-test/sample-crate/src/${EMOJI_RS}`, "pub fn emoji() {}\n"],
    [`registry/src/index.crates.io-test/sample-crate/.github/ISSUE_TEMPLATE/${EMOJI_MD}`, "template\n"],
    ["registry/src/index.crates.io-test/sample-crate/Cargo.toml", "[package]\nname = \"sample\"\n"],
    ["registry/src/index.crates.io-test/sample-crate/.cargo-ok", ""],
    ["registry/src/index.crates.io-test/sample-crate/build.rs", "fn main() {}\n"],
    ["git/checkouts/sample/rev1/src/lib.rs", "pub fn git_lib() {}\n"],
    ["git/checkouts/sample/rev1/.github/ISSUE_TEMPLATE/bug.md", "template\n"],
    ["target/debug/deps/libsample.rlib", "rlib-bytes"],
    ["target/debug/deps/sample.pdb", "pdb-bytes"],
    ["target/debug/incremental/object.o", "incremental-bytes"],
    ["target/x86_64-pc-windows-msvc/debug/incremental/object.o", "incremental-bytes-2"],
    ["target/doc/index.html", "<html></html>\n"],
    ["target/.rustc_info.json", "{}\n"],
  ]);
  for (const [rel, content] of files) {
    const full = path.join(root, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, content, "utf8");
  }
  return files;
}

async function roundTrip(root, dest, tarExe) {
  const { stream, done } = await createTarArchive(
    root,
    ["registry/src", "git/checkouts", "target"],
    [...SOURCES_EXCLUDES, ...TARGET_EXCLUDES],
    tarExe ? { tarExe } : {},
  );
  const compressed = await collectStream(
    stream.pipe(zlib.createZstdCompress({ params: { [zlib.constants.ZSTD_c_compressionLevel]: 3 } })),
  );
  await done;
  const tarBytes = await collectStream(zlib.createZstdDecompress().end(compressed));
  await extractTarArchive(Readable.from([tarBytes]), dest, tarExe ? { tarExe } : {});
}

function listFiles(dir, base = dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) listFiles(full, base, out);
    else out.push(path.relative(base, full).split(path.sep).join("/"));
  }
  return out;
}

function assertRoundTrip(dest) {
  const crateRel = "registry/src/index.crates.io-test/sample-crate";
  assert.equal(
    fs.readFileSync(path.join(dest, crateRel, "src", EMOJI_RS), "utf8"),
    "pub fn emoji() {}\n",
  );
  const expected = [
    "git/checkouts/sample/rev1/src/lib.rs",
    `registry/src/index.crates.io-test/sample-crate/.cargo-ok`,
    "registry/src/index.crates.io-test/sample-crate/Cargo.toml",
    "registry/src/index.crates.io-test/sample-crate/build.rs",
    "registry/src/index.crates.io-test/sample-crate/src/lib.rs",
    `registry/src/index.crates.io-test/sample-crate/src/${EMOJI_RS}`,
    "target/debug/deps/libsample.rlib",
  ].sort();
  assert.deepEqual(listFiles(dest).sort(), expected);
}

test("tar candidates prefer the System32 tar on Windows", { skip: process.platform !== "win32" }, (t) => {
  const saved = {
    CAIRN_TAR_BIN: process.env.CAIRN_TAR_BIN,
    CAIRN_TAR_ARCHIVE_BIN: process.env.CAIRN_TAR_ARCHIVE_BIN,
    CAIRN_TAR_EXTRACT_BIN: process.env.CAIRN_TAR_EXTRACT_BIN,
  };
  delete process.env.CAIRN_TAR_BIN;
  delete process.env.CAIRN_TAR_ARCHIVE_BIN;
  delete process.env.CAIRN_TAR_EXTRACT_BIN;
  try {
    const systemRoot = process.env.SystemRoot || "C:\\Windows";
    const expected = path.join(systemRoot, "System32", "tar.exe");
    if (!fs.existsSync(expected)) {
      t.skip("System32 tar not present on this host");
      return;
    }
    assert.equal(tarCandidates("archive")[0], expected);
    assert.equal(tarCandidates("extract")[0], expected);
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
});

test("resolved tar archives and restores non-ASCII names with sources and target excludes", async () => {
  const exe = await resolveTarExecutable("archive");
  assert.equal(await probeTarExecutable(exe), true, `resolved tar must pass the probe: ${exe}`);
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-fixture-"));
  const dest = path.join(root, "restore");
  try {
    writeFixture(root);
    await roundTrip(root, dest, null);
    assertRoundTrip(dest);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test(
  "Git usr bin tar with UTF-8 env round-trips non-ASCII names",
  { skip: process.platform !== "win32" },
  async (t) => {
    const gitTar = path.join(
      process.env.ProgramFiles || "C:\\Program Files",
      "Git",
      "usr",
      "bin",
      "tar.exe",
    );
    if (!fs.existsSync(gitTar)) {
      t.skip("Git usr bin tar not present on this host");
      return;
    }
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-gnu-"));
    const dest = path.join(root, "restore");
    try {
      writeFixture(root);
      await roundTrip(root, dest, gitTar);
      assertRoundTrip(dest);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  },
);

test("tar failure to stat a missing item is an archive process error", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-missing-"));
  try {
    await assert.rejects(
      (async () => {
        const { stream, done } = await createTarArchive(root, ["no-such-item"], [], {});
        await collectStream(stream);
        await done;
      })(),
      (err) => isArchiveProcessError(err),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("tar spawn failure is an archive process error", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-spawn-"));
  try {
    await assert.rejects(
      (async () => {
        const { stream, done } = await createTarArchive(root, ["."], [], {
          tarExe: path.join(root, "no-such-tar.exe"),
        });
        await collectStream(stream);
        await done;
      })(),
      (err) => isArchiveProcessError(err),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("upload surfaces tar failure before commit as an archive process error", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-upload-"));
  const client = {
    async uploadFromStream(_key, stream, { beforeCommit }) {
      for await (const _chunk of stream) {
      }
      await beforeCommit();
      return { bytes: 0, parts: 1 };
    },
  };
  try {
    await assert.rejects(
      uploadR2Archive(client, "ci-cache/sources/pr/windows-x64.tar.zst", root, ["no-such-item"], [], {
        "lock-hash": "test",
      }),
      (err) => isArchiveProcessError(err),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("remote upload failure stays a plain error, not an archive process error", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-remote-"));
  try {
    writeFixture(root);
    const client = {
      async uploadFromStream() {
        throw new Error("connect ETIMEDOUT");
      },
    };
    await assert.rejects(
      uploadR2Archive(client, "ci-cache/sources/pr/windows-x64.tar.zst", root, ["registry/src"], [], {
        "lock-hash": "test",
      }),
      (err) => !isArchiveProcessError(err) && /ETIMEDOUT/.test(err.message),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("probe rejects a missing executable and accepts the resolved tar", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-probe-"));
  try {
    assert.equal(await probeTarExecutable(path.join(root, "no-such-tar.exe")), false);
    const resolved = await resolveTarExecutable("archive");
    assert.equal(await probeTarExecutable(resolved), true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("env override is the sole tar candidate", () => {
  const saved = process.env.CAIRN_TAR_ARCHIVE_BIN;
  process.env.CAIRN_TAR_ARCHIVE_BIN = "override-tar";
  try {
    assert.deepEqual(tarCandidates("archive"), ["override-tar"]);
  } finally {
    if (saved === undefined) delete process.env.CAIRN_TAR_ARCHIVE_BIN;
    else process.env.CAIRN_TAR_ARCHIVE_BIN = saved;
  }
});

test("save failure classification separates archive failures from remote failures", () => {
  const archiveErr = new ArchiveProcessError("tar archive exited with code=1", { code: 1 });
  assert.deepEqual(classifySaveFailure(archiveErr, true), { kind: "archive-fail", exitCode: 1 });
  assert.deepEqual(classifySaveFailure(archiveErr, false), { kind: "archive-warn" });
  assert.deepEqual(classifySaveFailure(new Error("connect ETIMEDOUT"), true), { kind: "warn" });
});

test("extractR2Archive restores a zstd tar stream through a fake client", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-extract-"));
  const dest = path.join(root, "restore");
  try {
    writeFixture(root);
    const { stream, done } = await createTarArchive(root, ["registry/src"], SOURCES_EXCLUDES, {});
    const compressed = await collectStream(
      stream.pipe(zlib.createZstdCompress({ params: { [zlib.constants.ZSTD_c_compressionLevel]: 3 } })),
    );
    await done;
    const client = {
      async downloadToStream(_key, _size, writable) {
        await pipeline(Readable.from([compressed]), writable);
      },
    };
    await extractR2Archive(client, "ci-cache/sources/pr/windows-x64.tar.zst", compressed.length, dest);
    assert.equal(
      fs.readFileSync(
        path.join(dest, "registry/src/index.crates.io-test/sample-crate/src", EMOJI_RS),
        "utf8",
      ),
      "pub fn emoji() {}\n",
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("importing save.mjs does not run main", () => {
  const saveUrl = pathToFileURL(path.join(__dirname, "save.mjs")).href;
  const env = {
    ...process.env,
    STATE_slot: "probe-slot",
    GITHUB_WORKSPACE: os.tmpdir(),
    "INPUT_R2-BUCKET": "bucket",
    "INPUT_R2-ENDPOINT": "http://127.0.0.1:1",
    "INPUT_R2-ACCESS-KEY-ID": "key",
    "INPUT_R2-SECRET-ACCESS-KEY": "secret",
  };
  const result = cp.spawnSync(
    process.execPath,
    ["--input-type=module", "-e", `await import(${JSON.stringify(saveUrl)});`],
    { env, encoding: "utf8", timeout: 15000 },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.includes("R2"), false, `unexpected save output: ${result.stdout}`);
});

test("probe applies exclusions while restoring non-ASCII content", async () => {
  const resolved = await resolveTarExecutable("archive");
  assert.equal(await probeTarExecutable(resolved), true);
});

test("resolveTarExecutable logs its choice only on first resolution", async () => {
  const fresh = await import("./common.mjs?log-once");
  const lines = [];
  const original = console.log;
  console.log = (...args) => lines.push(args.join(" "));
  try {
    await fresh.resolveTarExecutable("archive");
    await fresh.resolveTarExecutable("archive");
    await fresh.resolveTarExecutable("extract");
  } finally {
    console.log = original;
  }
  const archiveLines = lines.filter((line) => line.includes("(archive)"));
  assert.equal(archiveLines.length, 1);
  assert.match(archiveLines[0], /tar \(archive\): .+ \[(override|probe|fallback)\]/);
  const extractLines = lines.filter((line) => line.includes("(extract)"));
  assert.equal(extractLines.length, 1);
  assert.match(extractLines[0], /tar \(extract\): .+ \[(override|probe|fallback)\]/);
});

test("running save.mjs as the entry point executes main (direct and linked paths)", () => {
  const env = {
    ...process.env,
    STATE_slot: "probe-slot",
    GITHUB_WORKSPACE: os.tmpdir(),
    "INPUT_SAVE-CACHE": "false",
  };
  const run = (script) =>
    cp.spawnSync(process.execPath, [script], { env, encoding: "utf8", timeout: 15000 });
  const direct = run(path.join(__dirname, "save.mjs"));
  assert.equal(direct.status, 0, direct.stderr);
  assert.ok(direct.stdout.includes("R2 Cache Save"), direct.stdout);
  const linkRoot = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-save-link-"));
  try {
    const linkDir = path.join(linkRoot, "linked");
    fs.symlinkSync(__dirname, linkDir, "junction");
    const linked = run(path.join(linkDir, "save.mjs"));
    assert.equal(linked.status, 0, linked.stderr);
    assert.ok(linked.stdout.includes("R2 Cache Save"), linked.stdout);
  } finally {
    fs.rmSync(linkRoot, { recursive: true, force: true });
  }
});

test("workspace-relative cache paths normalize slashes and reject escapes", () => {
  assert.equal(normalizeWorkspaceRelPath("desktop\\target/", "target"), "desktop/target");
  assert.equal(normalizeWorkspaceRelPath("", "target"), "target");
  assert.deepEqual(
    parseWorkspaceRelPaths("desktop/.nsh/rust, desktop/target, desktop/.nsh/rust", "desktop/target"),
    ["desktop/.nsh/rust"],
  );
  assert.throws(() => normalizeWorkspaceRelPath("../outside"), /stay inside workspace/);
  assert.throws(() => normalizeWorkspaceRelPath("C:\\Windows\\System32"), /workspace-relative/);
});

test("desktop target archive keeps debug/describe and NSH rust workspace while excluding non-test profiles", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-desktop-target-"));
  const dest = path.join(root, "restore");
  try {
    const fixture = [
      ["desktop/target/debug/nsh-app-windows-host.exe", "host-bin"],
      ["desktop/target/debug/nsh-app-windows-host.pdb", "host-pdb"],
      ["desktop/target/debug/incremental/obj.o", "inc-1"],
      ["desktop/target/describe/nsh-app-describe.exe", "desc-bin"],
      ["desktop/target/release/nsh-app.exe", "rel-bin"],
      ["desktop/target/runner/nsh-app.exe", "runner-bin"],
      ["desktop/target/web/app.wasm", "web-bin"],
      ["desktop/target/web-dev/app.wasm", "web-dev-bin"],
      ["desktop/target/.rustc_info.json", "{}"],
      ["desktop/.nsh/rust/Cargo.lock", "lock-data"],
    ];
    for (const [rel, content] of fixture) {
      const full = path.join(root, rel);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, content, "utf8");
    }
    const excludes = buildTargetExcludes("desktop/target");
    const { stream, done } = await createTarArchive(
      root,
      ["desktop/target", "desktop/.nsh/rust"],
      excludes,
      {},
    );
    const compressed = await collectStream(
      stream.pipe(zlib.createZstdCompress({ params: { [zlib.constants.ZSTD_c_compressionLevel]: 3 } })),
    );
    await done;
    const tarBytes = await collectStream(zlib.createZstdDecompress().end(compressed));
    await extractTarArchive(Readable.from([tarBytes]), dest, {});
    assert.deepEqual(listFiles(dest).sort(), [
      "desktop/.nsh/rust/Cargo.lock",
      "desktop/target/debug/nsh-app-windows-host.exe",
      "desktop/target/describe/nsh-app-describe.exe",
    ]);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("workspace manifest in desktop/target tracks and restores desktop/ext and NSH lock mtimes", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-desktop-manifest-"));
  try {
    const extFile = path.join(root, "desktop/ext/cairn-native/src/lib.rs");
    const nshJson = path.join(root, "desktop/nsh.json");
    const nshLock = path.join(root, "desktop/nsh.lock");
    for (const [file, content] of [
      [extFile, "pub fn hi() {}\n"],
      [nshJson, "{\"name\":\"Cairn\"}\n"],
      [nshLock, "lock\n"],
    ]) {
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, content, "utf8");
    }
    const buildStartMs = Date.now() - 60_000;
    const oldTime = new Date(buildStartMs - 10_000);
    for (const file of [extFile, nshJson, nshLock]) {
      fs.utimesSync(file, oldTime, oldTime);
    }
    writeWorkspaceManifest(root, {
      buildStartMs,
      savedAtMs: buildStartMs + 5_000,
      lockHash: "abc123",
      targetDir: "desktop/target",
    });
    assert.equal(fs.existsSync(path.join(root, "desktop/target/.cairn-src-manifest.json")), true);

    const freshNow = new Date();
    for (const file of [extFile, nshJson, nshLock]) {
      fs.utimesSync(file, freshNow, freshNow);
    }
    const restored = restoreWorkspaceMtimes(root, { targetDir: "desktop/target" });
    assert.equal(restored.skippedReason, "");
    assert.equal(restored.restored, 3);
    assert.equal(restored.modified, 0);
    assert.ok(fs.statSync(extFile).mtimeMs <= buildStartMs - 5_000);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("hasTargetWritesSince detects writes in Cargo build-dir layout and ignores lock/pdb/incremental files", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-target-writes-"));
  try {
    const targetDir = path.join(root, "desktop", "target");
    const artifact = path.join(targetDir, "debug", "build", "demo", "abc123", "out", "libdemo.rmeta");
    const lockFile = path.join(targetDir, "debug", ".cargo-build-lock");
    const pdbFile = path.join(targetDir, "debug", "demo.pdb");
    const incFile = path.join(targetDir, "debug", "incremental", "dep.o");
    for (const file of [artifact, lockFile, pdbFile, incFile]) {
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, "bytes", "utf8");
    }
    const buildStartMs = Date.now() - 10_000;
    const oldTime = new Date(buildStartMs - 5_000);
    for (const file of [artifact, lockFile, pdbFile, incFile]) {
      fs.utimesSync(file, oldTime, oldTime);
    }
    assert.equal(hasTargetWritesSince(targetDir, buildStartMs), false);

    const freshNow = new Date();
    for (const file of [lockFile, pdbFile, incFile]) {
      fs.utimesSync(file, freshNow, freshNow);
    }
    assert.equal(hasTargetWritesSince(targetDir, buildStartMs), false);

    fs.utimesSync(artifact, freshNow, freshNow);
    assert.equal(hasTargetWritesSince(targetDir, buildStartMs), true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});