import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { Readable, Writable } from "node:stream";
import { pipeline } from "node:stream/promises";
import test from "node:test";
import zlib from "node:zlib";

import {
  createTarArchive,
  extractTarArchive,
  isArchiveProcessError,
  resolveTarExecutable,
  tarCandidates,
  uploadR2Archive,
} from "./common.mjs";

process.env.STATE_slot = "";

const { SOURCES_EXCLUDES, TARGET_EXCLUDES } = await import("./save.mjs");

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
  const crateDir = path.join(root, "registry/src/index.crates.io-test/sample-crate");
  const files = new Map([
    ["registry/src/index.crates.io-test/sample-crate/src/lib.rs", "pub fn lib() {}\n"],
    [`registry/src/index.crates.io-test/sample-crate/src/${EMOJI_RS}`, "pub fn emoji() {}\n"],
    [`registry/src/index.crates.io-test/sample-crate/.github/ISSUE_TEMPLATE/${EMOJI_MD}`, "template\n"],
    ["registry/src/index.crates.io-test/sample-crate/Cargo.toml", "[package]\nname = \"sample\"\n"],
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
    ["registry/src", "target"],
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

function assertRoundTrip(root, dest) {
  const crateRel = "registry/src/index.crates.io-test/sample-crate";
  assert.equal(
    fs.readFileSync(path.join(dest, crateRel, "src", EMOJI_RS), "utf8"),
    "pub fn emoji() {}\n",
  );
  assert.equal(fs.readFileSync(path.join(dest, crateRel, "src/lib.rs"), "utf8"), "pub fn lib() {}\n");
  assert.equal(fs.existsSync(path.join(dest, crateRel, "Cargo.toml")), true);
  assert.equal(fs.existsSync(path.join(dest, crateRel, ".github")), false, ".github must be excluded");
  assert.equal(fs.existsSync(path.join(dest, "target/debug/deps/libsample.rlib")), true);
  assert.equal(fs.existsSync(path.join(dest, "target/debug/deps/sample.pdb")), false, "pdb must be excluded");
  assert.equal(fs.existsSync(path.join(dest, "target/doc")), false, "doc must be excluded");
  assert.equal(fs.existsSync(path.join(dest, "target/debug/incremental")), false, "incremental must be excluded");
  assert.equal(
    fs.existsSync(path.join(dest, "target/x86_64-pc-windows-msvc/debug/incremental")),
    false,
    "nested incremental must be excluded",
  );
  assert.equal(fs.existsSync(path.join(dest, "target/.rustc_info.json")), false);
}

test("tar candidates prefer the System32 tar on Windows", { skip: process.platform !== "win32" }, () => {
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
    if (fs.existsSync(expected)) {
      assert.equal(tarCandidates("archive")[0], expected);
      assert.equal(tarCandidates("extract")[0], expected);
    }
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
});

test("resolved tar archives and restores non-ASCII names with sources and target excludes", async () => {
  const exe = await resolveTarExecutable("archive");
  assert.equal(fs.existsSync(exe) || exe === "tar", true, `resolved tar must exist: ${exe}`);
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-fixture-"));
  const dest = path.join(root, "restore");
  try {
    writeFixture(root);
    await roundTrip(root, dest, null);
    assertRoundTrip(root, dest);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test(
  "Git usr bin tar with UTF-8 env round-trips non-ASCII names",
  { skip: process.platform !== "win32" },
  async () => {
    const gitTar = path.join(
      process.env.ProgramFiles || "C:\\Program Files",
      "Git",
      "usr",
      "bin",
      "tar.exe",
    );
    if (!fs.existsSync(gitTar)) return;
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "cairn-r2-gnu-"));
    const dest = path.join(root, "restore");
    try {
      writeFixture(root);
      await roundTrip(root, dest, gitTar);
      assertRoundTrip(root, dest);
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