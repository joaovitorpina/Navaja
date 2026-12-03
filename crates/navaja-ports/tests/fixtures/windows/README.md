# PEB version fixtures

One `peb-<build>.json` per Windows build tested (roadmap §3, "locale and version fixtures"). Each records the memory that `sys/windows/peb.rs` read from a 64-bit and a WOW64 (32-bit) `cmd.exe`: the PEB's `ProcessParameters`, the parameters' `Flags`, the `CommandLine` and `CurrentDirectory.DosPath` strings and their buffers, at the addresses they were read, with the values it got. The unit test `every_version_fixture_replays_through_the_peb_layout` runs the layout over each file on every Windows CI run, so a change to the offsets is checked against every build here.

Arguments after the program are redacted: each UTF-16 unit that isn't a space, tab, quote or backslash is `x`, in the recorded bytes and in `commandLine`, so lengths and the layout stay as read. The working directory is `%SystemRoot%\System32\drivers\etc`, which holds nothing of the machine's user.

- `peb-windows-2025.json`: the windows-2025 GitHub runner (image windows-2025-vs2026 20261123.321.1, Windows Server 2025 build 26100.33828), captured in CI on 2026-12-03.

## Adding a build (Windows 11, for example)

In a checkout with Git and the Rust toolchain on `PATH`, in PowerShell (elevated or not):

```powershell
$env:NAVAJA_PEB_FIXTURE = "$PWD\crates\navaja-ports\tests\fixtures\windows\peb-windows-11.json"
cargo test -p navaja-ports --lib -- --ignored --exact sys::windows::tests::capture_peb_fixture
```

Then commit the file; CI's gitleaks step (`scripts/check-fixture-secrets.sh`) scans it. It needs `C:\Windows\SysWOW64\cmd.exe`, which every desktop Windows has.
