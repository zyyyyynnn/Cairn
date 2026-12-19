# CI cache bootstrap

Windows jobs restore caches with the checked-in `CairnXtask.exe` before Rust is available. The installer and hygiene gate verify the binary against the SHA-256 digest in [install-xtask.ps1](../../scripts/install-xtask.ps1).

Rebuild on Windows x64 MSVC after changing the cache implementation or its dependencies.

```powershell
cargo test --locked -p xtask --features cache --bin CairnXtask cache::
cargo build --locked --release -p xtask --features cache
Copy-Item target/release/CairnXtask.exe tools/xtask/CairnXtask.exe
(Get-FileHash tools/xtask/CairnXtask.exe -Algorithm SHA256).Hash.ToLowerInvariant()
```

Set `$sha256` in the installer to the printed digest. Run `& (./scripts/install-xtask.ps1) --help` and `cargo xtask check-hygiene`. Commit the binary and digest together.
