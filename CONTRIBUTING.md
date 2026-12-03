# Contributing to Navaja

Navaja is pre-alpha: the plan in [roadmap.md](docs/roadmap.md) drives the work, one milestone at a time. This page says how to set up, what to check before a pull request, and how a pull request gets merged. The details live in the docs it links, so they stay in one place.

## Before you start

- **Pick an issue, or open one.** Most open issues come from the roadmap, and each names its milestone, its scope and when it is done. For anything not on the roadmap, open an issue first, so the change can be agreed before you write it.
- **Security issues** go through private reporting, never a public issue: see [SECURITY.md](SECURITY.md).
- **The design** is in [architecture.md](docs/architecture.md), and the decisions behind it are in [docs/adr/](docs/adr/).

## Set up

You need:
- **Rust** through rustup. Run `rustup toolchain install` at the repository root: it installs the toolchain [rust-toolchain.toml](rust-toolchain.toml) pins, with clippy and rustfmt.
- **Node.js 24 or later** (`engines` in [package.json](package.json)) and **pnpm**. `corepack enable pnpm` gives you the pnpm version `packageManager` pins.
- **Tauri's system dependencies** for your OS. The Setup section of [manual-qa.md](docs/manual-qa.md#setup) lists what to install on Windows 11, macOS 26, Ubuntu 24.04 and Fedora. On Windows, clone to a short path such as `C:\src\Navaja`: a long one can make MSVC's linker fail with LNK1104.

Then, at the repository root:

```sh
pnpm install --frozen-lockfile
pnpm dev                          # the app with the Vite dev server
```

Navaja runs as a single instance: quit any other Navaja first, an installed one included, or a dev build hands its arguments to it and exits.

**In a Linux cloud session** (Ubuntu 24.04, such as Claude Code on the web), `bash scripts/cloud-setup.sh` installs the packages and toolchains and makes the end-to-end build, and `bash scripts/cloud-e2e.sh` runs the end-to-end suite on a virtual screen, as CI's Linux job does.

## Check your change

[Roadmap §2](docs/roadmap.md#2-verification) has the **definition of done** and the **local commands**, the same checks CI runs. Run the ones your change touches. Some need tools that are not part of the toolchain: [cargo-nextest](https://nexte.st), [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) and [gitleaks](https://github.com/gitleaks/gitleaks).

- **Formatting:** `cargo fmt --all` for Rust, plus `rustfmt --edition 2024 tools/*/mod.rs`, which `cargo fmt` skips. `pnpm format` runs Prettier over the front end and the tools' views.
- **Every visible string** goes through `t()`, except tool output values built in Rust, which are English data ([roadmap §2](docs/roadmap.md#2-verification)).
- **A change a person can see** gets an end-to-end spec that ends on a screenshot of the done state. Look at the screenshot before calling the change done ("Checked by looking" in roadmap §2).
- **Generated files** come from their command, never from a hand edit, and are committed with the change:
  - `cargo xtask bindings`: the TypeScript bindings in `app/src/bindings/`;
  - `cargo xtask acl`: `app/src-tauri/acl.lock.json`, after a command or capability change. Review its diff;
  - `cargo xtask icons`: `app/src-tauri/icons/`, after a brand SVG in `assets/brand/` changes;
  - `Cargo.lock`: after a `Cargo.toml` change, build once and commit the lockfile. `cargo xtask` and CI's cargo-deny run with `--locked`, so a stale lockfile fails.
- **Docs:** update the docs your change makes wrong, as the definition of done asks.

### Adding a tool

[adding-a-tool.md](docs/adding-a-tool.md) walks through a new tool: its folder, its one registration line, its tests and what a tool PR may touch. `cargo xtask tool-gate origin/main` checks that last part on committed changes, and CI runs it on every PR.

### Spikes

A spike writes its PASS and FAIL criteria before it runs, and records its result in [spikes.md](docs/spikes.md), whose Rules section says the rest. A fallback that gets taken becomes an ADR in [docs/adr/](docs/adr/).

## Manual QA

Some checks need what no CI runner has: Windows 11 rather than Server, a Wayland session, a tray host, Klipper, a real elevated start, and a person watching the screen. [manual-qa.md](docs/manual-qa.md) is the checklist, with its steps and the table where results are recorded. A person runs it at each milestone's end.

If your change affects one of its checks, say in the PR which check, and on which OS it still needs a person. A change that needs a new check adds it to manual-qa.md.

## Pull requests

- **Title:** [Conventional Commits](https://www.conventionalcommits.org), such as `feat(uuid): add v7 option` or `fix: handle empty input`. The `conventional title` check (`pr-title.yml`) fails any other title. Merges are squashed, so the title becomes the commit's subject on main, and from M6 release-plz builds the changelog from those subjects.
- **One change per PR,** linked to its issue (`Closes #<n>`).
- **CI must be green** on all three OSes. The required checks are `checks`, `web`, `os (windows-2025)`, `os (ubuntu-24.04)`, `os (macos-26)` and `conventional title`, all from `ci.yml` except the last. The workflows table in [roadmap §2](docs/roadmap.md#2-verification) says what each job runs. Each `os` job uploads its end-to-end screenshots as the `e2e-screenshots-<runner>` artifact.
- **Recordings and screenshots** of manual checks go in the PR, not in the repository.

## Licence

Navaja is under the [MIT licence](LICENSE). What you contribute is published under it.
