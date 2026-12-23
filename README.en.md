# Hi-DesktopPet

> A desktop companion application — Live2D / Spine / 3D / video / sprite-frame pet rendering, quick-launch dock, desktop widgets, and an AI chat & agent layer.

English | [简体中文](./README.md)

---

## What is this

Hi-DesktopPet is a desktop companion application for Windows. The pet itself can be swapped at runtime between **Live2D, Spine, 3D model, video, and sprite-frame** renderings, and comes with:

- **Quick-launch dock** — a strip of icons that launch your favourite apps in one click
- **Desktop widgets** — clock, weather, system stats, to-do list, pomodoro timer
- **Interactive feedback** — clicks, drags and double-clicks all trigger expressions and dialogue
- **Growth & collection** — per-pet levels, daily interactions, check-in streaks, achievements and a skin collection (v1.2)
- **AI chat & agent** — a lightweight chat mode, and a full agent mode that can actually get things done (v1.1+)
- **Extension system** — skins, dock packs, widgets, behaviours and AI personas are all user-authorable and shareable (v1.0+)

**Status (v1.0 feature-complete)**: M0–M7 core, E0–E4a (`.petpack` install / export, sandbox & permissions, declarative + scripted extensions, local dev-folder hot reload, skin & dock pack export, GitHub link install), A0–A5 (local AI chat, personas, L1 tools, **Agent mode** with 26 built-in tools and approval window, context budget + auto compaction, per-pet folders, host allow/block lists, extension AI tools / Skills / MCP, scheduled tasks and long-term memory, usage budget and a fully-offline local model), multiple AI connections (per-connection keys, selected per task / session / pet / global default), a pet growth system (per-pet levels / interactions / achievements / skin collection), Widget Broker P1/P2 (third-party widget contracts / `bridge.widget.*` / cross-widget calls / `ai.chat` / state-summary injection), optional auto memory extraction (off by default) and a Quick Dock settings page (horizontal mode / edge snap / hide-all) are complete. The user manual, extension SDK guide and licensing docs live in [`docs/`](./docs). Remote repository and GitHub Release are still pending.

## Highlights

| Capability | Notes | Status |
|---|---|---|
| Multi-format rendering | One `PetRenderer` interface over five rendering backends | ✅ Done |
| Transparent always-on-top window | Borderless, on top, optional mouse pass-through | ✅ Done |
| Bounding-box pass-through | Window shrinks to the character's pixel bounds so the rest of the desktop stays clickable | ✅ Done |
| Desktop widgets | Clock / system status (CPU / memory / GPU usage + power) / disk status (all drives) / weather (animated icon) / to-do / pomodoro / quick-launch dock, each in its own resizable window; official and third-party extensions can contribute more | ✅ Done |
| Feedback, settings & reliability | Layered toasts, settings, shortcut recording, autostart, file logs, crash-recovery marker | ✅ Done |
| Extension system | `.petpack` install / export (skins / dock packs), GitHub link install, `.petwidget` compatibility; declarative widgets / skins / dock packs and scripted widgets / behaviour scripts / cross-extension commands; sandboxed Worker + permission broker + audit log + dev-folder hot reload + scaffold & types package | ✅ E0–E4a |
| Local AI chat & agent | Streaming chat on pi-ai / pi-agent-core; Settings → AI with nine tabs (model & connection / personas & chat / agent / skills / context / scheduled tasks / memory / usage & budget / pet data); multiple AI connections (independent keys, priority task > session > pet > global default, lightweight connection); `persona.yaml` personas, chat avatar, two chat layouts; L1 tools and Agent mode with 26 built-in tools (files / commands / web / apps / pet / memory / widget capability contract), permission modes with mandatory confirmation for dangerous actions, approval window, context budget + auto compaction, host allow/block lists, per-pet folders; extension AI tools / Skills / MCP, scheduled tasks, long-term memory, usage budget and fully-offline local model; off by default | ✅ A0–A5 + multi-connection |
| Zero telemetry | Nothing is sent anywhere; AI features require explicit opt-in | ✅ Done |

## Tech stack

- **Shell**: Tauri 2 (Rust)
- **Frontend**: React 18 + TypeScript + Vite
- **Rendering**: PixiJS v6 (Live2D) / Spine runtime (user-supplied, see docs/07) / three.js (3D)
- **Storage**: SQLite (bundled — no external install)
- **AI**: [pi](https://pi.dev)'s `pi-ai` + `pi-agent-core` (pure TypeScript, MIT)

See [`docs/07-LICENSING-STRATEGY.md`](./docs/07-LICENSING-STRATEGY.md) for licensing and distribution rationale.

## Getting started

### Requirements

- Windows 10 1803+ / Windows 11 (needs the WebView2 runtime, preinstalled on Win10 1803+)
- Node.js 20+
- Rust 1.77+ (via `rustup`)
- Visual Studio Build Tools 2022 (with "Desktop development with C++" — required by Tauri on Windows)

### Development

```bash
git clone <repo-url>
cd DesktopPet
npm install
npm run fetch:cubism    # fetch the Live2D Cubism Core runtime (proprietary, not vendored)
npm run tauri:dev
```

> `runtimes/live2d-cubism-core/` holds Live2D's proprietary runtime (Redistributable
> Code under its EULA) and is not committed. A missing file breaks the whole build —
> including Spine-only builds — because Vite resolves that asset at build time.
> `prebuild` runs the fetch automatically; on failure it prints the manual download
> URL. Licensing: `docs/07-LICENSING-STRATEGY.md` §2.1.

### Build

```bash
npm run tauri:build
```

Artifacts land in `src-tauri/target/release/bundle/` (NSIS installer, MSI).

