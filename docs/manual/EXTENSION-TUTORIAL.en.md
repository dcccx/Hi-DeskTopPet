# Hi-DesktopPet Extension Development Tutorial

- Applies to: Hi-DesktopPet v1.0 (app version 1.0.0, Extension API 1)
- Audience: developers who want to build extensions for the desktop pet (basic JavaScript is enough)
- Maintained by: Development Assistant (开发小助手)
- Last updated: 2026-12-17

> This is a **hands-on tutorial**: from generating a scaffold and hot-reloading it inside the host, to packaging a `.petpack` and sharing it.
> For the complete field-level reference, see [13-EXTENSION-SDK.md](../13-EXTENSION-SDK.md) (Chinese); for the widget platform design, see
> [11-WIDGET-PLATFORM.md](../11-WIDGET-PLATFORM.md). End-user documentation is in [USER-MANUAL.en.md](./USER-MANUAL.en.md).

**A note on UI labels:** v1.0 interface strings are Simplified Chinese. Wherever this tutorial refers to the UI, it gives
**English (中文标签)**. The English UI preference under Settings → General is stored but not yet rendered in v1.0.

---

## Contents

1. [What You Will Build](#1-what-you-will-build)
2. [Understanding the Extension Model](#2-understanding-the-extension-model)
3. [Setting Up Your Dev Environment](#3-setting-up-your-dev-environment)
4. [Lab A: A Script Widget (Counter)](#4-lab-a-a-script-widget-counter)
5. [Lab B: An Interaction Behavior (Click to Speak)](#5-lab-b-an-interaction-behavior-click-to-speak)
6. [Lab C: A Declarative Widget (Reuse the Built-in Clock)](#6-lab-c-a-declarative-widget-reuse-the-built-in-clock)
7. [Advanced A: Widget Capability Contract (Let AI Call Your Widget)](#7-advanced-a-widget-capability-contract-let-ai-call-your-widget)
8. [Advanced B: Inter-Extension Commands](#8-advanced-b-inter-extension-commands)
9. [Advanced C: Contributing AI Tools and Skills](#9-advanced-c-contributing-ai-tools-and-skills)
10. [Advanced D: Skin Packs and Dock Packs](#10-advanced-d-skin-packs-and-dock-packs)
11. [Debugging and Troubleshooting](#11-debugging-and-troubleshooting)
12. [Packaging, Distribution, and Installation](#12-packaging-distribution-and-installation)
13. [Permissions and Security Model](#13-permissions-and-security-model)
14. [Cheat Sheet](#14-cheat-sheet)
15. [Next Steps and References](#15-next-steps-and-references)

---

## 1. What You Will Build

Following the tutorial in order, you will build three runnable extensions and learn four advanced contribution types:

| Chapter | Result | What you learn |
|---|---|---|
| Lab A | **Counter**: a desktop widget with +1 / -1 that survives restarts | `ext.json`, sandboxed scripts, `bridge.render` view trees, events, `bridge.call` and permissions |
| Lab B | **Click Reaction**: single-click the pet to hear a random line | Behaviors, `pet:click`, `pet.say`, debug logs |
| Lab C | **My Clock**: reuse the host's built-in clock | Declarative extension, zero code |
| Advanced A | Add a **Capability Contract** to the counter so AI can read it and +1 / reset | Widget Contract v1, `bridge.widget.*`, AI exposure switches |
| Advanced B | Inter-extension command `counter:get` | `runtime.commands`, `bridge.handle`, `bridge.call` |
| Advanced C | **AI tool + skill pack**: a weather Agent tool and skill | `contributes.ai.tools` / `skills`, HTTP allowlist, per-pet skill install |
| Advanced D | Skin pack / dock pack extensions | `contributes.skin` / `dock` |

**Prerequisites:**

- Windows 10 1803+ / Windows 11;
- Node.js 20+ (for the scaffold and project checks);
- A working source checkout (run `START-DEV.bat` or `npm run tauri:dev`) or an installed v1.0 app;
- Basic JavaScript. All scripts here are plain ES5-style JS with no bundler required.

---

## 2. Understanding the Extension Model

### 2.1 Two tracks

| Track | What you write | How the host runs it | Best for |
|---|---|---|---|
| **Declarative** | `ext.json` + assets only | Interpreted directly by the host | Skins, dock packs, widgets that reuse built-in components (e.g. `builtin.clock`) |
| **Imperative** | `ext.json` + plain `.js` scripts | An isolated **sandboxed Worker** (no DOM, no `fetch` / `XHR` / `WebSocket`, no local storage) | Script widgets, interaction behaviors, inter-extension commands |

If declarative can do it, do not write a script. In scripts, the only host object is the frozen global `bridge`; every host capability call is validated, adjudicated against manifest permissions, and audited.

### 2.2 Extension directory layout

```
my-extension/
├─ ext.json               required: manifest (rules in docs/schema/ext.schema.json)
├─ icon.png               icon referenced by the manifest (PNG / JPEG / WebP, ≤ 1 MB; 128×128 recommended)
├─ types.d.ts             optional: editor typings (see 3.4)
├─ package.json           optional: devDependencies for the author only, never executed
├─ widget/index.js        script widget entry
├─ widget/contract.json   widget capability contract (Advanced A)
├─ behavior/click.js      interaction behavior entry
├─ ai/tools.json          AI tool declarations (Advanced C)
└─ skills/xxx/SKILL.md    skill pack (Advanced C)
```

### 2.3 Lifecycle and hot reload

- **Install / load from a dev directory** → validate manifest and files → load contributions when enabled.
- **Dev Directory (开发目录)** (Settings → Extensions → **Dev Directory / 开发目录**): the host reads your local folder directly and **does not copy files**.
  About every 1.5 seconds it detects changes, re-validates, rebuilds the Worker, and refreshes open widget windows.
- Top-level script errors fail startup (the card shows an error); errors inside a behavior file are caught and logged without taking down the extension.
- Disabling / uninstalling removes the extension's contributed widgets, dock entries, skin records, and skills (your personal data is untouched).

### 2.4 What is a `.petpack`?

A zip with **`ext.json` at the root** (a single top-level folder is also accepted), renamed to `.petpack`.
Limits: package ≤ 100 MB, unpacked ≤ 300 MB, ≤ 1024 files, `ext.json` ≤ 256 KB, icon ≤ 1 MB, contract file ≤ 16 KB.

---

## 3. Setting Up Your Dev Environment

### 3.1 Start the app (dev mode or installed build)

From the project root:

```bash
npm install
npm run tauri:dev
```

Or just launch the installed Hi-DesktopPet app. Once the pet appears, right-click the tray icon (or the pet) → **Settings (设置)** → **Extensions (扩展)**.

### 3.2 Generate an extension folder with the scaffold

The repo ships the scaffold `packages/create-pet-extension`:

```bash
# Run from the project root; the first argument is the output folder
npm run new:extension -- my-counter

# Equivalent to:
node packages/create-pet-extension/bin.js my-counter

# Other templates:
node packages/create-pet-extension/bin.js my-clicker -t behavior --name "Click Reaction"
node packages/create-pet-extension/bin.js my-clock -t widget-declarative
```

Options:

| Option | Meaning |
|---|---|
| `-t, --template <name>` | `widget-script` (default) / `behavior` / `widget-declarative` |
| `-n, --name <display name>` | `ext.json` `name` (defaults to the folder name) |
| `--id <reverse-domain>` | `ext.json` `id` (defaults to `com.example.<folder-slug>`) |
| `--list` | List templates |
| `-h, --help` | Help |

Load the generated folder:

1. Settings → Extensions → **Dev Directory (开发目录)** → choose the generated `my-counter` folder.
2. A card appears with a **Dev (开发)** badge.
3. Open the **Widget Library (小工具库)** (tray menu or `Ctrl+Alt+L`), find "计数器" (Counter), and drag it to the desktop or click **+**.

### 3.3 Everyday debugging tools

- **Extension debug log (扩展调试日志)** at the bottom of the Extensions page: the latest 20 `bridge.log(level, message)` outputs, refreshed about every 3 s; `level` is `debug / info / warn / error`, `message` ≤ 400 chars.
- **Permission audit log (权限审计日志)** at the bottom: time, extension, capability, decision (auto-allowed / approved / denied / timeout-denied / auto-disabled / crashed, etc.) and summary; exportable as CSV.
- **Manual reload:** the refresh button on the card ("重新加载开发目录"). Saves usually hot-reload within about 1.5 s.
- **Remove dev dir (移除开发目录):** removes the index entry only; files on disk stay.
- **Disable all third-party extensions (一键禁用所有第三方扩展)** at the top of the page: turns off every extension script while debugging.

### 3.4 Editor typings (optional)

`packages/pet-extension-types/` provides the `pet-extension-types` package (TypeScript types + `ext.json` JSON Schema). In your extension folder:

```bash
npm i -D pet-extension-types
```

At the top of a `.js` / `.ts` file:

```js
/// <reference types="pet-extension-types/global" />
```

In VS Code `.vscode/settings.json`:

```json
{
  "json.schemas": [
    {
      "fileMatch": ["**/ext.json"],
      "url": "./node_modules/pet-extension-types/schema/ext.schema.json"
    }
  ]
}
```

> The types and schema track Extension API 1; the three newer permissions `widget:emit` / `widget:call` / `ai:chat` are validated by the host at install/scan time, which is authoritative.

---

## 4. Lab A: A Script Widget (Counter)

### 4.1 Inspect the generated template

`my-counter/` contains:

```
my-counter/
├─ ext.json
├─ icon.png
├─ types.d.ts
└─ widget/index.js
```

**ext.json** (template):

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-counter",
  "name": "My Script Widget",
  "version": "1.0.0",
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "Script widget example: click buttons to count, demonstrating the bridge.render view tree.",
  "tags": ["widget", "example"],
  "type": "widget",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "widgets": [
      {
        "id": "counter",
        "title": "Counter",
        "kind": "script",
        "entry": "widget/index.js",
        "size": { "w": 240, "h": 120 }
      }
    ]
  },
  "runtime": { "permissions": [] }
}
```

Field by field:

| Field | Notes |
|---|---|
| `schemaVersion` | Fixed `1` |
| `id` | Globally unique reverse-domain id (at least two segments, lowercase letters / digits / `. _ -`, 3–64 chars, no `..`, not starting/ending with `. _ -`) |
| `name` | Display name, 1–60 chars |
| `version` | SemVer (`1.0.0`) |
| `type` | `widget`; it must match your contributions (use `bundle` to combine several kinds) |
| `requires.desktoppet` | Host version range, e.g. `>=0.1.0 <2.0.0` |
| `requires.api` | Fixed `1` |
| `contributes.widgets[].kind` | `script` (script widget) or `builtin.<kind>` (declarative) |
| `contributes.widgets[].entry` | Only for `kind = "script"`; a `.js` file relative to `ext.json`. Do **not** also set `runtime.entry` |
| `size` | Initial window size (40–2000); users can still resize freely |
| `runtime.permissions` | Host permissions you need; empty for now |

> Note: the manifest **rejects unknown fields** (a typo fails validation). JSON does not allow comments.

**widget/index.js** (template):

```js
// Runs in a sandboxed Worker: no DOM / fetch, only the host bridge is available
var count = 0

function draw() {
  bridge.render({
    type: 'stack',
    gap: 6,
    children: [
      { type: 'text', text: 'Clicks: ' + count, size: 'lg', bold: true },
      {
        type: 'row',
        gap: 6,
        children: [
          { type: 'button', label: '+1', action: 'inc', primary: true },
          { type: 'button', label: '-1', action: 'dec' }
        ]
      }
    ]
  })
}

bridge.on('widget:action', function (payload) {
  var action = payload && payload.action
  if (action === 'inc') count += 1
  else if (action === 'dec') count -= 1
  draw()
})

draw()
```

### 4.2 Key concept: the constrained view tree `bridge.render(view)`

The host renders your JSON view tree against a whitelist; it **never parses HTML or uses `innerHTML`**. Each `render` replaces the whole tree.

| Node `type` | Fields | Notes |
|---|---|---|
| `stack` / `row` | `children[]`, `gap?` (0–24) | Vertical / horizontal layout |
| `text` | `text` (≤ 400 chars), `size?` (`sm/md/lg/xl`), `tone?` (`default/muted/accent/success/danger`), `bold?` | Text |
| `bar` | `percent` (0–100), `label?`, `text?` | Progress bar |
| `button` | `label` (≤ 60), `action` (≤ 60; empty disables), `primary?`, `disabled?` | Clicking sends a host `widget:action` event with `payload = { action }` |
| `spacer` | none | Flexible gap |

Limits: nesting depth ≤ 8, ≤ 64 children per level, whole tree ≤ 256 KB. Unknown `type` renders "unknown view node" instead of crashing.

### 4.3 Make the counter persistent

The template keeps `count` in memory only. Persist it into the **extension's own data directory** with `bridge.call('storage.get' / 'storage.set')`.

**Step 1:** declare read/write extension-data permissions in `ext.json`:

```json
"runtime": { "permissions": ["fs:read:appdata", "fs:write:appdata"] }
```

**Step 2:** replace `my-counter/widget/index.js` with:

```js
var NS = 'counter'
var KEY = 'count'

var count = 0
var ready = false

function draw() {
  bridge.render({
    type: 'stack',
    gap: 6,
    children: [
      { type: 'text', text: ready ? 'Clicks: ' + count : 'Loading…', size: 'lg', bold: true },
      {
        type: 'row',
        gap: 6,
        children: [
          { type: 'button', label: '+1', action: 'inc', primary: true },
          { type: 'button', label: '-1', action: 'dec' }
        ]
      }
    ]
  })
}

function save() {
  return bridge
    .call('storage.set', { ns: NS, key: KEY, value: count })
    .catch(function (err) {
      bridge.log('warn', 'Failed to save count: ' + String((err && err.message) || err))
    })
}

bridge.on('widget:action', function (payload) {
  if (!ready) return
  var action = payload && payload.action
  if (action === 'inc') count += 1
  else if (action === 'dec') count -= 1
  else return
  draw()
  save()
})

draw()

bridge
  .call('storage.get', { ns: NS, key: KEY })
  .then(function (res) {
    if (typeof res.value === 'number') count = res.value
    ready = true
    draw()
  })
  .catch(function (err) {
    bridge.log('warn', 'Failed to load count: ' + String((err && err.message) || err))
    ready = true
    draw()
  })
```

Save the file and wait about 2 seconds for hot reload (or click the card's reload button); the widget window reloads the script.
Click "+1" a few times, remove the widget, add it again from the Widget Library — the count is still there.

**Key points:**

- `storage.get` returns `{ value }` (`null` if missing); `storage.set` returns `{ ok: true }`.
- `ns` and `key` use safe token characters (letters, digits, `_ - .`; no path separators or `..`).
- `fs:read:appdata` is low risk; `fs:write:appdata` is medium risk, so the **first call may open an approval prompt** (Allow once / Allow for this session / Deny).
- Every `bridge.call` parameter is ≤ 64 KB and result ≤ 256 KB; timeout 30 s (90 s for capabilities that may require approval).
- Ignoring clicks while `ready` is false avoids the async load overwriting a user click with the stored value; this is an optional UX guard.

### 4.4 Verify it yourself

- [ ] The extension card shows name, version, type, and permission list (read/write extension data)
- [ ] The Widget Library shows "Counter"; adding it to the desktop shows "Loading…" then "Clicks: 0"
- [ ] +1 / -1 updates the number; reloading the extension keeps the number
- [ ] The first write prompts for approval (if not yet granted); denying still changes the number but logs a save failure in the extension debug log
- [ ] No unhandled exceptions in the extension debug log

---

## 5. Lab B: An Interaction Behavior (Click to Speak)

### 5.1 Generate the folder

```bash
npm run new:extension -- my-clicker -t behavior --name "Click Reaction"
```

```
my-clicker/
├─ ext.json
├─ icon.png
├─ types.d.ts
└─ behavior/click.js
```

`ext.json`:

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-clicker",
  "name": "Click Reaction",
  "version": "1.0.0",
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "Behavior example: say a random line when the pet is single-clicked.",
  "tags": ["behavior", "example"],
  "type": "behavior",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "behaviors": [{ "id": "on-click", "on": "click", "entry": "behavior/click.js" }]
  },
  "runtime": { "permissions": ["pet:act"] }
}
```

- `contributes.behaviors[].on` uses **short names**: `click` / `dblclick` / `hover` / `idle`.
- `runtime.permissions` should be minimal: making the pet speak needs `pet:act` (medium risk; the first call opens an approval prompt).

### 5.2 Write the behavior script

`my-clicker/behavior/click.js`:

```js
var LINES = ['Hey, stop poking me!', 'I am here, I am here.', 'Every click costs one coin.', 'Have a nice day!']

bridge.on('pet:click', function () {
  var line = LINES[Math.floor(Math.random() * LINES.length)]
  bridge
    .call('pet.say', { text: line, ms: 2500 })
    .then(function () {
      bridge.log('info', 'Said: ' + line)
    })
    .catch(function (err) {
      bridge.log('warn', 'Speak failed: ' + String((err && err.message) || err))
    })
})
```

Behavior rules:

- All behavior scripts and `runtime.entry` are **merged into a single Worker**; each behavior file is wrapped in `try/catch`, so one failing behavior only logs and does not break the rest.
- Pure behavior extensions do **not** need `runtime.entry`.
- Host events use the `pet:` prefix:

  | Event | Payload | When |
  |---|---|---|
  | `pet:click` | `null` | Pet single-clicked |
  | `pet:dblclick` | `null` | Pet double-clicked |
  | `pet:hover` | `{ inside: boolean }` | Mouse enters / leaves the pet window |
  | `pet:idle` | `{ seconds: 45 }` | 45 s without interaction, timer restarts after firing |

### 5.3 Load and verify

1. Settings → Extensions → **Dev Directory (开发目录)** → choose `my-clicker`.
2. The first single-click on the pet triggers a medium-risk approval (the extension asks to control the pet); allow it.
3. The pet says a line in a bubble; **Extension debug log** shows `Said: …`.
4. Edit the lines, save, wait about 1.5 s for reload, click again.

### 5.4 Practice: add a double-click behavior

Add another entry to `contributes.behaviors` in `ext.json`:

```json
[
  { "id": "on-click", "on": "click", "entry": "behavior/click.js" },
  { "id": "on-dblclick", "on": "dblclick", "entry": "behavior/dblclick.js" }
]
```

Create `behavior/dblclick.js`:

```js
bridge.on('pet:dblclick', function () {
  bridge
    .call('pet.playAction', { name: 'Idle' })
    .catch(function (err) {
      bridge.log('debug', 'Current skin has no such action: ' + String((err && err.message) || err))
    })
})
```

> `pet.playAction` takes an action id or label. Action names differ per skin; an error means the skin has no matching action, which is expected.

---

## 6. Lab C: A Declarative Widget (Reuse the Built-in Clock)

```bash
npm run new:extension -- my-clock -t widget-declarative
```

`my-clock/ext.json`:

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-clock",
  "name": "My Clock",
  "version": "1.0.0",
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "Declarative widget example: reuse the host clock component with preset options.",
  "tags": ["widget", "example"],
  "type": "widget",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "widgets": [
      {
        "id": "clock",
        "title": "Clock",
        "kind": "builtin.clock",
        "options": { "h24": true, "seconds": false },
        "size": { "w": 240, "h": 110 }
      }
    ]
  }
}
```

- A declarative widget has **no script, no permissions, no `entry`**; the host instantiates the built-in component (or overrides it by the same name).
- `options` is the initial config of each widget instance. Built-in kinds currently supported:

  | `kind` | Content | `options` |
  |---|---|---|
  | `builtin.clock` | Clock | `{ h24?: boolean, seconds?: boolean }` |
  | `builtin.sys` | System status (CPU / memory / GPU / battery) | `{}` |
  | `builtin.disk` | All known disks | `{}` |
  | `builtin.weather` | Weather (Open-Meteo) | `{ city?: string }` |
  | `builtin.todo` | To-do list | `{ items?: [{ id, text, done }] }` |
  | `builtin.pomodoro` | Pomodoro timer | `{ workMin?, breakMin?, mode?, running?, endsAt? }` |

- A declarative widget with the same name **overrides** the built-in entry in the Widget Library; when the extension is disabled / removed, the built-in entry returns.
- Prefer declarative when it suffices: zero permissions, zero sandbox overhead, and it reuses tested host components.

---

## 7. Advanced A: Widget Capability Contract (Let AI Call Your Widget)

Extension widgets are **not exposed to AI by default**. To let the Agent's `widget_read` / `widget_call` work with your widget, declare a
**Widget Capability Contract (v1)** in `contributes.widgets[]` and register handlers in your script.

### 7.1 Write the contract file

Create `my-counter/widget/contract.json` (`widget` must equal the contribution `id`, which is `counter` here):

```json
{
  "protocolVersion": 1,
  "widget": "counter",
  "title": "Counter",
  "description": "Read and update the current value of the desktop counter widget",
  "stateExternal": false,
  "aiExposed": true,
  "aiContext": "The counter widget stores one integer count.",
  "stateSchema": {
    "type": "object",
    "properties": {
      "count": { "type": "number" }
    },
    "required": ["count"]
  },
  "actions": [
    {
      "name": "inc",
      "title": "Increment",
      "description": "Add 1 to the counter",
      "tier": "write",
      "dangerous": false,
      "input": { "type": "object", "properties": {}, "additionalProperties": false }
    },
    {
      "name": "dec",
      "title": "Decrement",
      "description": "Subtract 1 from the counter",
      "tier": "write",
      "dangerous": false,
      "input": { "type": "object", "properties": {}, "additionalProperties": false }
    },
    {
      "name": "reset",
      "title": "Reset",
      "description": "Reset the counter to 0 (irreversible)",
      "tier": "write",
      "dangerous": true,
      "input": { "type": "object", "properties": {}, "additionalProperties": false }
    }
  ],
  "events": []
}
```

Rules:

- Required: `protocolVersion` (fixed 1), `widget`, `title` (1–40 chars), `description` (1–160 chars), `stateSchema` (a JSON Schema object).
- `aiExposed`: defaults to `false` for third-party widgets; set `true` explicitly to expose to AI (users can still turn it off in Settings).
- `stateExternal`: whether reading state needs network; when `true`, fully-offline mode blocks reading.
- `actions` 0–16: `name` starts with a lowercase letter, lowercase letters / digits / `_`, 2–32 chars, unique; `title` required 1–40 chars;
  `tier` is `read` / `write` / `external`; `dangerous: true` forces a separate confirmation every time (even in Full auto or with a session grant).
- `events` 0–8: `name` follows the action-name rule; an event must be declared here before it can be emitted.
- `input` is required (use `{ "type": "object", ... }` even with no parameters).
- The contract may be an inline object or, as here, a `.json` file path inside the package (≤ 16 KB).

### 7.2 Attach the contract in ext.json

Change `contributes.widgets[0]` in `my-counter/ext.json` to:

```json
{
  "id": "counter",
  "title": "Counter",
  "kind": "script",
  "entry": "widget/index.js",
  "size": { "w": 240, "h": 120 },
  "contract": "widget/contract.json"
}
```

Save and wait for hot reload. If the contract has a problem, the card reports which field is invalid.

### 7.3 Register state and action handlers in the script

Append to the end of `my-counter/widget/index.js` (reusing `count`, `ready`, `draw`, and `save` from Lab A):

```js
function snapshot() {
  return { count: count }
}

bridge.widget.state(function () {
  return snapshot()
})

bridge.widget.action('inc', function () {
  if (!ready) return Promise.reject(new Error('Counter is still loading'))
  count += 1
  draw()
  return save().then(snapshot)
})

bridge.widget.action('dec', function () {
  if (!ready) return Promise.reject(new Error('Counter is still loading'))
  count -= 1
  draw()
  return save().then(snapshot)
})

bridge.widget.action('reset', function () {
  count = 0
  ready = true
  draw()
  return save().then(snapshot)
})
```

Notes:

- `bridge.widget.state(handler)` registers the state reader; `handler({ widgetId, instanceId })` returns a state snapshot object (or a Promise).
- `bridge.widget.action(name, handler)` registers an action; `handler(args, ctx)` where `ctx` contains `widgetId`, `instanceId`, `action`, `args`.
  Results must be JSON-serializable and ≤ 256 KB. `bridge.widget.action(handler)` registers a wildcard `handler(args, ctx, action)`; each action name can only be registered once.
- `bridge.widget.describe(handler)` (optional) returns a contract supplement / dynamic capability object.
- These handlers are invoked **on demand** by the host over RPC; scripts cannot bypass the Broker to read or write other widgets' storage.

### 7.4 Switches and verification

1. Make sure the extension is enabled and the relevant switch under **Settings → Widgets → AI-callable widgets (AI 可调用的小工具)** is on
   (an extension contract with `aiExposed: true` appears in this list and can be turned off anytime).
2. A counter widget instance must exist on the desktop (with no instance, the AI tells you to add one from the Widget Library first).
3. Switch the Chat window to **Agent** mode and ask:
   - "What is the value of the counter on my desktop?"
   - "Increment the counter and tell me the new value."
   - "Reset the counter." (This should show a dangerous-action confirmation with no "Allow for this session".)
4. Compare with the widget UI — the number should match. The permission audit log records the decisions.

Permission rules (same as built-in Agent tools):

| `tier` | ask (default) | auto-low | full-auto | Scheduled task | Fully offline |
|---|---|---|---|---|---|
| `read` | prompt | auto | auto | allow | allow |
| `write` | prompt | prompt | auto | deny | allow |
| `external` | prompt | prompt | auto | deny | deny |

### 7.5 Optional: emit events and call other widgets

```js
// Requires "widget:emit" in runtime.permissions and an event "reset" declared in the contract's events[]
bridge.widget.emit('reset', { count: 0 }).then(function () {
  bridge.log('info', 'Emitted reset event')
})
```

- The full event name is `widget:<extension id>:<contribution id>:<event>` (e.g. `widget:com.example.my-counter:counter:reset`).
- The user must explicitly enter that full event name in a scheduled task's Event trigger; third-party events never trigger tasks automatically.
- Cross-widget call: `bridge.widget.call('todo', 'add', { text: 'Buy milk' })` requires `"widget:call"` (medium risk, may prompt on first use);
  the target action is still bound by its contract `tier` / `dangerous`. With multiple instances, use `bridge.call('widget.call', { widget, action, args, instanceId })`.
- Ask the AI: `bridge.call('ai.chat', { prompt: 'Summarize in one sentence: ...', system: '...' })` requires `"ai:chat"`; subject to the daily budget, 10 calls/minute rate limit, and 45 s timeout; does not write chat history.

---

## 8. Advanced B: Inter-Extension Commands

Useful when one extension provides a "data service" consumed by another.

### 8.1 Provider

`ext.json`:

```json
{
  "schemaVersion": 1,
  "id": "com.example.counter-service",
  "name": "Counter Service",
  "version": "1.0.0",
  "type": "behavior",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "behaviors": [{ "id": "service", "on": "idle", "entry": "service.js" }]
  },
  "runtime": {
    "permissions": [],
    "commands": ["counter:get"]
  }
}
```

> The host requires at least one contribution, and only `runtime.entry` and `contributes.behaviors[].entry` are merged into the same Worker.
> A command-only provider simply puts its script in a behavior entry (no `runtime.entry` needed; **do not** list the same file in both places or it loads twice and registers commands twice).
> The `idle` event is unused here; the script only registers `bridge.handle` and listens to nothing.

`service.js`:

```js
var value = 0
bridge.handle('counter:get', function (params) {
  var step = params && typeof params.step === 'number' ? params.step : 0
  value += step
  return { value: value, at: Date.now() }
})
```

### 8.2 Consumer

From any extension script:

```js
bridge.call('counter:get', { step: 1 })
  .then(function (res) {
    bridge.log('info', 'counter:get returned ' + JSON.stringify(res))
  })
  .catch(function (err) {
    bridge.log('warn', 'Call failed: ' + String((err && err.message) || err))
  })
```

Rules:

- Command names are `a:b`: lowercase letters/digits, optionally `-` (avoid `_` to stay compatible across router versions); `a` 1–32 chars, `b` 1–40 chars, unique.
- `runtime.commands` must list the command first; `bridge.handle` on an undeclared name throws, and duplicate registration in the same Worker throws.
- Handlers receive `params` and may return a plain value or Promise; the result must be JSON-serializable and ≤ 256 KB; thrown errors are returned to the caller as error messages.
- Calls time out after 15 s; if multiple providers exist the later one wins; if the provider crashes / is disabled / uninstalled, pending calls fail immediately; with no provider the error says "no extension provides command X".
- Host capability names (`pet.info`, `http.fetch`, etc.) are never hijacked by command routing; they always go through permission adjudication.

---

## 9. Advanced C: Contributing AI Tools and Skills

### 9.1 Create the aiPack folder

There is no dedicated scaffold template for AI extensions. Create a folder `my-weather-ai` with the files below
(you can copy `icon.png` — a 128×128 icon — from any scaffold template folder):

```
my-weather-ai/
├─ ext.json
├─ icon.png
├─ ai/tools.json
└─ skills/weather-brief/SKILL.md
```

`ext.json`:

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-weather-ai",
  "name": "Weather Assistant",
  "version": "1.0.0",
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "Provides the Agent a coordinate weather tool and a weather briefing skill.",
  "tags": ["ai", "weather"],
  "type": "aiPack",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "ai": {
      "tools": ["ai/tools.json"],
      "skills": ["skills/weather-brief"]
    }
  },
  "runtime": {
    "permissions": ["http:fetch"],
    "network": { "allowedHosts": ["api.open-meteo.com"] }
  }
}
```

### 9.2 `ai/tools.json`: declarative AI tools

```json
{
  "schemaVersion": 1,
  "tools": [
    {
      "name": "weather_at",
      "label": "Weather lookup",
      "description": "Get the current weather at the given latitude and longitude (read-only, network)",
      "tier": "read",
      "url": "https://api.open-meteo.com/v1/forecast?latitude={{lat}}&longitude={{lon}}&current_weather=true",
      "parameters": {
        "type": "object",
        "properties": {
          "lat": { "type": "number", "description": "Latitude, e.g. 31.23" },
          "lon": { "type": "number", "description": "Longitude, e.g. 121.47" }
        },
        "required": ["lat", "lon"],
        "additionalProperties": false
      }
    }
  ]
}
```

Rules (the same validation runs at install scan and at runtime):

| Field | Rule |
|---|---|
| `schemaVersion` | Fixed `1`; file ≤ 128 KB; `tools` 1–16 entries |
| `name` | `^[a-z][a-z0-9_]{1,40}$`; must not collide with built-in Agent tools, must not be `load_skill`, must not start with `mcp_`; across extensions the first enabled wins |
| `label` | Optional, ≤ 20 chars (defaults to `name`) |
| `description` | 1–240 chars; the model uses it to decide when to call; state purpose and whether it uses the network |
| `tier` | `read` (read-only) or `write` (default, treated as a write) |
| `url` | `https://`, ≤ 1000 chars, no whitespace; every `{{name}}` must be declared in `parameters.properties` |
| `parameters` | `type: object`; ≤ 12 properties, each only `string / number / integer / boolean` plus optional `description`; `required` entries must be declared properties |

- The extension must declare `runtime.permissions: ["http:fetch"]` and `runtime.network.allowedHosts` must cover the tool URL's host (`api.open-meteo.com` here), otherwise installation is rejected.
- At call time, arguments are type-checked and percent-encoded into the template; only HTTPS GET, no redirects, response ≤ 256 KB; result text goes back to the model (truncated at 12,000 chars).
- Tool calls follow the Agent permission mode and are written to the audit log: in `ask`, both `read` and `write` prompt; in `auto-low`, read is automatic and write prompts; in `full-auto`, both are automatic.
- The example uses Open-Meteo's public API with no key; converting a city name to coordinates is left to the model or user (or add a second geocoding tool).

### 9.3 `skills/weather-brief/SKILL.md`: skill pack

```markdown
---
title: Weather Briefing
description: Look up current weather by latitude/longitude and give a three-sentence Chinese briefing
---

# Weather Briefing

When the user asks about the weather somewhere:

1. Confirm the coordinates (lat / lon) for the place; use them directly if already provided.
2. Call the `weather_at` tool with `lat` and `lon`.
3. Read `current_weather` from the result (temperature, wind speed, weather code, etc.).
4. Write a three-sentence briefing in Chinese: place, current temperature and wind, one practical tip.
5. Never invent a forecast; if the tool fails, report the error honestly.

Boundaries: one location per query; do not send unrelated user private data.
```

- Skills use **progressive disclosure**: the system prompt lists only the catalog (name + description); when relevant, the model calls `load_skill` to read the body.
- Skill name rules: `^[a-z][a-z0-9-]{1,39}$` (must not end with `-`); `SKILL.md` ≤ 64 KB; body is truncated at 12,000 chars when loaded.
- Each `contributes.ai.skills` item may be a skill directory itself (containing `SKILL.md`; name = directory name), or a container directory holding several `<name>/SKILL.md` or `<name>.md` skills. Paths must be existing directories inside the package.
- Name precedence: pet-specific `pets/<petId>/skills/` > global pool `<data root>/skills/` > extension contributions > the 4 built-in skills.
- **Extension-contributed skills are disabled by default after install**: go to **Settings → AI → Skills (技能)**, select the pet under **Managed pet (管理对象)**, find "Weather Briefing" under "Other skills (其他技能)", and click **Install (安装)** to enable it for that pet; then toggle on/off.
- Saving `SKILL.md` hot-reloads the extension; the updated body applies next turn.

### 9.4 Verify

1. Add `my-weather-ai` via Dev Directory (or package and install).
2. Settings → AI → Skills → select a pet → click **Install** on the extension skill.
3. In Agent mode ask: "What is the weather at latitude 31.23, longitude 121.47 right now?"
4. Expect an approval prompt (network tool) → approve → weather comes back; check the tool step card and audit log.

> Extensions can also contribute an AI persona: `contributes.ai.persona: "persona.yaml"` (optional), same format as built-in personas; usually unnecessary when reusing the host persona.

---

## 10. Advanced D: Skin Packs and Dock Packs

### 10.1 Skin pack (`contributes.skin`)

A declarative skin extension packages one skin material directory. The safest starting point is to **export the current skin** in the app,
inspect the real generated `ext.json` and folder layout, and then change the paths to your own assets.

Minimal manifest shape:

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-skin",
  "name": "My Desktop Pet",
  "version": "1.0.0",
  "type": "skin",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "skin": {
      "renderer": "live2d",
      "entry": "assets/pet.model3.json",
      "thumbnail": "assets/thumb.png"
    }
  }
}
```

- `renderer`: `live2d` / `spine` / `model3d` / `video` / `frames` / `static`.
- `entry`: entry path relative to `ext.json` (`.model3.json` for Live2D; skeleton `.json` / `.skel` for Spine; related files must actually be inside the package).
- `thumbnail`: optional, PNG / JPEG / WebP, ≤ 1 MB.
- Optional fields: `render` (scale / anchor / padding / fps), `animation` (idle, random actions, transition mix, lookAt),
  `expressions` (click / double-click expressions and available expression list), `lines` (line pools) — matching the `skin.json` fields in `docs/04-EXTENSION-SYSTEM.md`.
- Skin extension records use id `ext:<extension id>`; **Settings → Skins** shows an "Extension" badge and allows **Set as Current**; disabling / uninstalling removes the record from the list.
- You are responsible for asset licensing: commercial game character assets must not be redistributed; derivative assets must follow their original license (e.g. CC BY-NC-SA 4.0 requires attribution, non-commercial use, and share-alike).
- Spine materials still require the user to import the matching runtime (Settings → Skins → diagnostics section at the bottom).

### 10.2 Dock pack (`contributes.dock`)

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-dock",
  "name": "Developer Dock",
  "version": "1.0.0",
  "type": "dockPack",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "dock": {
      "groups": [
        {
          "name": "Favorites",
          "items": [
            { "type": "url", "target": "https://github.com", "label": "GitHub" },
            { "type": "file", "target": "C:\\Users\\Public\\Desktop\\notes.txt", "label": "Notes" },
            { "type": "action", "action": "open-settings", "label": "Open Settings" }
          ]
        }
      ]
    }
  }
}
```

- `groups` 1–20, group name 1–32 chars; each group has up to 200 items.
- Item `type`: `app` / `url` / `file` require `target`; `action` requires `action` (a built-in action id such as open settings or switch skin — see the **Built-in action (内置动作)** dropdown under Settings → Quick Dock).
- Optional `label` (≤ 60 chars), `icon` (relative path in the package).
- Extension-contributed entries start with `ext:` and never mix with the user's own entries; removed when disabled / uninstalled, restored when re-enabled.
- Users can export a working template via **Settings → Extensions → Export → Dock pack (通道包)**.

---

## 11. Debugging and Troubleshooting

### 11.1 Order of investigation

1. Does the card show **Disabled (已禁用)** / **Dev (开发)**? Is the extension enabled?
2. Is **Disable all third-party extensions (一键禁用所有第三方扩展)** on?
3. Does the Extension debug log show `bridge.log` output or errors?
4. In the Permission audit log, was the call auto-allowed, approved, denied, or timed out?
5. Did you select the right dev directory (the level containing `ext.json`)? Wait 2 s after saving or click reload.
6. For AI tools / skills / contracts: check the switches (AI-callable widgets, skill installed, Agent mode enabled).

### 11.2 Common errors

| Symptom / message | Cause and fix |
|---|---|
| "contributes.widgets[0].entry points to a missing file" | Wrong `entry` or the file is not in the package; path is relative to `ext.json`, use `/` |
| "contributes.widgets[0].entry can only be used with kind=script" | Declarative (`builtin.*`) widgets must not have `entry` |
| "http:fetch declared but network.allowedHosts missing" | They must be declared together; hosts are domains only (optionally `*.example.com`), no scheme / port / path |
| "network.allowedHosts declared but http:fetch permission missing" | Remove the extra hosts or add the permission |
| `runtime.commands "X" is not valid` | Commands must be `a:b`, lowercase letters/digits and `-` (prefer no `_`), unique |
| `runtime.permissions "X" is not in the host allowlist` | Check spelling; valid permissions are in section 13 |
| `unknown field xxx` | The manifest denies unknown fields (case-sensitive); typos are rejected |
| Widget card stays on "Script starting…" | Top-level script threw or never called `bridge.render`; check the Extension debug log |
| `bridge.handle` throws "not declared in runtime.commands" | List the command in the manifest first |
| Call returns "no extension provides command X" | Provider not installed / disabled / not running, or command name mismatch |
| `bridge.call('storage.get')` denied | `fs:read:appdata` not declared, or approval denied / timed out |
| Contract error "widget X must match contributes.widgets[].id Y" | `widget` is the contribution id (`counter`), not the extension id |
| Contract field invalid | Field names are strict camelCase and unknown fields are rejected; `input` and `stateSchema` must be objects |
| AI cannot see your widget | `aiExposed` is not `true`; the widget type is switched off in Settings; or no widget instance exists on the desktop |
| AI widget call returns `permission_denied` | The type was disabled in Settings → Widgets → AI-callable widgets |
| AI tool does not appear | Wrong `contributes.ai.tools` path; `runtime.permissions` lacks `http:fetch` or `allowedHosts` misses the tool URL host; name collision with a built-in |
| Your skill is missing | The skill directory is not listed in `contributes.ai.skills`; after install it is off by default — pick the pet in Settings → AI → Skills and click Install |
| File edits do not hot reload | Only extensions loaded via Dev Directory hot reload; confirm the **Dev (开发)** badge; wait 1.5 s or reload manually |

---

## 12. Packaging, Distribution, and Installation

### 12.1 Build a `.petpack`

Make sure `ext.json` sits at the zip root (a single top-level folder is accepted, but root is safest). From the **parent** of the extension folder (PowerShell):

```powershell
# Prepare an output folder
New-Item -ItemType Directory -Force -Path .\dist | Out-Null

# Zip the CONTENTS of my-counter into the zip root (same idea with the zip CLI on Linux/macOS)
Compress-Archive -Path .\my-counter\* -DestinationPath .\dist\my-counter.zip -Force
Rename-Item .\dist\my-counter.zip my-counter.petpack
```

Or with `zip` (macOS / Linux / Git Bash):

```bash
cd my-counter
zip -r ../dist/my-counter.petpack . -x '.*' -x 'node_modules/*'
```

> Do not package `node_modules/`, `.git/`, or TypeScript sources (unless needed); entry scripts must be plain `.js`.

Package root:

```text
my-counter.petpack
├─ ext.json
├─ icon.png
├─ widget/index.js
└─ widget/contract.json
```

Limits: package ≤ 100 MB, unpacked ≤ 300 MB, ≤ 1024 files, `ext.json` ≤ 256 KB, `icon` ≤ 1 MB, contract ≤ 16 KB.

### 12.2 Install and preview in the app

1. Settings → Extensions → **Import .petpack (导入 .petpack)** → pick `dist/my-counter.petpack`.
2. The preview shows name, id, version, size, contents, and the permission list; high-risk permissions require ticking the trust checkbox.
3. Click **Install (安装)** or **Overwrite install (覆盖安装)** (same id upgrades).
4. Cards support enable / disable / export / uninstall; verify behavior matches the dev directory.

### 12.3 Install from link (GitHub)

- Upload the `.petpack` as a GitHub Release asset or Issue attachment and copy the **direct link**.
- On the Extensions page, **Install from link (从链接安装)** downloads it into the data directory `downloads/` (only the latest 10 are kept), then previews before installing.
- Only `https://github.com/...` and `https://*.githubusercontent.com/...` are allowed; the path must contain `.petpack`; max 6 redirects and 100 MB. Other sources: download and import locally.

### 12.4 Versioning and upgrades

- Keep `id` stable and bump the SemVer `version` on updates. Overwrite install replaces the old version and preserves per-extension instance config / storage keyed by extension id.
- Uninstalling removes contributed widgets, dock entries, skin records, and skills; extension-private storage and config are cleaned up with uninstall (check the install preview and audit; do not rely on an extension as the only home for important data).

### 12.5 Pre-release checklist

- [ ] `ext.json` has no editor/schema errors (or matches `docs/schema/ext.schema.json`)
- [ ] Dev Directory loads cleanly: correct version / type / permissions, no debug-log exceptions
- [ ] Script widget: renders after adding to desktop, buttons react, state survives widget reopen / extension reload
- [ ] Behavior scripts: every subscribed event has the expected effect and log output
- [ ] Least privilege: only needed permissions; `http:fetch` paired with `allowedHosts`; `shell:exec` well justified
- [ ] Contract: `aiExposed` as intended, `dangerous` on irreversible actions, AI reads/writes match the widget UI
- [ ] AI tools / skills: preview validates; skill works after per-pet install
- [ ] Packaged `.petpack` imports, previews, and runs on a clean Extensions page
- [ ] Disable / re-enable / uninstall leaves no stale entries or errors

---

## 13. Permissions and Security Model

### 13.1 Permission list

Permissions the host validates (`runtime.permissions` may only use these; a capability requires its permission to be declared):

| Permission | Risk | What it allows | `bridge` method |
|---|---|---|---|
| `pet:read` | low | Read current skin, position, expressions, window bounds | `pet.info` |
| `pet:act` | medium | Switch skin, play actions, set expressions, speak in a bubble | `pet.setSkin`, `pet.playAction`, `pet.setExpression`, `pet.say`, `pet.speak` |
| `widget:read-config` | low | Read widget instance config | `config.get` |
| `widget:write-config` | medium | Modify widget instance config | `config.set` |
| `http:fetch` | medium | HTTPS GET to hosts in `allowedHosts` | `http.fetch` |
| `fs:read:appdata` | low | Read the extension's own storage | `storage.get` |
| `fs:write:appdata` | medium | Write the extension's own storage | `storage.set` |
| `shell:exec` | **high** | Run local commands (plain command name, args not via shell, cwd in extension data dir, 15 s timeout) | `shell.exec` |
| `notify` | low | Desktop toast notification | `notify` |
| `clipboard:read` | medium | Read clipboard text | `clipboard.read` |
| `clipboard:write` | medium | Write clipboard text | `clipboard.write` |
| `widget:emit` | low | Emit events declared in the contract (payload ≤ 1 KB) | `widget.emit` / `bridge.widget.emit` |
| `widget:call` | medium | Call actions declared in other widgets' contracts | `widget.call` / `bridge.widget.call` |
| `ai:chat` | medium | One short AI chat using the current AI connection (budget + rate limited) | `ai.chat` |

> The first 11 appear in the `permission` enum of `docs/schema/ext.schema.json`; the last 3 were added with Widget Contract P2 and are validated by the host's `PERMISSIONS` table, which is authoritative at install scan time.

### 13.2 Execution boundaries

- **Sandboxed Worker:** no DOM, no `fetch` / `XHR` / `WebSocket` / `importScripts`, no local storage; the only global is a frozen `bridge`.
- **Data boundaries:** `storage.*` only touches the extension's own namespaced storage; `http.fetch` is HTTPS GET only, no redirects, response ≤ 256 KB, host must be in `network.allowedHosts`;
  `shell.exec` command names cannot contain paths, argument arrays bypass the shell, and every call is confirmed separately.
- **Result validation:** the host does not trust script return values; bridge results and contract state / action results are parsed as JSON, size-checked, and re-validated.
- **Approval:** medium/high-risk capabilities prompt on first use (Allow once / Allow for this session / Deny); `shell:exec` and `dangerous` actions confirm separately every time with no session grant; 60 s without a response denies automatically; session grants live in memory and expire on restart.
- **Auto-disable:** Worker crashes / startup failures / timeouts terminate and (by policy) auto-disable the extension, with the reason in the audit log. **Disable all third-party extensions** stops every script immediately.
- **Privacy:** never write API keys, tokens, or clipboard contents to logs or send them to undeclared hosts; do not collect user data from extensions.

### 13.3 Recommended permission rollout while developing

1. Start with low-risk permissions only (`pet:read`, `widget:read-config`, `fs:read:appdata`);
2. Add `pet:act` / `fs:write:appdata` when writes are actually needed and watch approvals and audit entries;
3. Justify sensitive permissions (`shell:exec`, `clipboard:write`, `http:fetch`) in the extension description and use them only as described.

---

## 14. Cheat Sheet

### 14.1 `bridge` API

```ts
bridge.call(method, params?): Promise<unknown>  // host capability or extension command
bridge.on(event, handler): () => void           // subscribe; returns unsubscribe
bridge.handle(command, handler): () => void     // register extension command (listed in runtime.commands)
bridge.render(view): void                       // submit view tree (script widgets only)
bridge.log(level, message): void                // debug | info | warn | error; ≤ 400 chars
```

Script widgets also get a frozen `bridge.widget`:

```ts
bridge.widget.describe(handler): () => void             // contract supplement / dynamic capability
bridge.widget.state(handler): () => void                // handler(ctx) => state
bridge.widget.action(name, handler): () => void         // handler(args, ctx) => result
bridge.widget.action(handler): () => void               // wildcard: handler(args, ctx, action)
bridge.widget.emit(event, payload?): Promise<unknown>   // needs widget:emit; event must be declared
bridge.widget.call(widget, action, args?): Promise<unknown> // needs widget:call
```

Limits: params ≤ 64 KB, results ≤ 256 KB; call timeout 30 s (90 s for approval-gated capabilities); extension command timeout 15 s; Worker startup timeout 30 s.

### 14.2 Host capabilities

| Method | Params | Returns | Permission |
|---|---|---|---|
| `pet.info` | `{}` | `{ skinId, name, type, bounds, position }` | `pet:read` |
| `pet.setSkin` | `{ id }` | `{ skinId }` | `pet:act` |
| `pet.playAction` | `{ name }` | `{ actionId }` | `pet:act` |
| `pet.setExpression` | `{ name }` | `{ actionId }` | `pet:act` |
| `pet.say` / `pet.speak` | `{ text, ms? }` (text ≤ 200 chars) | `{ result }` | `pet:act` |
| `config.get` | `{ key }` | `{ value }` | `widget:read-config` |
| `config.set` | `{ key, value }` | `{ ok: true }` | `widget:write-config` |
| `storage.get` | `{ ns, key }` | `{ value }` | `fs:read:appdata` |
| `storage.set` | `{ ns, key, value }` | `{ ok: true }` | `fs:write:appdata` |
| `http.fetch` | `{ url, opts?: { method?: "GET" } }` | `{ status, body }` | `http:fetch` + `allowedHosts` |
| `shell.exec` | `{ cmd, args?, cwd? }` | `{ code, stdout, stderr, timedOut }` | `shell:exec` (every call confirmed) |
| `notify` | `{ text, level? }` | `{ ok: true }` | `notify` |
| `clipboard.read` | `{}` | `{ text }` | `clipboard:read` |
| `clipboard.write` | `{ text }` | `{ ok: true }` | `clipboard:write` |

### 14.3 Events

| Event | Payload | Meaning |
|---|---|---|
| `pet:click` / `pet:dblclick` | `null` | Pet single / double click |
| `pet:hover` | `{ inside: boolean }` | Mouse enters / leaves |
| `pet:idle` | `{ seconds: 45 }` | 45 s idle |
| `widget:action` | `{ action }` | Script widget button click |
| `widget:event` | `{ widgetId, instanceId, event, payload, ts }` | Widget event broadcast |

### 14.4 Scaffold CLI

```bash
npm run new:extension -- <folder> [-t widget-script|behavior|widget-declarative] [-n display-name] [--id com.example.xxx]
node packages/create-pet-extension/bin.js --list
node packages/create-pet-extension/bin.js --help
```

### 14.5 Verification commands

```bash
npm run check        # tsc + eslint + prettier (for changes inside the app repo)
npm run check:rust   # cargo fmt / clippy / test (for changes inside the app repo)
```

---

## 15. Next Steps and References

- Field-level reference: [13-EXTENSION-SDK.md](../13-EXTENSION-SDK.md) (manifest fields, view nodes, `bridge` permission table, contracts, AI tools / skills)
- Extension system design and security: [04-EXTENSION-SYSTEM.md](../04-EXTENSION-SYSTEM.md)
- Widget platform and contracts: [11-WIDGET-PLATFORM.md](../11-WIDGET-PLATFORM.md)
- User manual: [USER-MANUAL.en.md](./USER-MANUAL.en.md) / [USER-MANUAL.zh-CN.md](./USER-MANUAL.zh-CN.md)
- JSON Schema: [docs/schema/ext.schema.json](../schema/ext.schema.json)
- Type package: `packages/pet-extension-types/` (`index.d.ts`, `global.d.ts`, `schema/ext.schema.json`)
- Scaffold templates: `packages/create-pet-extension/templates/` (`widget-script` / `behavior` / `widget-declarative`)
- Legacy `.petwidget` package format: `docs/examples/README.md`

Built something useful? Contributions are welcome — see the repository's `CONTRIBUTING.md`. If you include third-party character assets, check their licensing requirements first.
