// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::process::Command;

#[test]
fn only_the_workload_uses_remote_store_capacity() {
    let output = Command::new("pwsh")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("DOTNET_PROCESSOR_COUNT", "4")
        .env("FORGE_STORE_S3_BUCKET", "test-bucket")
        .env("FORGE_STORE_S3_READ_ONLY", "true")
        .env_remove("FORGE_JOBS")
        .env_remove("CARGO_BUILD_JOBS")
        .env_remove("FORGE_POWER")
        .args(["-NoProfile", "-Command", r#"
            $ErrorActionPreference = 'Stop'
            $bootstrap = & ./forge-process.ps1 -Bootstrap forge
            if (@($bootstrap.Environment.Keys) -like 'FORGE_STORE_S3_*') { throw 'Remote bootstrap' }
            $task = & ./forge-process.ps1 -Task CairnXtask
            if ($task.Environment.FORGE_STORE_S3_READ_ONLY -ne 'true') { throw 'Read policy lost' }
            if ([int]$task.Environment.FORGE_JOBS -le 4) { throw 'No room for blocking transfers' }
            $env:CARGO_BUILD_JOBS = '2'
            $limited = & ./forge-process.ps1 -Task CairnXtask
            if ($limited.Environment.FORGE_JOBS) { throw 'Replaced caller job limit' }
            Remove-Item Env:CARGO_BUILD_JOBS, Env:FORGE_STORE_S3_BUCKET
            $local = & ./forge-process.ps1 -Task CairnXtask
            if ($local.Environment.FORGE_JOBS) { throw 'Changed local scheduling' }
        "#])
        .output().expect("launch Forge process policy probe");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
