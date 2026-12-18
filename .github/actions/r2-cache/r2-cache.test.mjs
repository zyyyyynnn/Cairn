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

for (const key of ["GITHUB_ENV", "GITHUB_STATE", "GITHUB_STEP_SUMMARY"]) {
  delete process.env[key];
}

import {
  ArchiveProcessError,
  SOURCE_ARCHIVE_SHARDS,
  computeWorkspaceHashes,
  createTarArchive,
  extractR2Archive,
  extractTarArchive,
  isArchiveProcessError,
  normalizeWorkspaceRelPath,
  parseWorkspaceRelPaths,
  probeTarExecutable,
  resolveTarExecutable,
  sourceArchiveKeys,
  tarCandidates,
  uploadR2Archive,
} from "./common.mjs";
import { restoreWorkspaceMtimes, writeWorkspaceManifest } from "./manifest.mjs";
import { restoreSources } from "./restore.mjs";

const {
  SOURCES_EXCLUDES,
  TARGET_EXCLUDES,
  buildTargetExcludes,
  classifySaveFailure,
  hasTargetWritesSince,
  saveSources,
  saveTarget,
  sourceArchiveShards,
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

test("source shards archive metadata and crate trees into concurrent streams", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-source-shards-"));
  const dest = path.join(root, "restore");
  try {
    const cargoHome = path.join(root, "cargo-home");
    const files = [
      "registry/index/index.txt",
      "registry/cache/index.crates.io-test/sample.crate",
      "registry/src/index.crates.io-test/sample-crate/src/lib.rs",
      "registry/src/index.crates.io-test/sample-crate/.github/issue.md",
      "git/db/sample/HEAD",
      "git/checkouts/sample/rev1/src/lib.rs",
    ];
    for (const rel of files) {
      const full = path.join(cargoHome, rel);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, `${rel}\n`, "utf8");
    }

    const shards = sourceArchiveShards(cargoHome);
    assert.deepEqual(
      shards.map((shard) => shard.name),
      SOURCE_ARCHIVE_SHARDS,
    );
    const metaItems = shards[0].items;
    assert.equal(metaItems.includes("registry/index"), true);
    assert.equal(metaItems.includes("git/db"), true);
    assert.equal(metaItems.includes("git/checkouts"), true);
    const dataItems = shards.slice(1).flatMap((shard) => shard.items);
    assert.deepEqual(dataItems.sort(), [
      "registry/cache/index.crates.io-test/sample.crate",
      "registry/src/index.crates.io-test/sample-crate",
    ]);
    assert.equal(dataItems.length, 2);

    const emptyArchive = await createTarArchive(cargoHome, [], SOURCES_EXCLUDES, {});
    const emptyTarBytes = await collectStream(emptyArchive.stream);
    await emptyArchive.done;
    assert.notEqual(emptyTarBytes.length, 0);

    const archives = await Promise.all(
      shards.map(async ({ items }) => {
        const { stream, done } = await createTarArchive(cargoHome, items, SOURCES_EXCLUDES, {});
        const compressed = await collectStream(
          stream.pipe(zlib.createZstdCompress({ params: { [zlib.constants.ZSTD_c_compressionLevel]: 3 } })),
        );
        await done;
        return compressed;
      }),
    );
    const client = {
      async downloadToStream(key, _size, writable) {
        const index = Number(key.slice(-1));
        await pipeline(Readable.from([archives[index]]), writable);
      },
    };
    await Promise.all(
      shards.map((_shard, index) =>
        extractR2Archive(client, `shard-${index}`, archives[index].length, dest),
      ),
    );

    assert.equal(
      fs.readFileSync(path.join(dest, "registry/index/index.txt"), "utf8"),
      "registry/index/index.txt\n",
    );
    assert.equal(
      fs.readFileSync(path.join(dest, "registry/cache/index.crates.io-test/sample.crate"), "utf8"),
      "registry/cache/index.crates.io-test/sample.crate\n",
    );
    assert.equal(
      fs.readFileSync(
        path.join(dest, "registry/src/index.crates.io-test/sample-crate/src/lib.rs"),
        "utf8",
      ),
      "registry/src/index.crates.io-test/sample-crate/src/lib.rs\n",
    );
    assert.equal(
      fs.existsSync(
        path.join(dest, "registry/src/index.crates.io-test/sample-crate/.github/issue.md"),
      ),
      false,
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("source shard restore clears partial state and save replaces corrupt shards", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-source-heal-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const cargoHome = path.join(root, "cargo");
  const files = [
    "registry/index/index.txt",
    "registry/cache/index.crates.io-test/sample.crate",
    "registry/src/index.crates.io-test/sample-crate/src/lib.rs",
  ];
  for (const rel of files) {
    const full = path.join(cargoHome, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, `${rel}\n`, "utf8");
  }
  const objects = new Map();
  const client = {
    async headObject(key) {
      const object = objects.get(key);
      if (!object) return { exists: false, size: 0, meta: {} };
      return { exists: true, size: object.bytes.length, meta: { ...object.meta } };
    },
    async uploadFromStream(key, stream, { meta = {}, beforeCommit }) {
      const bytes = await collectStream(stream);
      await beforeCommit?.();
      objects.set(key, { bytes, meta: { ...meta } });
      return { bytes: bytes.length, parts: 1 };
    },
    async downloadToStream(key, _size, writable) {
      const object = objects.get(key);
      if (!object) throw new Error(`missing object ${key}`);
      await pipeline(Readable.from([object.bytes]), writable);
    },
  };
  const keys = {
    sourcesMain: sourceArchiveKeys("main"),
    sourcesPr: sourceArchiveKeys("pr"),
    sourcesWrite: sourceArchiveKeys("pr"),
  };

  assert.match(
    await saveSources(client, { keys, isPr: true, lockHash: "lock", sourcesHit: false, cargoHome }),
    /^uploaded /,
  );
  assert.equal(objects.size, 3);
  const restoredHome = path.join(root, "restored");
  const restored = await restoreSources(client, { keys, isPr: true, lockHash: "lock", cargoHome: restoredHome });
  assert.equal(restored.hit, true);
  assert.equal(restored.exact, true);
  assert.equal(
    fs.readFileSync(path.join(restoredHome, files[2]), "utf8"),
    `${files[2]}\n`,
  );

  objects.get(keys.sourcesWrite[1]).bytes = Buffer.from("corrupt zstd shard");
  const corruptHome = path.join(root, "corrupt-restore");
  const corrupt = await restoreSources(client, { keys, isPr: true, lockHash: "lock", cargoHome: corruptHome });
  assert.equal(corrupt.hit, false);
  assert.equal(corrupt.corrupt, true);
  assert.equal(fs.existsSync(path.join(corruptHome, "registry")), false);

  fs.rmSync(corruptHome, { recursive: true, force: true });
  fs.cpSync(cargoHome, corruptHome, { recursive: true });
  assert.match(
    await saveSources(client, {
      keys,
      isPr: true,
      lockHash: "lock",
      sourcesHit: false,
      cargoHome: corruptHome,
      forceUpload: true,
    }),
    /^uploaded /,
  );
  const healedHome = path.join(root, "healed-restore");
  const healed = await restoreSources(client, { keys, isPr: true, lockHash: "lock", cargoHome: healedHome });
  assert.equal(healed.hit, true);
  assert.equal(healed.exact, true);
  assert.equal(fs.readFileSync(path.join(healedHome, files[2]), "utf8"), `${files[2]}\n`);

  const mainKeys = { ...keys, sourcesWrite: sourceArchiveKeys("main") };
  assert.match(
    await saveSources(client, {
      keys: mainKeys,
      isPr: false,
      lockHash: "lock",
      sourcesHit: false,
      cargoHome,
    }),
    /^uploaded /,
  );
  objects.get(keys.sourcesWrite[0]).bytes = Buffer.from("corrupt pr meta shard");
  const fallbackHome = path.join(root, "fallback-restore");
  const fallback = await restoreSources(client, { keys, isPr: true, lockHash: "lock", cargoHome: fallbackHome });
  assert.equal(fallback.hit, true);
  assert.equal(fallback.exact, true);
  assert.equal(fallback.corrupt, true);
  assert.equal(fallback.tier, "main");
  assert.equal(
    fs.readFileSync(path.join(fallbackHome, files[2]), "utf8"),
    `${files[2]}\n`,
  );
  assert.match(
    await saveSources(client, {
      keys,
      isPr: true,
      lockHash: "lock",
      sourcesHit: true,
      cargoHome: fallbackHome,
      forceUpload: fallback.corrupt,
    }),
    /^uploaded /,
  );
  const repairedHome = path.join(root, "repaired-restore");
  const repaired = await restoreSources(client, { keys, isPr: true, lockHash: "lock", cargoHome: repairedHome });
  assert.equal(repaired.hit, true);
  assert.equal(repaired.tier, "pr");
  assert.equal(repaired.corrupt, false);
});

test("importing restore.mjs does not run main", () => {
  const restoreUrl = pathToFileURL(path.join(__dirname, "restore.mjs")).href;
  const result = cp.spawnSync(
    process.execPath,
    ["--input-type=module", "-e", `await import(${JSON.stringify(restoreUrl)});`],
    { env: process.env, encoding: "utf8", timeout: 15000 },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.includes("R2"), false, `unexpected restore output: ${result.stdout}`);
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

test("desktop fixture archives contain the dev host and its generated workspace, not standalone describe builds", async () => {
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
    ]);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("backend upgrades retire only incompatible target archives", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-backends-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const forge = path.join(root, "scripts/install-forge.ps1");
  const host = path.join(root, "crates/cairn-host/Cargo.toml");
  for (const file of [forge, host]) fs.mkdirSync(path.dirname(file), { recursive: true });
  const before = computeWorkspaceHashes(root);
  fs.writeFileSync(forge, "new backend");
  const compiler = computeWorkspaceHashes(root);
  assert.notEqual(before.configHashFor("target"), compiler.configHashFor("target"));
  assert.equal(before.configHashFor("desktop/target"), compiler.configHashFor("desktop/target"));
  fs.writeFileSync(host, "new NSH release");
  const runtime = computeWorkspaceHashes(root);
  assert.notEqual(compiler.configHashFor("desktop/target"), runtime.configHashFor("desktop/target"));
});

test("NSH module changes affect both desktop caches while fixture tuning affects only UI", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-profile-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const profile = path.join(root, ".github", "nsh-fixture-cargo.toml");
  const modules = path.join(root, "desktop", "nsh.lock");
  fs.mkdirSync(path.dirname(profile));
  fs.mkdirSync(path.dirname(modules));
  fs.writeFileSync(profile, "opt-level = 3");
  const before = computeWorkspaceHashes(root);
  fs.writeFileSync(profile, "opt-level = 0");
  const tuned = computeWorkspaceHashes(root);
  fs.writeFileSync(modules, "new local module");
  const updated = computeWorkspaceHashes(root);
  assert.notEqual(before.configHashFor("desktop/target"), tuned.configHashFor("desktop/target"));
  assert.notEqual(tuned.configHashFor("desktop/target"), updated.configHashFor("desktop/target"));
  assert.equal(before.configHashFor("target/bindings"), tuned.configHashFor("target/bindings"));
  assert.notEqual(tuned.configHashFor("target/bindings"), updated.configHashFor("target/bindings"));
  assert.equal(before.configHashFor("target"), updated.configHashFor("target"));
  assert.equal(before.configHashFor(undefined), before.configHashFor("target"));
  assert.equal(before.configHashFor("../outside"), null);
  assert.equal(before.configHashFor("C:\\Windows\\System32"), null);
});

function recordingClient() {
  const uploads = [];
  return {
    uploads,
    async uploadFromStream(key, stream, { beforeCommit }) {
      const bytes = await collectStream(stream);
      await beforeCommit();
      uploads.push(key);
      return { bytes: bytes.length, parts: 1 };
    },
  };
}

for (const [targetDir, generated, hostProfile] of [
  ["desktop/target", "desktop/.nsh/rust", "debug"],
  ["target/bindings", "desktop/.nsh/rust-describe", "describe"],
]) {
  test(`${targetDir} reuses NSH hosts across relinks and TSX edits but refreshes native inputs`, async (t) => {
    const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-fixture-relink-"));
    t.after(() => fs.rmSync(workspace, { recursive: true, force: true }));
    const buildStartMs = Date.now() - 60_000;
    const lock = path.join(workspace, generated, "Cargo.lock");
    fs.mkdirSync(path.dirname(lock), { recursive: true });
    fs.writeFileSync(lock, "original");
    const { workspaceSrcHash } = writeWorkspaceManifest(workspace, { targetDir, buildStartMs });
    const out = path.join(workspace, targetDir, hostProfile, "build", "host", "out");
    fs.mkdirSync(out, { recursive: true });
    fs.writeFileSync(path.join(out, "host.exe"), "relinked");
    fs.writeFileSync(path.join(workspace, "desktop/App.tsx"), "new view");
    const options = {
      keys: { writeTier: "pr", targetWrite: "fixture.tar.zst" }, workspace, targetDir, buildStartMs, restoredTier: "pr",
      extraTargetPaths: [generated],
      lockHash: "lock", restoredLockHash: "lock", configHash: "profile", restoredConfigHash: "profile",
      restoredWsHash: workspaceSrcHash,
    };
    const client = recordingClient();
    assert.equal(await saveTarget(client, options), "skip (unchanged)");
    assert.deepEqual(client.uploads, []);
    fs.writeFileSync(lock, "updated");
    await saveTarget(client, options);
    assert.deepEqual(client.uploads, ["fixture.tar.zst"]);
    fs.writeFileSync(lock, "original");
    fs.mkdirSync(path.join(workspace, "desktop/ext"), { recursive: true });
    fs.writeFileSync(path.join(workspace, "desktop/ext/lib.rs"), "fn changed() {}");
    await saveTarget(client, options);
    assert.equal(client.uploads.length, 2);
  });

  test(`${targetDir} tracks NSH host fingerprints without treating stamp refreshes as changes`, (t) => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-nsh-record-"));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const record = path.join(root, generated, ".built", "describe.json");
    const snapshot = () => writeWorkspaceManifest(root, { targetDir }).workspaceSrcHash;
    const unresolved = snapshot();
    fs.mkdirSync(path.dirname(record), { recursive: true });
    fs.writeFileSync(record, JSON.stringify({ fingerprint: "cold", hash: "h1", stamp: "cold" }));
    const resolved = snapshot();
    assert.notEqual(unresolved, resolved);
    fs.writeFileSync(record, JSON.stringify({ fingerprint: "cold", hash: "h1", stamp: "restored" }));
    assert.equal(snapshot(), resolved);
    fs.writeFileSync(record, JSON.stringify({ fingerprint: "rebuild", hash: "h1", stamp: "restored" }));
    const rebuilt = snapshot();
    assert.notEqual(rebuilt, resolved);
    fs.writeFileSync(record, JSON.stringify({ digest: "h2", stamp: "restored" }));
    assert.notEqual(snapshot(), rebuilt);
    fs.writeFileSync(record, "{broken manifest");
    const unreadable = snapshot();
    fs.writeFileSync(record, "{different broken manifest");
    assert.notEqual(snapshot(), unreadable);
  });

  test(`${targetDir} ships NSH hosts without their intermediate build trees`, async (t) => {
    const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-nsh-hosts-"));
    t.after(() => fs.rmSync(workspace, { recursive: true, force: true }));
    const host = `${targetDir}/${hostProfile}`;
    const keep = [`${host}/nsh-app-describe.exe`, `${generated}/.built/describe.json`];
    if (hostProfile === "describe") keep.push(`${targetDir}/debug/build/native/hash/out/check.rmeta`);
    else keep.push(`${host}/nsh-app-test.exe`, `${host}/nsh-app-windows-host.exe`);
    for (const file of [...keep, `${host}/build/nsh/hash/out/large.rlib`, `${host}/deps/large.rmeta`]) {
      const full = path.join(workspace, file);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, file);
    }
    const { stream, done } = await createTarArchive(workspace, [targetDir, generated], buildTargetExcludes(targetDir));
    const dest = path.join(workspace, "restored");
    await Promise.all([done, extractTarArchive(stream, dest)]);
    assert.deepEqual(listFiles(dest).sort(), keep.sort());
  });
}

