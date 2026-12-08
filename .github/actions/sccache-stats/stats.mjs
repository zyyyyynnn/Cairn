import cp from "node:child_process";

const names = process.platform === "win32" ? ["sccache", "sccache.exe"] : ["sccache"];
for (const name of names) {
  const result = cp.spawnSync(name, ["--show-stats"], { stdio: "inherit" });
  if (!result.error && result.status === 0) break;
  if (result.error) {
    if (result.error.code !== "ENOENT") {
      console.log(`::warning::sccache stats unavailable: ${result.error.message}`);
      break;
    }
    continue;
  }
  console.log(`::warning::sccache --show-stats exited with ${result.status}`);
  break;
}
