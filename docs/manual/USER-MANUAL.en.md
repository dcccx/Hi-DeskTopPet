# Hi-DesktopPet User Manual

- Applies to: Hi-DesktopPet v1.0 (application version 0.1.0)
- Audience: end users who install, configure, and use Hi-DesktopPet
- Maintained by: Development Assistant (开发小助手)
- Last updated: 2026-12-17

> This manual covers **setup and daily use**: installation, what each setting does, how to configure the AI assistant,
> where data lives, and how to troubleshoot common problems.
> For extension development, see [EXTENSION-TUTORIAL.en.md](./EXTENSION-TUTORIAL.en.md) (tutorial) and
> [13-EXTENSION-SDK.md](../13-EXTENSION-SDK.md) (API reference, Chinese).

**A note on UI language:** the interface strings of v1.0 are Simplified Chinese. `Settings → General (通用) → Interface Language (界面语言)`
offers English, but in v1.0 it only stores the preference and the UI still renders in Chinese. To make this manual usable with the
current UI, every setting name is written as **English (中文界面上显示的标签)**.

---

## Contents

1. [Installation and First Launch](#1-installation-and-first-launch)
2. [Five-Minute Basic Setup](#2-five-minute-basic-setup)
3. [Windows, Menus, and Settings Overview](#3-windows-menus-and-settings-overview)
4. [Settings Pages in Detail](#4-settings-pages-in-detail)
5. [Pet, Quick Dock, and Desktop Widgets](#5-pet-quick-dock-and-desktop-widgets)
6. [AI Assistant Configuration and Use](#6-ai-assistant-configuration-and-use)
7. [Installing and Managing Extensions](#7-installing-and-managing-extensions)
8. [Data, Backup, Migration, and Uninstall](#8-data-backup-migration-and-uninstall)
9. [Privacy and Security](#9-privacy-and-security)
10. [FAQ](#10-faq)
11. [Getting Help](#11-getting-help)

---

## 1. Installation and First Launch

### 1.1 Choose an installation method

| Method | File | Who it is for |
|---|---|---|
| **Installer (NSIS)** | `Hi-DesktopPet_<version>_x64-setup.exe` | Most users. Double-click to install; Start Menu and desktop shortcuts are created |
| **Installer (MSI)** | `Hi-DesktopPet_<version>_x64_en-US.msi` | Batch deployment / enterprise environments |
| **Portable** | `Hi-DesktopPet_<version>_portable.zip` | No installation. Unzip and run `Hi-DesktopPet.exe` (bundle includes LICENSE / NOTICE / README) |

**Requirements:** Windows 10 1803 or later / Windows 11, 64-bit. The UI uses WebView2, which is built into Windows 10 1803+;
if it is missing, the installer guides you to install it.

### 1.2 First launch

1. After launch, the pet appears at the bottom-right corner of the screen, and an icon appears in the system tray. On first launch the app ships an original default pet, "小星团" (Little Star Mochi) — it breathes, blinks, and responds to clicks, so no asset import is needed. To switch skins, see section 2 (Settings → Skins).
2. The app is **tray-resident**: closing a window such as Settings does not exit the application.
3. **To exit, right-click the tray icon → Exit (退出)**, or right-click the pet → Exit, or press the default hotkey `Ctrl+Alt+Q`.
4. Only one instance is allowed: launching again wakes the running instance instead of creating a second pet.

### 1.3 Finding hidden windows

- The tray right-click menu can show/hide the Pet, Quick Dock, Widget Library, Chat window, and Settings.
- Default hotkeys: `Ctrl+Alt+H` show/hide pet, `Ctrl+Alt+S` open Settings, `Ctrl+Alt+L` open Widget Library,
  `Ctrl+Alt+D` toggle Quick Dock (see section 4.10).
- If **Click-through (点击穿透)** is on, the pet ignores the mouse: press `Ctrl+Alt+C`, or turn it off from the tray or Settings → Pet.

---

## 2. Five-Minute Basic Setup

Run through these steps on first use:

| Step | Where | What to do |
|---|---|---|
| 1 | Right-click pet / tray → Settings → **Skins (皮肤)** | Keep the default skin, or click **Import Skin (导入皮肤)** to add your own (Live2D / Spine / 3D / video / sprite frames / static image) |
| 2 | Settings → **Pets (宠物)** | Adjust size and opacity; decide on click-through, speech bubbles, and random performance |
| 3 | Settings → **Widgets (小工具)** (or tray → Widget Library) | Add Clock, System, Disk, Weather, To-do, Pomodoro, etc. to the desktop |
| 4 | Settings → **Quick Dock (快捷通道)** | Add favorite apps / files / folders / URLs / built-in actions to the dock |
| 5 | Settings → **General (通用)** | Optionally enable **Launch at startup (开机自启)** / **Start minimized (启动时最小化)** |
| 6 | Settings → **Appearance (外观)** | Pick a theme (follow system or a built-in theme pack) |
| 7 | Settings → **Shortcuts (快捷键)** | Review or remap global hotkeys to avoid conflicts |
| 8 | (Optional) Settings → **AI** | Configure a model and API key to enable chat and Agent mode; the pet works fine without it |
| 9 | (Optional) Settings → **Extensions (扩展)** | Import `.petpack` extension packages; use **Dev Directory (开发目录)** when developing extensions |

---

## 3. Windows, Menus, and Settings Overview

### 3.1 Mouse operations on the pet

| Action | Effect |
|---|---|
| Left click | Triggers the skin's preset reaction (expression / action / line) and counts as a "head pat" in Growth |
| Left double-click | Opens or closes the Chat window and counts as "play time" in Growth |
| Left drag | Moves the pet; position is saved automatically and can snap to other windows |
| Right click | Opens the pet menu: skins, actions / expressions, Growth, widget & dock visibility, Settings, Exit, etc. |
| Hover | Some skins or extension behaviors respond (`hover` event) |

The pet window is clipped to the character's actual pixel bounds, so transparent areas do not block the desktop.
With click-through enabled, the mouse passes completely through the pet.

### 3.2 Right-click menu and tray menu

- **Pet right-click menu:** switch skins, actions, expressions, Growth submenu, show/hide widgets and dock, toggle click-through, Settings, Exit.
- **Tray menu:** show/hide Pet, Quick Dock, Widget Library, Chat window, Settings, Exit. Use it to recover any closed window.

### 3.3 Settings window navigation

The Settings window has a fixed left navigation bar with 11 pages, ordered by frequency of use:

| English | Chinese UI label | Purpose |
|---|---|---|
| Pets | **宠物** | Pet size, performance pacing, interaction switches, position |
| Growth | **养成** | Per-pet level, daily interactions, achievements, skin collection |
| AI | **AI** | Model connections, persona, Agent, skills, context, scheduled tasks, memory, usage, pet data |
| Widgets | **小工具** | Desktop widget instances and AI-callable switches |
| Quick Dock | **快捷通道** | Dock windows and icon entries |
| Skins | **皮肤** | Import / switch / remove skins and Spine runtime diagnostics |
| Extensions | **扩展** | `.petpack` install, export, dev directory, permission audit, debug logs |
| Appearance | **外观** | Theme packs and live preview |
| General | **通用** | Autostart, start minimized, language, data directory, reset |
| Shortcuts | **快捷键** | Record, enable/disable, and roll back global hotkeys |
| About | **关于** | Version, licenses, data directory, logs |

---

## 4. Settings Pages in Detail

### 4.1 Pets (宠物)

| Setting | Description |
|---|---|
| **Size (大小)** | Pet scale (about 0.4×–2.5×), applied immediately |
| **Opacity (不透明度)** | Overall pet opacity (about 0.3–1.0) |
| **Performance pacing (表演节奏)** | Preset pacing; toggle **Random actions & expressions (随机动作与表情)**, tune min/max random interval and expression probability, and how long a manually chosen action/expression is held |
| **Interaction (交互)** | **Click-through (点击穿透)** lets the mouse pass through the pet; **Bubble lines (气泡台词)** controls whether speech bubbles appear when the pet talks or reacts |
| **Position (位置)** | View / reset the pet position; you can also drag the pet directly on the desktop |

> With click-through on, you cannot right-click the pet. Turn it off from the tray menu, this page, or `Ctrl+Alt+C`.

### 4.2 Growth (养成)

Each pet (per skin id) has its own Growth profile stored locally; nothing is sent to the network:

- **Level & XP:** 10 levels (First Meeting → Destined). XP never decreases.
- **Daily interactions** (each has a daily cap; no XP after the cap):

  | Interaction | XP | Daily cap | How |
  |---|---|---|---|
  | Head pat | +2 | 20 | Single-click the pet, or the button here / Growth submenu |
  | Feed snack | +5 | 3 | Button here / Growth submenu |
  | Play | +4 | 3 | Double-click the pet, or the button here / Growth submenu |
  | Chat | +3 | 10 | Counted automatically when chatting with AI |
  | Complete task | +6 | 5 | Counted automatically when a scheduled task succeeds |

- **Daily check-in streak:** the first valid interaction each day grants +5 bonus XP; consecutive days accumulate and reset to 1 after a gap (longest streak is kept).
- **Achievements:** 14 achievements, permanently kept with unlock time.
- **Skin collection:** lists all imported skins and marks the one currently in use.

### 4.3 AI

See [Section 6](#6-ai-assistant-configuration-and-use) for full configuration. This page has 9 tabs:

Model & Connections / Persona & Chat / Agent Mode / Skills / Context / Scheduled Tasks / Memory / Usage & Budget / Pet Data.

### 4.4 Widgets (小工具)

- **Widget Library (小工具库)** button at the top: opens the Library window to add widgets to the desktop (items can also be dragged onto the desktop).
- **Added (已添加)** list: every widget instance on the desktop; locate, show/hide, or remove it; click to jump to its parameters.
- **Appearance (外观):** default widget opacity (existing instances keep their own setting if changed manually); max number of Quick Dock instances (up to 9).
- **AI-callable widgets (AI 可调用的小工具):**
  - Per widget type switch **Allow AI to call (允许 AI 调用)**. When off, the AI cannot see or call that widget type, but manual use is unaffected.
  - **Inject status summary to AI (向 AI 注入状态摘要)** (off by default): when enabled, each Agent turn includes a short status of exposed widgets
    (open to-do count, Pomodoro remaining time, system usage); networked widgets such as Weather are not injected.

### 4.5 Quick Dock (快捷通道)

- **Dock windows (通道坞窗口):** lists every dock instance on the desktop; show/hide, rename, remove, or create a new dock.
  Tray **Show Quick Dock** and the pet right-click item show/hide **all** docks at once (creates one if none exists).
- Each dock has a **Stick to pet (贴住宠物)** option. When not stuck, releasing a dragged dock within 20 px of a workspace edge snaps it to that edge.
- Right-click a dock to toggle **Horizontal mode (横向模式)**, turning it into a single-row horizontal capsule.
- **Add dock entry (添加通道条目):** types are App / File / Folder / URL / Built-in action. Enter a name and target and choose a group.
  All entries are listed by group and can be renamed inline, re-targeted, moved between groups, reordered, hidden/shown, or deleted.
- Groups can be renamed or deleted (deleting a non-default group merges its entries into **Default (默认)**). Changes sync to desktop docks immediately.
- Entries contributed by extensions start with `ext:` and appear in a separate group; they are removed automatically when the extension is disabled or uninstalled.
- In a dock: scroll with the wheel, `Shift + wheel` switches groups, drag to reorder, right-click an entry to copy path / link.

### 4.6 Skins (皮肤)

- **Import Skin (导入皮肤):** click the top-right button and choose a material directory. The app first shows a **scan preview**
  (type, entry, animation count, expression count, Spine version, directory) and imports only after you confirm:
  - only the **required files** of that skin are copied into the app skin directory (`pet_skin/<name>/` in portable mode, otherwise `<appdata>/pet_skin/<name>/`) preserving relative paths; the original directory can be moved or deleted afterwards;
  - Spine materials **newer than 3.8** prompt you in the confirmation dialog whether to downgrade to 3.8.99 (skeleton, 4.x atlas and textures scaled by `scale`): agree to downgrade and reuse the 3.8 runtime, or decline to import them as-is using the runtime matching their own major version (4.3+ cannot be downgraded and is imported as-is);
  - re-importing the same skin overwrites the copy and keeps the record id; an old same-name record that pointed elsewhere is rebound to the new copy preserving its id (pet data is kept).
- Supported types: Live2D (`.model3.json`), Spine (`.json` / `.skel` + `.atlas` + textures), 3D model, video, sprite frames, static image.
- List actions: **Set as Current (设为当前)** switches the pet; **Remove from list (从列表移除)** deletes the `pet_skin` copy as well (your original directory is untouched), otherwise the next refresh would auto-register it again;
  removing the current skin falls back to the first available skin.
- You can also drop a skin directory straight into `pet_skin/<name>/`; it is registered on startup or when opening the Skins page. Spine 4.x dropped there is registered as-is without silent downgrade (to downgrade, click Import Skin on it in the Skins page and agree — handled in place).
- **Spine runtime** (only needed for Spine materials):
  1. If the matching major runtime is missing during import, the preview warns which version is needed (e.g. "Spine 4.0.47 needs the 4.0.x runtime");
  2. Expand **Diagnostics · Spine Runtime (诊断信息 · Spine 运行时)** at the bottom of the page; explanatory text is collapsed by default — click **Import guide (导入指南)** to show the licensing note, three-step tutorial and version table;
  3. Click **Import Runtime (导入运行时)** and choose the directory containing the official `spine-canvas.min.js`
     (the root of the npm package `@esotericsoftware/spine-canvas`, or `spine-ts/build/` from the matching branch of the `spine-runtimes` repository);
  4. Once imported, the version appears as loaded; switch back to the skin. Runtimes 3.8 / 4.0 / 4.3 can coexist.
  - Note: `spine-player.js` from Spine Editor "Export → Web" is not supported. Live2D needs no extra runtime (bundled with the app).
  - Background and licensing: see [12-RUNTIME-IMPORT-GUIDE.md](../12-RUNTIME-IMPORT-GUIDE.md) (the old "Settings → Renderer" entry now lives at the bottom of this page).
- The bottom also shows compatibility scan results for legacy skin folders (read-only).
- Copyright: you are responsible for material licenses; commercial game assets should be used locally only and must not be redistributed with skin packs or the app.

### 4.7 Extensions (扩展)

User-level install and management is covered in [Section 7](#7-installing-and-managing-extensions). Page features:

- Top buttons: **Import .petpack (导入 .petpack)**, **Install from link (从链接安装)**, **Dev Directory (开发目录)**, **Export (导出)**.
- Search (name / id / description) and status filter (All / Enabled / Disabled).
- Card actions: enable/disable, export as `.petpack`, uninstall; extensions loaded from a dev directory also have **Reload (重载)** and **Remove dev dir (移除开发目录)**.
- **Disable all third-party extensions (一键禁用所有第三方扩展):** turns off every extension script while keeping installs and configuration; official built-in extensions carry the **Official (官方)** badge.
- **Extension debug log (扩展调试日志):** latest 20 `bridge.log` lines.
- **Permission audit log (权限审计日志):** every extension bridge call (time / extension / capability / decision / summary), refreshable and exportable as CSV.

### 4.8 Appearance (外观)

- **Theme (主题):** **Follow system (跟随系统)** (switches with Windows light/dark mode) or a built-in theme pack. Applies immediately to Settings and the pet window.
- A live preview and explanation sit below. Some skin packs may also affect UI styling without changing functionality.

### 4.9 General (通用)

| Setting | Description |
|---|---|
| **Launch at startup (开机自启)** | Starts after Windows login. Reflects the real system startup entry (if disabled in Task Manager it shows off) |
| **Start minimized (启动时最小化)** | Starts with only a tray icon and no pet; useful for background-only use |
| **Single instance only (只允许一个实例)** | Always on, preventing two instances from writing the same database |
| **Interface language (界面语言)** | 简体中文 / English; v1.0 stores the preference but UI copy remains Chinese |
| **Font size (字体大小)** | Three independent scales for **Settings window (设置窗口)**, **Chat (聊天框)** and **Widgets (小组件)** (85%–150%; widgets up to 130%). Only text grows, window size is unchanged; 100% is standard and drag changes apply immediately |
| **Data directory (数据目录)** | Shows the current data directory and an **Open (打开)** button |
| **Reset all defaults (恢复全部默认)** | Resets pet size/position, theme, opacity, switches, etc. **Does not** delete imported skins, dock entries, or widget instances |

### 4.10 Shortcuts (快捷键)

Default hotkeys (recordable on this page; press `Esc` to cancel recording):

| Action | Default |
|---|---|
| Toggle click-through | `Ctrl + Alt + C` |
| Show / hide pet | `Ctrl + Alt + H` |
| Open Settings | `Ctrl + Alt + S` |
| Open Widget Library | `Ctrl + Alt + L` |
| Toggle Quick Dock | `Ctrl + Alt + D` |
| Quit application | `Ctrl + Alt + Q` |

Rules and tips:

- A combination needs at least one modifier (Ctrl / Alt / Shift) plus a letter, digit, or F1–F12.
- Conflicts with another app action are rejected with the conflicting action named; combinations occupied by Windows or other apps roll back to the previous working combination with a red message.
- Turning **Enable (启用)** off unregisters the hotkey (returning the keys to the system) rather than swallowing the callback; turn it back on anytime.
- Each row can be reset to its default individually.

### 4.11 About (关于)

- Shows app name, version, platform, and build type (dev / release).
- License info (app MIT, third-party components, character material notes).
- **Data directory:** **Open (打开)** jumps to `%APPDATA%\com.desktoppet.app`.
- **Logs (日志):** written daily under `logs/`, kept 7 days, containing no chat content or keys; attach the relevant day's log when reporting issues.
- **Check for updates (检查更新):** not wired to an update source in v1.0; upgrade manually with a new installer.

---

## 5. Pet, Quick Dock, and Desktop Widgets

### 5.1 Pet interactions

- Drag: hold left button and drag; position is saved on release.
- Single / double click: triggers skin reactions; double-click also opens the Chat window (chat content requires enabling AI in Settings → AI).
- Right click: pet menu. If click-through is enabled, use the tray or Settings instead.
- Switch skins: pet right-click → Skins submenu, the tray skin menu, or Settings → Skins → **Set as Current (设为当前)**.

### 5.2 Quick Dock (坞)

- Each dock window shows one group of icons; you can create several docks for different groups, all sharing the same data.
- Add entries in Settings → Quick Dock or via **+** on a dock. Types: launch app, open file, open folder, open URL, built-in action (open Settings, switch skin, etc.).
- Docks can be positioned freely, snap to edges, switch to horizontal mode, and be shown/hidden as a whole (see 4.5).

### 5.3 Built-in widgets

Open via tray / pet right-click → **Widget Library (小工具库)**, or `Ctrl+Alt+L`. Drag an item to the desktop or click **+** to add it.

| Widget | Shows | Tips |
|---|---|---|
| **Clock (时钟)** | Local time | Toggle 24-hour and seconds in its parameters |
| **System (系统状态)** | CPU usage & power, memory, GPU usage & power, battery | Refreshes every 2 s; CPU power shows `—` when unavailable; GPU power is NVIDIA-only |
| **Disk (磁盘状态)** | Used / total / free and bar for every known disk or partition | Refreshes every 5 s; inaccessible drives are skipped |
| **Weather (天气)** | Animated icon (sunny / rain / snow / storm / fog / day-night), temperature, condition, humidity, wind | Click the city name to change city; refreshes every 10 min; needs network access to Open-Meteo (no key) |
| **To-do (待办)** | Simple checklist: Enter to add, check to complete, delete | Stored in the instance's config; each To-do widget is independent |
| **Pomodoro (番茄钟)** | Focus / break countdown, default 25 + 5 min | State saved per instance; switches mode and stops automatically at zero |

Widget windows are independent: draggable, freely resizable (with min/max bounds), right-click to lock position or open parameters.
The **×** button **removes the instance immediately** without a confirmation; re-add it from the Widget Library if needed.

> The Widget Library lists both host built-ins and extension-contributed items. When names collide, the extension item wins;
> when the extension is disabled or uninstalled, the built-in item reappears automatically.

---

## 6. AI Assistant Configuration and Use

The AI assistant is **off by default**; leaving it unconfigured does not affect the pet, skins, widgets, or dock.
All configuration is under **Settings → AI**, with 9 tabs:
Model & Connections / Persona & Chat / Agent Mode / Skills / Context / Scheduled Tasks / Memory / Usage & Budget / Pet Data.

### 6.1 First-time setup (3 steps)

1. Open **Settings → AI → Model & Connections (模型与连接)** and turn on **Enable local AI assistant (启用本地 AI 助手)**.
2. Select the default connection in the list (or create a new one), choose a provider, and enter the **model name**.
3. Paste the provider's **API Key**, click **Save (保存)** to store the key, then click **Test Connection (测试连接)** to verify.

> The model must support function calling / tool use for Agent mode to call tools. Test Connection sends one tiny request (up to 16 output tokens) and does not write to chat history.

### 6.2 Model & Connections

- **Supported providers:** DeepSeek, OpenAI, Anthropic, Moonshot (incl. China region), MiniMax (incl. China region), Z.ai, OpenRouter, Groq, Cerebras, xAI,
  Custom (OpenAI-compatible endpoint), or **Use local Ollama**.
- **Live model list:** the model dropdown merges pi-ai's built-in catalog with the provider's live `/models` endpoint. It refreshes automatically after you save an API key (cached for 12 hours, then refreshed again when you reopen the settings page), or click **Refresh list (刷新列表)** next to the model box at any time. Newly released models (e.g. DeepSeek V4.1) can be selected right away without waiting for an app update. If the live list fails (invalid key or endpoint without `/models`), the failure reason is shown and built-in models remain selectable. Custom endpoints and local Ollama still use a manually typed model name.
- **Multiple connections** (up to 12):
  - Each connection stores its own name, provider, model, endpoint, and API key. Cards show badges such as Global Default / Current Pet / Local Ollama / Key saved.
  - Actions: **Edit (编辑)**, **Set as Default (设为默认)**, **Duplicate (复制)**, **Delete (删除)** (at least 1 must remain). **New connection (新建连接)** creates a DeepSeek connection by default.
  - **Default connection for the current pet:** bind a connection to a specific pet, or choose **Follow global default connection (跟随全局默认连接)**.
  - **Resolution priority** (high → low): connection specified on a scheduled task > temporary switch in the current chat session > pet-bound connection > global default connection. If a connection is deleted or unavailable, it falls back to the next level.
- **API key security:** stored only as Windows DPAPI ciphertext locally under `secrets/`, never shown again, never written to config files or logs; each connection has its own key.
  Keys saved by older versions per provider are inherited automatically.
- **Custom endpoint:** choose **Custom (OpenAI-compatible) (自定义（OpenAI 兼容）)**, fill in Base URL (e.g. `https://api.example.com/v1`) and the model name. Plain `http` is allowed only for `127.0.0.1` / `localhost`.
- **Fully offline:** enabling **Use local Ollama (使用本地 Ollama)** or pointing the endpoint at loopback puts that connection into fully offline mode (see 6.11).

### 6.3 Persona & Chat

- **Persona (人格):** built-in "Caring Assistant (贴心小助手)" and "Whale Girl (鲸鱼娘)"; use **Edit… (编辑…)** to modify the current persona or **New… (新建…)** to create a custom one
  (`persona.yaml` defines personality, line pools, and performance cues). A persona ID may use Chinese / lowercase letters / digits / `-` / `_` (it doubles as the file name); the displayed name comes from `name` in the YAML. Each pet keeps its own persona, and switching skins automatically switches to that pet's persona and latest conversation; changes take effect next turn.
- **Chat avatar (聊天头像):** defaults to the current skin thumbnail; **Choose image… (选择图片…)** sets a custom avatar (≤ 5 MB); one click restores the skin thumbnail. Saved per pet in its folder.
- **Chat window style (聊天窗形态):**
  - **Side panel (侧边面板)** (about 400×600);
  - **Above-pet bubble (宠物头顶气泡)** (about 340 wide, auto height, pops next to the pet, draggable by its header).

### 6.4 Using the Chat window

- Double-click the pet to open/close the Chat window. The header has **Chat | Agent (聊天 | Agent)** tabs.
- Switching to Agent for the first time requires confirming the authorization scope.
- Press Enter to send; replies stream in; **Stop (停止)** interrupts generation.
- **History (历史对话):** create, switch, and delete sessions (stored per pet).
- With 2+ connections, a **Chat connection (对话连接)** dropdown appears in the header; switches apply only to the current session temporarily and revert on session change or reopen.
- The footer shows context usage (`context about X / Y tokens`), with a note when older history has been compressed; the header has **Compress context (压缩上下文)**.
- **Chat mode (L1 tools):** lightweight actions such as time, making the pet say a line, performing an action/expression, or viewing skins/actions/dock; write actions ask for confirmation.
- **Agent mode:** lets the AI call file, command, web, widget, and other tools to finish multi-step tasks (see 6.5).

### 6.5 Agent Mode

**Permission modes** (Settings → AI → Agent Mode):

| Mode | Behavior |
|---|---|
| **Ask every time (每次操作都确认, default)** | Read/write, command, and network operations prompt one by one |
| **Auto-allow reads (只读自动放行)** | Read-only operations pass automatically; write operations still prompt |
| **Full auto (完全自动, dangerous)** | Nothing prompts except dangerous operations; enabling requires a second confirmation with a red warning |

- **Dangerous operations always require a separate confirmation** (even in Full auto): recursive delete / format commands, writes to system directories, destructive git operations, etc., without a "Allow for this session" option.
- **Approval window:** title "AI 请求确认" + "Agent 模式" badge, listing the operation, summary, and risk level. Medium risk offers Allow for this session / Allow once / Deny; high risk offers only Allow once / Deny. No response for 60 s denies automatically. "Allow for this session" expires on restart.
- **Working directory and pet folder:**
  - Default root: `Documents\DesktopPetWorkspace`, one folder per pet `pets\<pet id>\`, where `workspace/` is the Agent's default working directory.
  - File tools (read / write / edit / list / search) are confined to the current pet's folder `pets\<pet id>\`: normal relative paths resolve under `workspace/`, and `..` may climb back to the pet folder root (e.g. `../skills/<skill-name>/SKILL.md`); absolute paths or escaping the pet folder are rejected.
  - The command tool `run_command` still has its working directory restricted to `workspace/`.
- **Network access:**
  - Default **allowlist mode**: only HTTPS hosts in the allowlist can be reached by `http_fetch` and `render_page`; edit with "input + add", delete item by item.
  - **Allow any host (global networking) (允许访问任意主机（全局联网）)** can be enabled (second confirmation + red warning); it switches to blocklist mode: blocklisted hosts are always denied, all others allowed (up to 32 blocklist entries).
  - `http_fetch` fetches static pages / raw API responses (does not follow redirects); `render_page` renders JS-heavy pages with the local Edge / Chrome headless browser and extracts the main text, with `waitMs` (default 4000 ms, max 15000 ms); if no browser is found it falls back to static fetching and notes the content may be incomplete.
  - HTTPS on port 443 only.
- **Max steps per turn** (default 24, range 4–64): how many tool calls the Agent may make in one turn.
- **Local memory:** switch **Enable local memory (启用本地记忆)**; allows `memory_write` / `memory_search`; when off these tools are denied.
- **MCP servers:** add external MCP servers on the Agent Mode page (id, display name, launch command, arguments, env vars); **Test (测试)** discovers tools; enable/disable or delete.
- **Tool steps:** Agent tool calls appear as cards under the reply (done / denied / timed out / failed).
- **Extension-provided AI capabilities:** extensions can contribute AI tools, skill packs, personas, and Widget Capability Contracts; permissions follow the rules above.

### 6.6 Skills

Manage the Agent's skills per pet under **Settings → AI → Skills (技能)**:

- The **Managed pet (管理对象（宠物）)** dropdown chooses the pet to manage (current pet pinned first). **Switching here does not change the desktop skin.**
- **Agent default skills (Agent 默认技能):** 4 built-ins (Daily Briefing / System Check / Notes & To-do / Code Assistant), enabled for every pet by default; can be turned off/on per pet.
- **Pet-specific skills (宠物专属技能)** in `pets\<pet id>\skills/`: belong to that pet, enabled by default; view, disable, enable, or delete.
  - The Agent can also use `write_file` during a conversation to write `../skills/<skill-name>/SKILL.md` and add a skill for itself.
    Names start with a lowercase letter and contain only lowercase letters, digits, and `-` (2–40 chars). Written skills default to enabled for that pet and appear next turn.
- **Other skills** (global skill pool, extension-contributed, imported): **not installed / off by default**. Pick the pet in the dropdown and click **Install (安装)** to enable for that pet; then toggle on/off.
- **Import skills:**
  - **Import .md (导入 .md):** choose `SKILL.md` or `<skill-name>.md`;
  - **Import skill folder (导入技能目录):** choose a folder containing `SKILL.md`;
  - Imported skills go into the global pool `<pet data root>/skills/`, off by default for all pets; duplicate names are rejected.
- Click the eye icon to view a skill's content. Changes take effect next turn. Skills not installed or disabled are not listed in the Agent's skill catalog and cannot be loaded by `load_skill`.
- Name precedence: pet-specific folder > global pool > extension-contributed > built-in skills.

### 6.7 Context

- **Context budget:** `0` means automatic from the model window (available budget = model context window − 4096 reserved output tokens); or enter a custom token count.
- **Keep recent turns when compressing** (default 6): when estimated tokens exceed 75% of available budget, older turns are summarized and stored in the pet's `data.db` for reuse
  next turn; if summarization fails it degrades to dropping older turns.
- The chat footer shows usage; the header can **Compress context (压缩上下文)** manually.

### 6.8 Scheduled Tasks

Use **Settings → AI → Scheduled Tasks (定时任务)** to let the pet run instructions on a schedule:

- **New task:** enter a task name and **What to do (要做什么)** (instructions for the AI), then pick a trigger:
  - **Cron (定时（cron）):** 5-field local time `minute hour day month weekday`, e.g. `0 9 * * 1-5` weekdays at 09:00, `*/30 * * * *` every 30 minutes;
  - **Interval (间隔（秒）):** every N seconds (60 s – 30 days);
  - **Event (事件触发):** built-in `startup` (~8 s after launch) and `daily` (local date change), or a custom event name
    (e.g. widget events `widget:pomodoro:finished`, `widget:todo:completed`, or extension events `widget:<ext id>:<contribution id>:<event>`);
  - **Manual only (仅手动):** runs only when you click **Run now (立即运行)** in the list.
- **Execution connection (执行连接):** optionally pin the AI connection for this task; otherwise follow the pet-bound / global default connection.
- **Silent mode (静默模式):** when on, no pet bubble on completion; the result appears only in the tray tooltip (plus a system notification). When off, the pet reports in persona via a bubble.
- **Restrictions:** unattended scheduled runs use read-only tools only (time, system status, read-only files, memory search, etc.); writing files, running commands, networking, and extension tools are denied.
  To do those, ask the Agent manually in chat (or explicitly opt in to extension events via the Event trigger). Tasks do not read or write chat history.
- Tasks are saved per current pet; the list keeps the last 30 run records (success / failed / skipped).
- A background scheduler checks about every 10 s; a task missed while the app was closed runs once on next launch.

### 6.9 Memory

View and maintain the Agent's long-term memory under **Settings → AI → Memory (记忆)**:

- Memory is written by the Agent via `memory_write` or added manually here; scopes are Global / Workspace / Session.
- At the start of each turn, relevant memories are retrieved from your question and injected into the system prompt (if the memory master switch is off, no retrieval or injection happens).
- Filter by scope, search by keyword, edit inline, delete (with confirmation), or clear (current filter or all).
- **Auto-extract memory (自动抽取记忆)** (off by default): every 4 successful replies, a lightweight model extracts durable facts / preferences from recent chat and writes them to the current pet's "Workspace" memory.
  Respects the daily budget, fails silently, and consumes extra tokens; enable only if you want it.
- Memory lives in the current pet's `data.db`; switching skins switches the memory store.

### 6.10 Usage, Budget, and Lightweight Model

Under **Settings → AI → Usage & Budget (用量与预算)**:

- **Usage stats:** requests, input/output tokens, and estimated cost for Today / This month / Last 7 days / By model (converted at model prices; local models are 0).
  **Recent requests (per-request details)** shows time, model, tokens, and cost (last 500 kept locally; latest 30 shown).
- **Daily token budget:** sums today's input + output tokens; `0` means unlimited. When exceeded, **Action after exceeding budget (超出预算后的动作)** applies:
  - Warn only: requests proceed;
  - Downgrade to lightweight model: chat requests use the lightweight task model (falls back to the main model if unset);
  - Stop requests and automatic tasks: chat requests are rejected and scheduled tasks are skipped with a recorded reason.
- **Lightweight task model (轻量任务模型):** choose which connection to use and enter the model name on that connection; leave the model empty to reuse the main model. Scheduled tasks and auto-extraction use it by default.

### 6.11 Local Models and Fully Offline Mode

- Enabling **Use local Ollama (使用本地 Ollama)** (default endpoint `http://127.0.0.1:11434/v1`) or pointing a custom endpoint at loopback enters **fully offline (完全离线)** mode;
  the settings page shows a green "完全离线" badge.
- In offline mode, model requests go only to this machine and nothing is sent to the internet; networked tools (web fetch/render, Weather, extension HTTP tools, MCP tools, networked widget actions) are disabled/denied.
- Local models need no API key. Pull a model in Ollama first and enter the local model name (e.g. `qwen2.5:7b`, `llama3.1:8b`).
- Offline status is decided per **connection actually used**: with multiple connections, requests through a local Ollama or loopback connection are fully offline.

### 6.12 Pet Data (One Folder per Pet)

- Default data root is `Documents\DesktopPetWorkspace`; change it under **Settings → AI → Pet Data (宠物数据)**.
- Layout:

```
<pet data root>/
└─ pets/<current skin id>/
   ├─ pet.json          pet profile and skill toggles
   ├─ persona.yaml      this pet's persona
   ├─ skills/           pet-specific skills
   ├─ workspace/        default Agent working directory
   ├─ data.db           this pet's sessions and memories
   └─ avatar.*          custom chat avatar (optional)
```

- Switching skins = switching pets: sessions, persona, working directory, skills, memory, Growth profile, and avatar all switch together; switching back restores them.
- On first upgrade from an older version, old sessions / memories / working directory files are migrated into the current pet's folder automatically.
- To back up or migrate one pet: exit the app and copy or delete the corresponding `pets/<skin id>/` folder.

### 6.13 Widgets and AI

- Built-in widgets (To-do, Pomodoro, Weather, System, Disk, Clock) implement the **Widget Capability Contract**: the AI reads and writes the same data you see in the widget.
- Supported reads / writes / actions: To-do (read, add, toggle, delete, clear done, clear all); Pomodoro (read, start, stop, switch focus/break, adjust duration);
  Weather (read current weather, switch city); System / Disk / Clock (read-only). Permission and offline rules follow 6.5 and 4.4. "Clear To-do" is a dangerous action requiring a separate confirmation every time.
- The switches live under **Settings → Widgets → AI-callable widgets (AI 可调用的小工具)**. Third-party extension widgets are **not** exposed to AI by default; the extension must declare `aiExposed: true`
  in its Widget Capability Contract, and you can still turn it off in Settings.
- Widget events can trigger scheduled tasks: `widget:pomodoro:finished`, `widget:todo:completed`, etc.

---

## 7. Installing and Managing Extensions

An extension is a `.petpack` file (a zip with `ext.json` at the root or inside a single top-level folder). It can contribute skins, dock packs, widgets,
interaction behaviors, AI tools / skills / personas. For authoring, see [EXTENSION-TUTORIAL.en.md](./EXTENSION-TUTORIAL.en.md).

### 7.1 Install

1. Go to **Settings → Extensions → Import .petpack (导入 .petpack)** and pick a file.
2. A preview shows name, id, version, size, included content, and the **permission list**:
   - Extensions requesting high-risk permissions (e.g. `shell:exec`) require ticking **I understand the risks and trust this extension (我已了解风险并信任这个扩展)**;
   - Medium/high-risk permissions prompt again on first use.
3. Click **Install (安装)** or **Overwrite install (覆盖安装)**. Afterwards you can enable / disable / uninstall / export from the card.
4. **Install from link (从链接安装):** paste a direct `.petpack` URL from a GitHub Release asset or Issue attachment; it is downloaded and previewed before confirmation.
   Only HTTPS URLs on `github.com` and `*.githubusercontent.com` are allowed (max 6 redirects, 100 MB). For other sources, download the file and import it locally.

### 7.2 Permissions and Security

- Host-enforced permission whitelist: `pet:read` (read pet state), `pet:act` (control pet), `widget:read-config` / `widget:write-config` (widget config),
  `http:fetch` (declared hosts only), `fs:read:appdata` / `fs:write:appdata` (extension data), `shell:exec` (run commands; high risk),
  `notify` (toast notification), `clipboard:read` / `clipboard:write`, plus newer `widget:emit` / `widget:call` / `ai:chat`.
- `http:fetch` must be declared together with `runtime.network.allowedHosts`; only listed hosts can be reached. `shell:exec` **requires separate confirmation on every call**.
- All extension scripts run in a sandboxed Worker (no DOM, no `fetch` / `XHR` / `WebSocket`, no local storage). Capability calls are adjudicated by the host against the manifest and recorded in the **permission audit log**, exportable as CSV.
- **Disable all third-party extensions (一键禁用所有第三方扩展)** at the top of the page immediately disables all extension scripts while preserving installs and configuration; reversible at any time.
- Official built-in extensions (badge **Official / 官方**: System Monitor, Common Dock, Weather Service, To-do Service, Focus Timer, etc.) can be toggled but not uninstalled.

### 7.3 Export

- The export button on a card repackages an installed extension into `.petpack`.
- The header **Export (导出)** button:
  - **Current skin (当前皮肤):** packages the current skin materials as a skin extension pack (with the thumbnail as icon); if the skin came from an extension, export that extension instead.
  - **Dock pack (通道包):** exports your own dock entries by group (all user entries or one group). Only your own entries are exported, not extension-contributed entries;
    folder entries become file entries, and app launch arguments are not preserved.

---

## 8. Data, Backup, Migration, and Uninstall

### 8.1 Where data lives

| Location | Path | Contents |
|---|---|---|
| App data directory (Settings → About → Data directory → Open) | `%APPDATA%\com.desktoppet.app\` | `data.db` (config), `extensions/` (installed extensions), `thumbnails/`, `logs/`, `secrets/` (encrypted keys), `downloads/` (temporary link-install packs), legacy `skins/` |
| Pet data root (Settings → AI → Pet Data) | `Documents\DesktopPetWorkspace\` | `pets\<skin id>\` (persona, skills, workspace, sessions & memory `data.db`, avatar), global skill pool `skills\` |
| Skin materials | Copied on import to `<appdata>/pet_skin/<name>/` (portable mode: `<app>/pet_skin/<name>/`) | Imported copy (original can be deleted); Spine > 3.8 asks whether to downgrade to 3.8.99 |

### 8.2 Backup

1. Tray right-click → **Exit (退出)** to quit completely;
2. Copy `%APPDATA%\com.desktoppet.app\` (at least `data.db`, `extensions/`, `secrets/`);
3. Copy `Documents\DesktopPetWorkspace\pets\` (and `skills\` if you have global skills);
4. Skin materials are copied into `<appdata>/pet_skin/` at import (portable mode: `<app>/pet_skin/`) and are backed up with the app data directory; the original source directories are no longer needed.

### 8.3 Migrating to a new PC

- Copy the two directories above to the same locations on the new PC (paths differ if the username differs; you can set the pet data directory in Settings);
- **API keys are encrypted with Windows DPAPI bound to the current Windows user** and cannot be decrypted on another PC or account; re-enter and save them under Settings → AI;
- Extension and skin records migrate with `data.db`; if a material path is stale, re-import it.

### 8.4 Logs

- Logs live in the data directory at `logs\desktoppet-YYYY-MM-DD.log`, kept for 7 days; no chat content or keys.
- Set the environment variable `DESKTOPPET_LOG` (default `info`, e.g. `debug`) before launch to change verbosity.

### 8.5 Uninstall

1. Tray right-click → **Exit**;
2. Uninstall Hi-DesktopPet via Windows Settings → Apps (installer builds), or delete the extracted folder (portable);
3. To remove all data, delete `%APPDATA%\com.desktoppet.app\` and `Documents\DesktopPetWorkspace\` manually (otherwise settings, extensions, sessions, and memories remain).

---

## 9. Privacy and Security

- **Zero telemetry:** no usage data is collected and no crash reports are uploaded; only the model provider you explicitly configure receives chat content.
- **API keys:** stored as DPAPI ciphertext in local `secrets/`; never plaintext on disk, never shown in the UI again, never logged.
- **Extensions:** scripts run only in a sandboxed Worker; capability calls are adjudicated by Rust against the manifest; medium/high-risk permissions ask on first use, `shell:exec` asks every time; full audit is exportable.
- **Agent:** file and command tools are confined to the current pet folder; dangerous operations are force-confirmed even in Full auto; `http_fetch` / `render_page` follow the allow/blocklist;
  `render_page` uses a headless browser with an isolated temporary profile that does not read your everyday browser logins, but loads subresources and follows in-page redirects like a normal browser.
- **Scheduled tasks:** unattended runs are read-only; no file writes, no commands, no networking.
- **Local models / fully offline:** model requests stay on this machine and all networked tools are disabled — suitable for privacy-sensitive use.

---

## 10. FAQ

**Q1. Double-clicking the pet does nothing / no Chat window?**
Enable **Enable local AI assistant** in Settings → AI, configure a model and key, save, and retry. First switch to Agent requires confirming the authorization scope.

**Q2. Agent mode does not call tools or keeps erroring?**
Make sure the model supports function calling / tool use; click **Test Connection** in Settings → AI; check the error at the bottom of the chat window and whether approval prompts were denied or timed out.

**Q3. The pet cannot be clicked / hidden and won't come back?**
Click-through may be on: press `Ctrl+Alt+C`, or open Settings → Pets from the tray and turn off Click-through. If the pet is hidden, use the tray menu or `Ctrl+Alt+H`.

**Q4. The To-do input does not accept typing / clicking × on a widget does nothing?**
Use the latest version (both issues are fixed in current builds). In the current version **×** removes the widget instance immediately with no confirmation dialog.

**Q5. Some widgets are missing from the Widget Library?**
Check under Settings → Extensions whether the corresponding official extension is enabled. When an extension and a built-in share a name, only the extension item is shown; disabling the extension restores the built-in item.

**Q6. Weather shows `—` or errors?**
Network access to `geocoding-api.open-meteo.com` and `api.open-meteo.com` is required; check network or proxy and wait for auto refresh. City names may be in Chinese or English.

**Q7. System widget CPU power shows `—`?**
The current system interface cannot read CPU power on all machines (depends on hardware sensors / drivers); GPU power is NVIDIA-only. Known limitation.

**Q8. A Spine skin says "runtime not imported" / "skin failed to load"?**
Expand **Diagnostics · Spine Runtime (诊断信息 · Spine 运行时)** at the bottom of Settings → Skins and import the official runtime directory matching the material's major version (3.8 / 4.0 / 4.3).
`spine-player.js` cannot be used. Live2D does not need this step.

**Q9. Install-from-link from GitHub fails?**
Make sure the link is a direct `.petpack` URL (Release asset or Issue attachment) on `github.com` or `*.githubusercontent.com`. Corporate networks or proxies may block it; download locally and **Import .petpack** instead.

**Q10. An installed extension has no effect?**
Check whether its card is enabled and whether **Disable all third-party extensions** is on; check **Extension debug log** and **Permission audit log** at the bottom of the Extensions page;
for dev-directory extensions make sure the folder has `ext.json` and carries the **Dev (开发)** badge.

**Q11. Chat history / memories / tasks disappeared after switching skins?**
Each pet is an independent folder: switching skins switches pets, so sessions, memories, tasks, persona, skills, and workspace switch together. Switch back to restore them.

**Q12. A setting did not take effect immediately?**
Most switches apply immediately; interface language, some AI connection settings, and skill registration apply on the next turn or next launch. Check the hints on the page.

**Q13. Can it run completely offline?**
Yes: enable local Ollama on an AI connection and fill in a local model name; the settings page shows **Fully offline (完全离线)**. In offline mode web fetch, Weather, MCP, and extension HTTP tools are disabled.

**Q14. How do I uninstall completely and where does my data remain?**
See 8.5: exit the app → uninstall → optionally delete `%APPDATA%\com.desktoppet.app\` and `Documents\DesktopPetWorkspace\`.

---

## 11. Getting Help

- Bugs and feature requests: open an Issue on the project repository with the version (Settings → About), Windows version, and reproduction steps; logs are under `logs/` in the data directory.
- Security issues: report privately per the repository's `SECURITY.md`; do not open a public Issue.
- Development and extensions: see [EXTENSION-TUTORIAL.en.md](./EXTENSION-TUTORIAL.en.md), [13-EXTENSION-SDK.md](../13-EXTENSION-SDK.md), and [CONTRIBUTING.md](../../CONTRIBUTING.md).