Portable build (zip with the exe, LICENSE, NOTICE and both READMEs):

```bash
npm run package:portable
```

Output goes to `src-tauri/target/release/bundle/portable/`.

### Logs

Runtime logs are written per local date to `logs/desktoppet-YYYY-MM-DD.log` in the data directory and kept for 7 days (Settings → About opens the data directory). Default level is `info`; override with the `DESKTOPPET_LOG` environment variable.

## Manuals and extension development

- **User Manual (English / Chinese)**: [`docs/manual/USER-MANUAL.en.md`](./docs/manual/USER-MANUAL.en.md) · [`docs/manual/USER-MANUAL.zh-CN.md`](./docs/manual/USER-MANUAL.zh-CN.md)
- **Extension Development Tutorial (English / Chinese)**: [`docs/manual/EXTENSION-TUTORIAL.en.md`](./docs/manual/EXTENSION-TUTORIAL.en.md) · [`docs/manual/EXTENSION-TUTORIAL.zh-CN.md`](./docs/manual/EXTENSION-TUTORIAL.zh-CN.md)
- **Manual index**: [`docs/manual/README.md`](./docs/manual/README.md)
- **Extension SDK & developer reference** (Chinese): [`docs/13-EXTENSION-SDK.md`](./docs/13-EXTENSION-SDK.md)
- **Condensed user guide** (Chinese): [`docs/14-USER-GUIDE.md`](./docs/14-USER-GUIDE.md)
- **Scaffold**: `npm run new:extension -- my-widget` (or `node packages/create-pet-extension/bin.js my-widget`) — templates `widget-script` / `behavior` / `widget-declarative`; load the folder via Settings → Extensions → Dev folder for hot reload
- **Types & schema**: `packages/pet-extension-types/`
- **Legacy `.petwidget`**: see `docs/examples/README.md`

## Project layout

```
DesktopPet/
├─ docs/              User manuals, extension SDK, licensing & import guides (public docs)
├─ src/               Frontend
│  ├─ core/           Renderers, skins, extension sandbox, AI, event bus
│  ├─ windows/        pet / dockform / library / chat / settings / widget hosts, etc.
│  ├─ widgets/        Widget modules
│  └─ store/          Zustand state
├─ packages/          Extension scaffold (create-pet-extension) and types package (pet-extension-types)
├─ src-tauri/         Rust backend
│  ├─ src/commands/   Tauri commands
│  ├─ src/store.rs    SQLite
│  └─ src/windows.rs  Window management
└─ assets/            Icons and runtime static assets
```

## Documentation

| Document | Contents |
|---|---|
| [04-EXTENSION-SYSTEM](./docs/04-EXTENSION-SYSTEM.md) | Extensions: package format, sandbox & permission model, extension API |
| [07-LICENSING-STRATEGY](./docs/07-LICENSING-STRATEGY.md) | Third-party runtime licensing & distribution (Live2D bundled / Spine user-supplied) |
| [11-WIDGET-PLATFORM](./docs/11-WIDGET-PLATFORM.md) | Desktop widget platform: standalone windows, permission grants, data protocol & widget contract |
| [12-RUNTIME-IMPORT-GUIDE](./docs/12-RUNTIME-IMPORT-GUIDE.md) | Renderer import guide (user-facing): downloading & importing the Spine runtime |
| [13-EXTENSION-SDK](./docs/13-EXTENSION-SDK.md) | Extension SDK field reference (manifest, script view tree, behaviour events, commands, bridge & permissions) |
| [14-USER-GUIDE](./docs/14-USER-GUIDE.md) | Condensed user guide (Chinese): install, pet / widgets / extensions / AI, backups, FAQ |
| [manual/](./docs/manual/README.md) | **Bilingual user manual & extension development tutorial** (Chinese + English) |

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](./CONTRIBUTING.md) first.

**About assets**: the app ships an original MIT-licensed default pet, "小星团" (Little Star Mochi), drawn procedurally — see `src-tauri/resources/builtin-pet/` and the generator `src-tauri/tools/gen_builtin_pet.py`. It appears on first launch and can be replaced anytime in Settings → Skins. This repository ships **no** third-party character assets. If you contribute a skin, you must declare the asset's source and licence in your PR — see the "Asset licensing" section of CONTRIBUTING.md.

## Privacy

- **Zero telemetry** — no usage data is collected, and crash reports are not uploaded unless you opt in.
- **AI features are opt-in** — API keys are encrypted with Windows DPAPI and stored in the local data directory (`secrets/`); never plaintext config, never logged, never handed to the frontend in plaintext. Conversations stay local.
- **Local models work** — point it at Ollama or another local endpoint for a fully offline setup.
- **Extension sandbox** — third-party extension code runs in a restricted environment; permissions are confirmed one by one.

## Licence

The project itself is released under the [MIT licence](./LICENSE).

Third-party dependencies keep their original licences — see [NOTICE](./NOTICE). Note that the Live2D Cubism Web SDK and the Spine Runtime have their own commercial terms; check those before shipping.

## Roadmap

| Version | Goal |
|---|---|
| v0.5 | Skin swapping + interaction + speech bubbles |
| v0.9 | All five render backends + dock + desktop widgets + extension system |
| **v1.0** | **Installable open-source release** (M0–M7 + E0–E4a + A0–A3) |
| v1.1 | Extension-contributed tools + Skills + MCP (A4) |
| v1.2 | Scheduled tasks + long-term memory & memory review (A5) + pet growth system |

## Acknowledgements

- [Tauri](https://tauri.app) — application shell
- [pi](https://pi.dev) — lightweight agent core
- [PixiJS](https://pixijs.com) / [three.js](https://threejs.org) — rendering