test("a clean checkout reuses embedded UI bundles but an edit, addition or deletion invalidates them", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-embedded-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const buildStartMs = Date.now() - 60_000;
  const files = ["crates/cairn-host/build.rs", "desktop/Setup.tsx", "desktop/src/setup.tsx", "desktop/theme.json"];
  for (const rel of files) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), "original");
  }
  const saved = writeWorkspaceManifest(root, { buildStartMs, savedAtMs: Date.now() });
  const src = path.join(root, "desktop/src");
  const host = path.join(root, files[0]);
  fs.mkdirSync(path.join(root, "desktop/.nsh/rust"), { recursive: true });
  fs.writeFileSync(path.join(root, "desktop/.nsh/rust/Cargo.toml"), "generated");
  const restored = restoreWorkspaceMtimes(root);
  assert.equal(restored.workspaceSrcHash, saved.workspaceSrcHash);
  for (const rel of [...files, "desktop/src"]) {
    assert.ok(fs.statSync(path.join(root, rel)).mtimeMs < buildStartMs, rel);
  }
  writeWorkspaceManifest(root, { buildStartMs: buildStartMs + 30_000, savedAtMs: Date.now() });
  fs.utimesSync(src, new Date(), new Date());
  restoreWorkspaceMtimes(root);
  assert.ok(fs.statSync(src).mtimeMs < buildStartMs, "a later archive still contains the original bundle");
  for (const change of [
    () => fs.writeFileSync(path.join(src, "setup.tsx"), "modified"),
    () => fs.writeFileSync(path.join(src, "new.tsx"), "new"),
    () => fs.unlinkSync(path.join(src, "setup.tsx")),
  ]) {
    writeWorkspaceManifest(root, { buildStartMs, savedAtMs: Date.now() });
    change();
    restoreWorkspaceMtimes(root);
    assert.ok(fs.statSync(host).mtimeMs > buildStartMs);
  }
});

