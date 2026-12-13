# Visual Search

Circle-to-Search-style visual search for the desktop. Press a hotkey, the
screen freezes, select anything, and search it with the engine you choose:
Яндекс Картинки, Google Lens, Bing, SauceNAO or TinEye. You can also copy its
text with OCR or translate it.

- **Platforms:** Windows 10/11 and Linux (X11 and Wayland). Mobile clients are
  planned, and the core is built to accept them.
- **Privacy:**
  - no telemetry;
  - screenshots stay in memory;
  - the app has no backend of its own: images go only to the engine you pick.
- **License:** [Apache-2.0](LICENSE).

> Status: early development (stage 1: skeleton and local CI). See
> [docs/architecture.md](docs/architecture.md) and [docs/prior-art.md](docs/prior-art.md).

## Repository layout

| Path | What |
|---|---|
| `apps/desktop` | Tauri 2 app (Rust shell + Svelte 5 UI) |
| `crates/vs-core` | Platform-independent core: engine registry, geometry, image prep, handoff protocol, platform traits |
| `crates/vs-platform` | Desktop implementations of the traits (capture, OCR, session detection) |
| `shared/engines` | `engines.json`: how each search engine receives an image (data, not code) |
| `shared/handoff` | Self-submitting upload page, shared by every client |
| `shared/contracts` | **Generated** TypeScript types and JSON Schemas (`cargo xtask codegen`) |
| `scripts` | Local CI, hygiene and bootstrap scripts |
| `spikes` | Throw-away prototypes, outside the workspace and CI |

## Development

Requirements:
- Rust (stable);
- Node.js 22 or newer;
- PowerShell 7 (on Linux too);
- on Linux, the system packages printed by the bootstrap script.

```sh
pwsh scripts/bootstrap.ps1          # cargo-deny, npm deps, git hooks
npm run dev                         # run the app with hot reload
pwsh scripts/ci.ps1                 # full local CI
pwsh scripts/ci.ps1 -Quick          # what the pre-commit hook runs
pwsh scripts/ci.ps1 -Package        # + release bundles into dist/
cargo xtask codegen                 # regenerate shared/contracts after changing vs-core types
```

Git hooks (lefthook):
- `pre-commit` runs the quick CI;
- `pre-push` runs the full CI.

On Wayland without the GlobalShortcuts portal, bind a system shortcut to
`visual-search capture`.