test("editing only desktop/App.tsx preserves cairn-host/build.rs and Setup.tsx mtimes for setup-only builds", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-entry-scope-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const buildStartMs = Date.now() - 60_000;
  const files = ["crates/cairn-host/build.rs", "desktop/App.tsx", "desktop/Setup.tsx", "desktop/src/shared.ts"];
  for (const rel of files) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), "original");
  }
  writeWorkspaceManifest(root, { buildStartMs, savedAtMs: Date.now() });
  fs.writeFileSync(path.join(root, "desktop/App.tsx"), "app-only edit");
  restoreWorkspaceMtimes(root);
  assert.ok(fs.statSync(path.join(root, "desktop/App.tsx")).mtimeMs > buildStartMs);
  for (const rel of ["crates/cairn-host/build.rs", "desktop/Setup.tsx", "desktop/src/shared.ts", "desktop/src"]) {
    assert.ok(fs.statSync(path.join(root, rel)).mtimeMs < buildStartMs, rel);
  }
});

test("only the desktop UI cache restores xtask inputs, including its build script icon", (t) => {
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-xtask-inputs-"));
  t.after(() => fs.rmSync(workspace, { recursive: true, force: true }));
  const ui = "desktop/target";
  const bindings = "target/bindings";
  const buildStartMs = Date.now() - 60_000;
  const inputs = ["xtask/src/desktop_runner.rs", "xtask/build.rs", "assets/icons/cairn.ico"];
  const snapshot = (targetDir) => writeWorkspaceManifest(workspace, { targetDir, buildStartMs }).workspaceSrcHash;
  const before = snapshot(bindings);
  for (const file of inputs) {
    const full = path.join(workspace, file);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, "original");
  }
  assert.equal(snapshot(bindings), before);
  const initial = snapshot(ui);
  assert.equal(restoreWorkspaceMtimes(workspace, { targetDir: ui }).restored, inputs.length);
  for (const file of inputs) assert.ok(fs.statSync(path.join(workspace, file)).mtimeMs < buildStartMs);
  fs.writeFileSync(path.join(workspace, inputs[0]), "changed runner");
  assert.notEqual(snapshot(ui), initial);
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

test("Cargo dep-info and Forge fingerprint scans keep the archive until a binary changes", async (t) => {
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-cargo-reuse-"));
  t.after(() => fs.rmSync(workspace, { recursive: true, force: true }));
  const profile = path.join(workspace, "target/release");
  fs.mkdirSync(path.join(profile, "build"), { recursive: true });
  const buildStartMs = Date.now() - 10_000;
  fs.writeFileSync(path.join(profile, "CairnSetup.d"), "dep-info");
  fs.writeFileSync(path.join(profile, ".forge-fp-scan"), "startup scan");
  fs.mkdirSync(path.join(workspace, "xtask"));
  fs.writeFileSync(path.join(workspace, "xtask/main.rs"), "fn main() {}");
  const client = recordingClient();
  const options = {
    keys: { writeTier: "pr", targetWrite: "release.tar.zst" }, workspace, targetDir: "target", buildStartMs, restoredTier: "pr",
    extraTargetPaths: [], lockHash: "lock", restoredLockHash: "lock", configHash: "profile",
    restoredConfigHash: "profile", restoredWsHash: "previous-workspace",
  };
  assert.equal(await saveTarget(client, options), "skip (unchanged)");
  assert.deepEqual(client.uploads, []);
  fs.writeFileSync(path.join(profile, "CairnSetup.exe"), "linked");
  await saveTarget(client, options);
  assert.deepEqual(client.uploads, ["release.tar.zst"]);
});

test("target archives exclude local xtask Forge trees while keeping Cargo outputs", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-forge-exclude-"));
  const dest = path.join(root, "restore");
  try {
    const files = new Map([
      ["target/debug/deps/keep.rlib", "keep"],
      ["target/forge/store/unit", "store"],
      ["target/forge/target/debug/xtask.exe", "xtask"],
    ]);
    for (const [rel, content] of files) {
      const full = path.join(root, rel);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, content, "utf8");
    }
    assert.ok(buildTargetExcludes("target").includes("target/forge"));
    assert.equal(
      buildTargetExcludes("target", [], { includeForgeTree: true }).includes("target/forge"),
      false,
    );
    const { stream, done } = await createTarArchive(root, ["target"], buildTargetExcludes("target"), {});
    const compressed = await collectStream(
      stream.pipe(zlib.createZstdCompress({ params: { [zlib.constants.ZSTD_c_compressionLevel]: 3 } })),
    );
    await done;
    const tarBytes = await collectStream(zlib.createZstdDecompress().end(compressed));
    await extractTarArchive(Readable.from([tarBytes]), dest, {});
    assert.deepEqual(listFiles(dest).sort(), ["target/debug/deps/keep.rlib"]);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("extra target paths share target archive excludes", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-extra-target-excludes-"));
  const dest = path.join(root, "restore");
  try {
    const files = new Map([
      ["desktop/target/debug/keep.dll", "dll"],
      ["desktop/target/release/drop.exe", "release"],
      ["desktop/target/describe/drop.exe", "describe"],
      ["target/debug/keep.rlib", "rlib"],
      ["target/debug/incremental/object.o", "incremental"],
      ["target/debug/forge/store/unit", "store"],
      ["target/debug/doc/index.html", "<html></html>"],
      ["target/debug/.rustc_info.json", "{}"],
      ["desktop/.nsh/rust/Cargo.lock", "lock"],
    ]);
    for (const [rel, content] of files) {
      const full = path.join(root, rel);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, content, "utf8");
    }
    const extraTargetPaths = ["target/debug", "desktop/.nsh/rust"];
    const excludes = buildTargetExcludes("desktop/target", extraTargetPaths);
    assert.ok(excludes.includes("target/debug/incremental"));
    assert.ok(excludes.includes("target/debug/forge"));
    assert.ok(excludes.includes("target/debug/doc"));
    assert.ok(excludes.includes("target/debug/.rustc_info.json"));
    const { stream, done } = await createTarArchive(
      root,
      ["desktop/target", ...extraTargetPaths],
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
      "desktop/target/debug/keep.dll",
      "target/debug/keep.rlib",
    ]);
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
    const docFingerprint = path.join(targetDir, "debug", "build", "demo", "doc123", "fingerprint");
    const docFiles = [
      path.join(docFingerprint, "doc-lib-demo"),
      path.join(docFingerprint, "doc-lib-demo.json"),
      path.join(docFingerprint, "invoked.timestamp"),
      path.join(targetDir, ".rustdoc_fingerprint.json"),
    ];
    for (const file of [artifact, lockFile, pdbFile, incFile, ...docFiles]) {
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, "bytes", "utf8");
    }
    const buildStartMs = Date.now() - 10_000;
    const oldTime = new Date(buildStartMs - 5_000);
    for (const file of [artifact, lockFile, pdbFile, incFile, ...docFiles]) {
      fs.utimesSync(file, oldTime, oldTime);
    }
    assert.equal(hasTargetWritesSince(targetDir, buildStartMs), false);

    const freshNow = new Date();
    for (const file of [lockFile, pdbFile, incFile, ...docFiles]) {
      fs.utimesSync(file, freshNow, freshNow);
    }
    assert.equal(hasTargetWritesSince(targetDir, buildStartMs), false);

    fs.utimesSync(artifact, freshNow, freshNow);
    assert.equal(hasTargetWritesSince(targetDir, buildStartMs), true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
