# Contracts (frozen at the end of Phase 1 Wave 1, 6 December 2026; extended between Wave 2 and Wave 2b)

These are the shared interfaces every Wave 2 and Wave 2b agent builds against. The Wave 2b messages in §4
are frozen now (types, wire tests in `protocol.rs`); the daemon answers them with "not built yet" until
their owner builds them. **They are frozen:** an agent that needs
a change writes it into its report; only the lead changes this file and the code it names, between waves.
Each section names the code that is the source of truth; the tests named there pin the details.

## 1. App and tile registry: `crates/core/src/apps.rs`

- One JSON file per tile, `apps/<id>.json` in the config folder; camelCase keys; unknown keys ignored;
  `schema: 1`. IDs: `a-z`, `0-9`, `-`, 1–40 characters (also the profile folder name).
- `launch.kind`: `website` (url, browser `auto|edge|chrome|brave|firefox`, windowMode `app|fullscreen|kiosk`,
  userAgent `default|television|{custom}`, profile `separate|{shared}|{userProfile}`, optional `installedAppId`),
  `program` (command, args, workingDir), `shortcut` (`.lnk`/`.url` path), `storeApp` (appUserModelId).
- **Icons (feature A):** `icon.custom` is the owner's choice (`{from: bundled, name}` or
  `{from: cached, file}`) and always wins. `icon.resolved` is the automatic result
  (`source`, `file` in the icon cache, `dominantColor`). The order is `icon_source_order()`:
  websites `custom > themePack > manifest > appleTouch > favicon > bundled > monogram`; programs,
  shortcuts and Store apps `custom > themePack > executable > bundled > monogram`.
  *Decision:* a theme pack's icon pack replaces automatic icons, never the owner's own choice.
- `tile.background`: `{mode: auto}` (icon's dominant colour, contrast-adjusted) or `{mode: color, color}`.
  `tile.size`: `normal|large`.
- *Added 9 December 2026 (installed PWAs, lead-approved):* profile `{userProfile: "<folder>"}` is the
  person's own browser profile by its folder name (`Default`, `Profile 1`; no path), where an installed web
  app lives. "Add an app" sets it, with `installedAppId` and `windowMode: app`, from a `.lnk` whose target
  is `chrome_proxy.exe`/`msedge_proxy.exe`/`brave_proxy.exe` (or the browser) with `--app-id=<id>`
  (`launcher_core::shortcut`). `url` may then be empty. It starts the tile's browser (never another one)
  with `--profile-directory=<folder> --app-id=<id>` and no `--user-data-dir`, user agent or window size; its
  window is matched like a shortcut's (new since the launch), and Home closes that window, never the
  person's running browser. Website tiles keep their separate profiles (rule 2).
- **Fullscreen (feature C):** `fullscreen`: `auto` (default) | `sendF11` | `maximiseOnly` | `off`.
- `rows.json`: `{schema, rows: [{id, title, apps: [appId…]}]}`; missing file = one row "Watch" with every app.
- **Lifecycle (Wave 2b):** `keepOpen` (bool, default false: Home hides the app instead of closing it) and
  `startHidden` (bool, default false: start it minimized at sign-in so it is ready). Both are left out of the
  file when false.

## 2. Skin: `crates/core/src/skin.rs`, mirror `launcher/ui/src/core/skin.ts`

- `SkinV1` (`version: 1`): `name`, `shell`, `colors` (11 roles: background, surface, surfaceStrong, text,
  textMuted, accent, onAccent, focus, focusInner, scrim, warning; `#rrggbb[aa]`), `fonts` (body, display:
  bundled open-licensed family names), `textScale` 1.0–2.0, `radii` (tile, card, dock; rem 0–4),
  `wallpaper` (`ref`: `none` (background colour only) | `bundled:<id>` | `pack:<file>` | `user:<file>`, no `..`, `\`, `:` or leading `/`;
  `accent: auto|manual`), `sounds` (off by default), `motion` (focusMs ≤ 150, screenMs ≤ 200,
  focusScale 1.0–1.06, shadows), `shellTokens` (≤ 64, names from the shell's `shell.json`, values a colour or
  a number with `rem`, `%` or `ms`).
- `validate(allowed_shell_tokens)` blocks; `contrast_warnings()` only warns (text 7:1, muted 4.5:1,
  on-accent 4.5:1, focus vs inner ring 3:1).
- **CSS variables** (`css_variables()` / `skinToCssVariables()`, test `css_variable_names`):
  `--color-<role-kebab>`, `--font-body`, `--font-display`, `--text-scale`, `--radius-{tile,card,dock}`
  (rem), `--motion-focus`, `--motion-screen` (ms), `--focus-scale`, `--shadow-opacity-focused` (0/1),
  `--shell-<shell>-<token-kebab>`. The UI multiplies `--text-scale` by `--user-text-scale` (setup screen).
- **Theme codes** (`skin::theme_code`): `TVL1-<base64url(deflate(JSON))>-<crc32 of the JSON, 8 hex>`;
  payload `{skin, packHint?}`; at most 8 192 characters and 32 KiB of JSON; errors `NotACode`,
  `NewerVersion(n)`, `TooLong`, `Damaged`, `InvalidSkin` each with a plain message. Encoding and decoding
  are the theme agent's (`crates/core/src/theme.rs`).
- *Added on slint-rebuild (7 December 2026):* **TVL2 codes** (`crates/core/src/theme/share.rs`), what export now
  writes: `TVL2-` + Crockford base32 in groups of 5 (case, spaces and dashes ignored) of a form byte (0 raw,
  1 deflate), JSON and a big-endian CRC-32. The JSON is `{s: shell, p?: merge patch against the shell's
  default look, o?: shell settings, h?: pack hint}` with field names shortened by a fixed table (keys under
  `shellTokens` keep theirs). TVL1 still reads; a newer version is refused as "made by a newer Tenfoot".
  Import refuses unknown fields, out-of-range values, paths, URLs and damaged codes; colours under the floor
  (text 7:1, labels and on-accent 4.5:1, focus 3:1) are raised, not refused; a `user:` wallpaper becomes the
  shell's own.
- *Changed 9 December 2026 (owner removed Big & Clear, Reactor, Meadow and Marquee; lead's note):* the
  built-in shells are `living-room` (default), `one-row` and `lavender`. A removed shell id
  (`big-clear`, `reactor`, `meadow`, `marquee`; `theme::shells::REMOVED_SHELLS`) is never an error: as
  `activeShell` it reads as `living-room` with its own skin, a saved skin for one reads as the Living
  Room's own skin, and a TVL1 or TVL2 code for one imports as the Living Room's own look with a note
  ("This code was made for a look Tenfoot no longer has ..."). Any other unknown shell in a code is still
  refused.
- *Added on slint-rebuild:* `shell.json` **options** `[{id, name, hint, choices: [[value, label]…]}]`; the
  first choice is the default.
- **Skin delivery:** the daemon sends `skin {shell, skin, safe}` after `ready` and after every theme change
  (`skin: null` = the shell's own default skin; `safe` = safe theme mode). The UI never reads skin files.
- **Wallpaper** (UI): `theme/apply.ts` sets `--wallpaper-image` from the skin's `wallpaper.ref`;
  `bundled:<id>` is the file `themes/default/wallpapers/<id>.{jpg,png,webp}` (any shell's default skin may
  name one), with its licence in `themes/default/wallpapers/LICENSES.md`. Shells draw the wallpaper with
  `background-image: var(--wallpaper-image)` and never resolve references themselves.

- *Added on slint-rebuild (7 December 2026, the visual redesign):* two more colour roles, **selected** and
  **onSelected** (13 in all): the fill and text of a chosen value, never the accent (the accent means focus
  only). Skins without them still load, with a default picked by whether the skin is light or dark; theme codes
  carry them as `se`/`os`. System screens draw in the fixed Neutral palette (`launcher_core::theme::system`),
  borrowing only the skin's accent for the focus ring (`accent_ring`: the text colour when the accent misses 3:1).

## 3. Config folder: `crates/core/src/config.rs`

`%APPDATA%\tv-launcher` (override: `TV_LAUNCHER_CONFIG`): `config.json` (language, defaultBrowser,
youtubeH264, lite, reduceMotion, **textScale** (0.75, 0.85, 1.0, 1.15, 1.25, 1.5, 1.75, 2.0 since slint-rebuild; `snap_text_scale`; the type tokens keep text at the 1x small size below 1), activeShell,
activeSkin, weather place, temperatureUnit, autolaunch, shellMode, adminCodeHash, kioskLock, **firstRunAt**
(Unix seconds the setup wizard first saved), and for Wave 2b **maxBackgroundApps** (2), **nightIdle**
`{enabled: false, afterMinutes: 60, from: "23:00", to: "06:00"}`, **cec** `{enabled: false, adapter:
auto|none, turnTvOn, switchInput, standbyOnExit}`, **ambient** `{slideshow: {enabled, afterMinutes, folder:
null = USB}, visualizer: {enabled}}`, **help** `{repo}`), `apps/`, `rows.json`, `skins/<name>.json`,
`themes/<pack>/`, `icons/{auto,custom}/`, `wallpapers/`, `state.json`, `weather.json`, `logs/`, and:

- `session.json` `{schema: 1, firstUse, shellTrial}`: the session rules' memory (`launcherd/src/session.rs`);
  shell mode is offered in settings only 7 days after `firstUse`.
- `setup.json`: the wizard's progress, any JSON the UI saves (`setup {kind: saveProgress}`); the daemon does
  not read inside it.
- `input.json` `{schema: 1, keyboard: [{vk, ctrl?, alt?, shift?, win?, action|null}], hid: [{page, usage,
  action|null}], gamepad: [{button, action|null}], adminSequence, repeatDelayMs, repeatIntervalMs,
  chordHoldMs}` (`launcherd/src/input/map.rs`): entries override the defaults, `null` switches a key off.
  The input test writes it (`saveInputMap`).
  *Added on slint-rebuild, owner's request (7 December 2026, "Buttons your way"):* the model and its
  rules moved to `launcher_core::buttons` (shared with the UI's Buttons screen; `launcherd/src/input/map.rs`
  only reads and writes the file). Additive fields: `voiceMode` (`tap` (default) | `hold`) and a gamepad
  binding's optional `slot` (0–3: that controller only; absent: every controller). New defaults: the
  browser-search key (VK 0xAA, which Windows makes of HID AC Search) and HID consumer usage 0xCF (Voice
  Command) are `voice`. **Always a way out:** a keyboard's arrows, Enter, Escape and Home (`LOCKED_KEYS`)
  and a controller's D-pad, left stick and Back+Start chord keep their meaning (file entries for locked
  keys are ignored); a button that does Home cannot be given another job; a change that would leave a
  controller without an OK or a Back is refused, and a hand-edited file that does it gets A = OK and
  B = Back back when read.
- `help-token.bin` (Wave 2b): the "call for help" token, encrypted with DPAPI for this Windows account, set
  with `launcherctl help set-token`. Never in `config.json`, never sent to the UI.
- *Added on slint-rebuild, owner's request (7 December 2026):* `config.json` **onScreenKeyboard**
  (`tenfoot` (default) / `system` / `off`: what opens when a field needs text) and **homeWidgets**
  (`{<shell id>: [{widget, slot, on (default true)}]}`, default `{}`; at most 16 shells and 16 widgets
  a shell, ids `a-z 0-9 -` up to 40 characters, each widget once; `clean_home_widgets`). Absent = the
  defaults, so older files read the same. The UI owns what the ids mean (`launcher/slint/src/core/widgets.rs`):
  a shell's slots, and which widget sits where when nothing is stored.
- *Added on slint-rebuild (7 December 2026):* `config.json` **shellSkins** (`{<shell id>: <skin name>}`) and
  **shellOptions** (`{<shell id>: {<option id>: <value>}}`): each shell keeps its own look, settings and
  widgets; switching shells restores them. Absent = the shells' defaults.
- *Added on slint-rebuild, owner's request (7 December 2026):* `config.json` **codeAsks**, what the
  settings code protects: `{settings: true, addingApps: true, wifiChanges: true, look: true, onStartup:
  false}` (`launcher_core::admin::CodeAsks`; a missing field or object reads its default). With no
  `adminCodeHash` nothing asks. `admin::Gate::needs_code` is the one place that decides; turning a switch
  off, changing the code and removing it always ask (the UI keeps the switches behind the code).
- *Added on slint-rebuild, owner's request (7 December 2026, voice to text):* `config.json` **voice**
  `{enabled (default true), microphone?}` (`launcher_core::voice::VoiceSettings`; `microphone` is a capture
  device's name, absent = automatic: a USB microphone first, then the system's default). The speech model is
  `voice/<file>` in the config folder (`launcher_core::voice::MODEL`: a pinned URL, SHA-256 and size); it is
  never bundled and only ever downloaded on request, written as `.part` and renamed only after the size and
  hash match. Nothing downloaded is ever run.
- *Added on slint-rebuild, owner's request (7 December 2026, the signed updater):* `config.json` **updates**
  `{automatic (default false)}` (`launcher_core::config::UpdateSettings`): the check at most once a day.
  *12 December 2026:* a check that failed is tried again after 1 hour, then 2, 4, ... hours (at most a day).
  The updater's own files are not in the config folder but in `%LOCALAPPDATA%\tv-launcher\updates\`
  (`launcherd::update`): the downloaded installer (kept only when its size and SHA-256 are the signed
  manifest's; deleted once the new version has started) and `state.json` `{lastCheck?, failedChecks,
  lastFailure?, pending?: {from, to, rollback}, probationStarts, skip?}` (`update::Record`): an installer run
  not yet confirmed, and the version Tenfoot went back from (the automatic check leaves it alone). `lastCheck`:
  the last check that reached the release. `probationStarts`: starts of the new version with no ready screen
  yet; at the third the daemon goes back to the previous version before anything else. The installer keeps itself and the installer of the version it
  replaced in `<install folder>\versions\Tenfoot-Setup-<x.y.z>.exe`; "go back" runs the newest one older
  than the running version.
- *Added 9 December 2026 (basic now playing, lead-approved):* `config.json` **showNowPlaying** (bool,
  default false): the home screens' now-playing card. While it is off the daemon does not watch the media
  sessions at all. The album art lives in `<config>/cache/now-playing/art-<n>.jpg`
  (`ConfigPaths::now_playing_dir`): one small JPEG (at most 256 pixels, quality 85) at a time, a new
  name for each track, the old one deleted; the UI reads pictures only from there, and only `.jpg`.
  *Changed 9 December 2026 (owner): JPEG instead of PNG (about 157 KB a track as a PNG).*
- `adminCodeHash` is `sha256:<salt hex>:<hex sha256(salt bytes + code)>` (`crates/core/src/admin.rs`);
  codes are exactly 4 digits.

All writes are atomic (`write_json`). Broken app files are reported, never fatal.

## 4. Messages: `crates/core/src/protocol.rs`, mirror `launcher/ui/src/core/protocol.ts`

JSON lines, `type` tag, camelCase. Pipes `\\.\pipe\tv-launcher-ui` and `\\.\pipe\tv-launcher-ctl`; lines
≤ 1 MiB; bad lines are skipped (`launcherd/src/ipc/mod.rs`). `PROTOCOL_VERSION = 1` in `ready`.

| UI → daemon | |
|---|---|
| `ready {protocol, shell}`, `heartbeat {frameMs}` | plan §3.7; heartbeat every 2 s while visible |
| `launch {appId}`, `home`, `running`, `eject {drive}` | plan §3.7 |
| `theme {action: set{skin} / lite{on} / reset / save{skin} / shell{shell} / export / import{code}}` | answered by `skin`, `themeCode` or `themeError` |
| `theme {action: resetShell{shell} / exportFile / codeFiles / importFile{file}}` | *added on slint-rebuild (7 December 2026).* `resetShell` clears that shell's skin, settings and widgets; `exportFile` saves the code to `<config>/theme-codes`; `codeFiles` lists the `.txt` files there (newest first, at most 20, each at most 16 KB; path-like names refused); answered by `themeCodeFiles`, `skin` or `themeError` |
| `theme {action: wallpaper, file?}` | *11 December 2026 (Saturday item 10).* The person's own picture as the background: the daemon checks `file` is a JPG, PNG or WebP picture of at most 40 MB that decodes, copies it into `<config>/wallpapers/<slug>.<ext>`, and saves the active skin with `wallpaper.ref: "user:<slug>.<ext>"`, `accent: auto` and the accent taken from the picture. No `file`: back to the look's own picture and accent. Answered like `save` (`skin`) or `themeError`. Theme codes never carry a `user:` picture. |
| `shellSettings {shell, options}` | *added on slint-rebuild (7 December 2026).* A shell's own settings; saved to `shellOptions`, answered by `shellSettings` |
| `icons {request}` | feature A; `request.action`: describe, browse, preview, set, reset, refresh, background; answered by `icons {reply}` (`reply.kind`: tile, folder, preview, done, failed). Refresh and preview run off the run loop; changes also send `configChanged {what: apps}` |
| `display {textScale?, reduceMotion?, lite?}` | only the fields given change; answered by `display` |
| `weather {action: search{name, country?} / set{place} / unit{unit}}` | search answered by `weatherPlaces` |
| `setup {id, request}` | the wizard; `request.kind` below; answered by `setupReply {id}` |
| `saveApp {app}`, `deleteApp {appId}`, `saveRows {rows}` | the daemon is the only writer of config files |
| `renameApp {appId, name}`, `renameRow {rowId, title}` | *added on slint-rebuild, owner's request (11 December 2026, the tile menu).* The daemon trims the name and writes the app file or `rows.json`; answered by `configChanged`, or a `notice` when refused (empty, over 40 characters, no such app or row) |
| `addRow {title, appId?}`, `removeRow {rowId}`, `moveRow {rowId, by, pastHidden?}`, `moveApp {appId, rowId, index?, by?}` | *added on slint-rebuild (11 December 2026, rows your way, like Projectivy).* The daemon edits `rows.json`: `addRow` appends a row whose ID comes from the title (made unique) and, with `appId`, moves that tile into it; `removeRow` keeps the row's apps at the end of the first row left and refuses the last row; `moveRow` moves one place up (`by` < 0) or down; with `pastHidden: true` (a tile's menu from home) it moves past the next row home shows, stepping over rows with no app that loads, and is refused at the last shown row; `moveApp` puts the tile in `rowId` at `index` (the end when absent; within its own row it reorders). With `by` (-1 or 1, *review fix 11 December 2026*) `moveApp` is relative instead: the daemon moves the tile past the next tile in its saved row whose app file loads (IDs without a loadable file stay where they are) and refuses at either end; `index` is then unused. Older messages without `by` or `pastHidden` work as before. The UI says a move is done only after `configChanged`, and shows the refusing `notice` otherwise. Answered by `configChanged {what: "rows"}`, or a `notice` when refused |
| `setRowOrder {rowId, order: "own" \| "mostUsed"}` | *added on slint-rebuild (11 December 2026, order by use).* The daemon saves the row's `order` in `rows.json` (absent = `own`, so older files read as before). The daemon also counts every app start that worked in `launches.json` (`{schema, counts: {appId: n}}`, the config folder only, never sent anywhere; a missing file starts empty, but a file that does not read is logged and left as it is, and starts are not counted until it reads again); the UI reads it read-only and shows a `mostUsed` row most opened first (a stable sort: ties and apps never opened keep their own order), re-sorting only when home starts again from its first item (Home, or back from an app without a tile to return to), never while the person moves through a row. Answered by `configChanged {what: "rows"}`, or a `notice` for an unknown row |
| `recentRow {on}` | *added on slint-rebuild (11 December 2026, the Recently used row).* The daemon saves `recentlyUsed` in `rows.json` (written only when on; absent = off). `launches.json` also keeps `recent`, the last 16 apps opened, newest first (an app opened again moves to the front; absent in older files = none). When on, the UI shows a "Recently used" row first at home with the last 8 of them that still have a tile; it is not a row of `rows.json` (not renamed, moved or removed) and re-sorts only when home starts again, like `mostUsed`. Answered by `configChanged {what: "rows"}` |
| `autolaunch {action: status / enable / disable / openSignInSettings}` | feature B |
| `shellMode {action: status / selfCheck / enable / confirm / disable}` | feature D |
| `exitToDesktop` | Close Tenfoot for this session (window ends, taskbar back) |
| `goToDesktop`, `screenMode {mode: sharedPc / tvBox}` | *added on slint-rebuild, owner's request (11 December 2026, Saturday list items 1 to 3).* `goToDesktop`: Tenfoot steps aside without closing (its window is minimised; Home or the desktop key brings it back; ignored in TV-only mode and away from home). `screenMode` saves `config.json` `screenMode` and is answered by `uiSettings`. **Shared PC** (the default, also when unset): another program in front at home or over an app means Tenfoot stepped aside; **TV box**: other windows are pushed back unless the person switched on purpose (Alt+Tab, the desktop key). While aside the watchdog rests (no push-back, no heartbeat restart) and the input context is `desktop` (only Home and the desktop key count) |
| `update {action: status / check / install / rollback / settings{automatic}}` | *added on slint-rebuild, owner's request (7 December 2026, "Windows updater, signed"; replaces the bare `update`).* `check` fetches the signed manifest of `releases/latest` and downloads a newer installer in a background job; `install` runs it only at home with no app open (else `waiting` until then) and the daemon leaves; `rollback` runs the kept previous installer (at home, no app open); `settings` saves `updates.automatic`. Answered by `updateStatus`; a refusal is also a `notice` |
| *Wave 2b:* `closeApp {appId}` | close for real, also an app kept in the background |
| *Wave 2b:* `media {action: playPause / play / pause / next / previous / seek{ms} / stop}`, `audioLevels {on}` | *`media` built 9 December 2026 (basic now playing):* the now-playing card's buttons send `playPause`, `next` and `previous` to the current media session; ignored while `showNowPlaying` is off; `seek` is refused (logged). No answer: the next `nowPlaying` shows the result |
| *Wave 2b:* `radio {action: search{query?, country?, tag?} / play{stationUuid} / stop / favourite{stationUuid, on}}` | Radio Browser |
| *Wave 2b:* `catalog {action: categories / search{query, category?} / add{entryId, rowId} / install{entryId}}` | the app finder. *Built on slint-rebuild (the app library):* the list is `resources/catalog.json` (`launcher_core::catalog`: `{schema: 1, categories: [name], entries: [CatalogEntry]}`, an entry's `category` is one of the names); `search` runs as a job (it may list Store apps once), `add` writes the tile at once, `install` always fails ("Tenfoot does not install apps yet") |
| `installedApps` | *added on slint-rebuild (the app library).* Lists the shortcuts and Store apps already on this PC, read only, as a job; answered by `installedApps` |
| `addApp {app, rowId?}` | *added on slint-rebuild (the app library).* A new tile: the daemon picks a free ID from `app.id` (an existing app is never overwritten; `news-2`) and puts it at the end of `rowId` (the first row when absent or unknown); answered by `appAdded` and `configChanged {what: apps}` |
| *Wave 2b:* `callForHelp {note?}` | answered by `helpSent {url}` or `helpFailed {message}` |
| `uiSettings {onScreenKeyboard?, homeWidgets?, codeAsks?, showNowPlaying?}` | *added on slint-rebuild, owner's request (7 December 2026); `codeAsks` the same day; `showNowPlaying` 9 December 2026 (lead-approved).* Only the fields given change; `homeWidgets` replaces the lists of the shells it names. Saved to `config.json`, answered by `uiSettings` (and `configChanged {what: config}`) |
| `buttons {action: get / set{device, button, to} / reset{device?} / voiceMode{mode} / holdForHome{on}}` | *`holdForHome` 11 December 2026 (Saturday item 8): input.json `holdForHome` (default on): Esc held a second, or a controller's Back held a second, goes home; a short press stays with the app.* *added on slint-rebuild, owner's request (7 December 2026).* The Buttons screen. `device`: `keyboard`, `xinput-<n>` or `xinput` (every controller); `button`: a `rawPress` button text; `to`: an action or `null` (off). Refusals follow `InputFile::assign`. Answered by `buttons`, and `inputMap` when the keys the UI must leave alone changed |
| `voice {action: status / start / stop / cancel / download / settings{enabled?, microphone?}}` | *added on slint-rebuild, owner's request (7 December 2026, voice to text).* The daemon owns the microphone (rule 1). `start` opens it (tap mode: it closes after a pause, 6 s of nothing or 15 s; it never stays open otherwise), `stop` closes it and recognizes what was said, `cancel` closes it and drops the sound. `settings`: `microphone: ""` is automatic. Answered by `voice {state}` and `voiceStatus`. The voice button (`input {action: voice / voiceEnd}`) does the same on Home without the UI asking; `voiceEnd` stops in hold mode |
| `systemKeyboard {show}` | *added on slint-rebuild, owner's request (7 December 2026).* The `system` keyboard choice: show (or hide) the Windows touch keyboard while a field takes text. Runs as a background job through `SystemKeyboard`; a failure is a `notice` |
| `wifi {action: scan / connect{ssid, password?} / forget{ssid} / disconnect}` | *added on slint-rebuild, owner's request (7 December 2026).* The network screen. `scan` is answered by `wifiNetworks`, the others by `wifiResult` (plus `network` and `wifiNetworks` when something changed). Runs as a background job, one request at a time (`launcherd/src/network.rs`) |

| Daemon → UI | |
|---|---|
| `state {state: {name: booting / home / launching{appId} / app{appIds} / returning}}` | |
| `input {action}` | actions: up, down, left, right, ok, back, home, menu, **rowPrev, rowNext**, playPause, stop, fastForward, rewind, volumeUp, volumeDown, mute, digit0–9; *added on slint-rebuild:* **voice** (the voice button pressed) and **voiceEnd** (let go, only with `voiceMode: hold`), sent only while the launcher is in front; *11 December 2026:* **desktop** (Ctrl+Alt+D by default; handled by the daemon, never sent to the UI); the daemon also starts and stops listening on them (`voice` below) |
| `usb`, `running {appIds, background}`, `appExited`, `launchFailed {appId, message}`, `configChanged {what}`, `themeReset` | `background`: apps kept open behind Home (Wave 2b; empty until then). *12 December 2026:* `running` is sent after `ready`, when asked, and whenever the set of running apps changes (an app starts, ends or is closed), so "Still open" stays true; `appIds` is sorted |
| `autolaunch {status}`, `shellMode {status: off / pendingConfirm{secondsLeft, method} / on{method}}`, `selfCheck {items}`, `adminMenu` | features B, D |
| `notice {message}` | a plain sentence for a short on-screen notice (a failed save, "not built yet") |
| `icons {reply}`, `skin {shell, skin, safe}`, `themeCode {code}`, `themeError {message}` | |
| `display {textScale, reduceMotion, lite}` | after `ready` and after every change |
| `weatherPlaces {places: [{name, region?, country, latitude, longitude}]}` | |
| `setupReply {id, ok, result?, message?}`, `setupEvent {event}` | `result` is present (maybe `null`) when `ok`; `message` otherwise |
| *Wave 2b:* `nowPlaying {session: {app?, title?, artist?, playing, canSeek, positionMs?, durationMs?} or null}`, `volume {level 0–100, muted}`, `audioLevels {bands: 16 × 0–255}` (≤ 30/s, only while asked) | *`nowPlaying` built 9 December 2026 (basic now playing, lead-approved additions):* the session gained `source?` (the player's app id, `Spotify.exe`), `album?`, `art?` (the album art's path in `<config>/cache/now-playing/`) and `canPlayPause`, `canNext`, `canPrevious` (absent = false). Sent only while `showNowPlaying` is on, when what the card shows changed, and again after `ready` (*12 December 2026:* always after `ready`, `null` too, so a UI that starts again never keeps an old song); `null` when nothing plays (stopped, closed, no title) and when the setting is turned off. *11 December 2026 (the song's position):* `positionMs?` and `durationMs?` are filled from the session's timeline, and `positionAt?` (unix ms: when the player last set the position) is added; all three only when the track has a length, absent otherwise, and an older message without them still parses. While `playing`, the screen counts on from `positionAt`, never past `durationMs`. A timeline change sends a new message |
| *Wave 2b:* `radio {reply: results{stations} / state{station, playing} / failed{message}}`, `catalog {reply: categories / results{entries} / progress{entryId, stage, message} / done{entryId, appId?} / failed}`, `helpSent {url}`, `helpFailed {message}` | *Added on slint-rebuild:* `results` also carries `installed` (the Windows-app entries found on this PC; absent = none). `CatalogEntry` gained optional `paths` (usual install paths with `%VARIABLES%`, first existing one used), `args`, `storeApp` (an application user model ID), `fullscreen` and `keywords` |
| `installedApps {apps: [{name, kind: shortcut / storeApp, target}], message?}` | *added on slint-rebuild.* Sorted by name, one per name, uninstallers and help links left out (shortcuts only, by name: `catalog::is_helper_shortcut`; Store apps are never left out, 9 December 2026); `target` is the `.lnk`/`.url` path or the AUMID; `message` when part of the list could not be read |
| `appAdded {ok, appId?, message}` | *added on slint-rebuild.* The answer to `addApp`; `message` is a plain sentence ("News is on the home screen now.") |
| `network {status: {kind: wired / wifi / none, internet, ssid?, signal? 0–100, wifiAdapter}}` | *added on slint-rebuild, owner's request.* After `ready` (once the daemon has looked) and whenever it changes; the watcher reads it every 5 s, so at most one change in 5 s. `signal_bars()` turns the signal into 0–4 bars |
| `wifiNetworks {networks: [{ssid, signal, secure, known, connected}]}`, `wifiResult {ok, message}` | *added on slint-rebuild, owner's request.* One entry per name, strongest first; `message` is a plain sentence ("Connected to Home-5G.", "The password is not right. Try again.") |
| `buttons {file, ok, message?}` | *added on slint-rebuild, owner's request (7 December 2026).* The answer to every `buttons` request: `file` is `input.json` as it now is (the defaults, with `message`, when the file could not be used); `ok: false` with `message` when a change was refused or not saved |
| `uiSettings {onScreenKeyboard, homeWidgets, codeAsks, showNowPlaying, screenMode?}` | *added on slint-rebuild, owner's request (7 December 2026); `showNowPlaying` 9 December 2026; `screenMode` 11 December 2026 (absent: not chosen yet, Shared PC).* After `ready` and after every `uiSettings` change; always every field (`codeAsks` or `showNowPlaying` missing from an older daemon: the defaults) |
| `shellSettings {options, skins}` | *added on slint-rebuild (7 December 2026).* After `ready` and after every theme change |
| `voice {state: {kind: idle / listening{hold} / recognizing / heard{text} / failed{message}}}` | *added on slint-rebuild, owner's request (7 December 2026).* While `listening` the UI shows "Listening…" on every screen (the microphone is open only then). `heard.text` is what was said, as recognized; the UI decides what it does (a focused text field gets it, otherwise `launcher_core::voice::interpret`). `failed.message` is a plain sentence (no microphone, no model, voice off, nothing heard) |
| `voiceStatus {status: {enabled, engine, model: missing / downloading{percent} / ready / failed{message}, modelMb, microphones: [{id, name, usb}], microphone?, listeningWith?}}` | *added on slint-rebuild, owner's request (7 December 2026).* After `ready`, after every `voice {action: status / settings / download}` and during a download (every 2 %). `engine: false`: this build has no recognizer (`launcherd` feature `voice`) |
| `themeCodeFiles {folder, files, saved?}` | *added on slint-rebuild (7 December 2026).* The theme-code folder's files; `saved` names the file `exportFile` wrote |
| `updateStatus {status: {current, previous?, automatic, lastCheck?, canUpdate, notes?, updatedFrom?, state: {kind: idle / checking / upToDate / downloading{version, percent} / ready{version} / waiting{version} / installing{version} / rollingBack{version} / failed{message}}}}` | *added on slint-rebuild, owner's request (7 December 2026).* After `ready`, after every `update` request and at every change (the download at most every 5 %). `previous`: the version "Go back" installs, when one is kept. `canUpdate: false`: a build without the release key (it never updates). `failed.message` is a plain sentence; a failed automatic check is only this status, no notice. *Added 11 December 2026 ("What's new"):* `notes`: what the version on offer brings, as plain lines with `\n` between them, from the signed manifest's optional `notes` (only while `ready`, `waiting` or `installing`); `updatedFrom`: this start follows an update from that version (until the daemon starts again). Both are left out when empty, so older UIs and daemons still read each other |

**Setup requests** (`setup {id, request}`, `request.kind`; the `result` of `setupReply`):

| kind | result |
|---|---|
| `loadProgress` / `saveProgress {progress}` | the saved JSON or `null` / `null` (`setup.json`; the first save sets `firstRunAt`) |
| `setAdminCode {code}` | `null`; refused unless 4 digits; then `configChanged {what: config}` (slint-rebuild) |
| `clearAdminCode` | *added on slint-rebuild:* `null`; `adminCodeHash` becomes null (nothing asks); then `configChanged {what: config}`. The UI asks for the code first |
| `systemCheck` | `[ComponentStatus {id, present, detail?, path?, downloadMb?, installers}]` from `setup/Test-Components.ps1`; ids `browser, stremioService, mpv, vacuumTube, backWhenTv, graphicsDriver` |
| `install {installer}` | `InstallResult {ok, message}`; installers `brave, chrome, stremioService, mpv, vacuumTube, backWhenTv` → `setup/Install-<X>.ps1` (Brave and Chrome: `Install-Browser.ps1 -Browser <name>`); progress as `setupEvent {kind: installProgress, installer, stage: downloading/checking/installing/done/failed, message}` from the script's `STAGE: <stage>` and info lines (`scripts/setup/SetupCommon.psm1`); the last `RESULT: <json>` line is the result |
| `openDriverHelp` | `null` (`Get-GraphicsDriverHelp.ps1 -Open`) |
| `inputDevices` | `[InputDevice {id: keyboard / xinput-0…3 / mouse, kind: remote/gamepad/mouse, name}]` |
| `inputTest {on}` | `null`; while on, every press is also sent as `setupEvent {kind: rawPress, press: {deviceId, button, action?}}` and Home and the admin sequence stay active. `button` is opaque: give it back unchanged (`key:<vk>`, `hid:<page>:<usage>`, gamepad button names). *Added on slint-rebuild:* `press.released: true` when a button is let go (keys, remote buttons after an all-zero report, gamepad buttons); absent for a press |
| `saveInputMap {deviceId, map: {up…home: button}}` | `null`; writes `input.json` |
| `weatherCountries` / `weatherPlaces {country, name?}` / `setWeatherPlace {place}` | `[{code, name}]` / `[Place]` (towns of the country without typing) / `null` |
| `setLook {shell, textScale}` | `null`; also sends `skin` and `display` |
| `tvAccount {action: status / openSettings}` | `{exists, name?}` / `null` |
| `selfTest {appId}` | `{appId, ok, message}` after the app opened and came back (≤ 60 s) |
| `jellyfinDiscover` | `[{name, address}]`: UDP broadcast `who is JellyfinServer?` to port 7359, replies `{Address, Id, Name}` for 2 s, duplicates by `Id` removed |
| `jellyfinCheck {address}` | `{ok: true, server: {name, address}}` or `{ok: false, message}`: `GET <address>/System/Info/Public` (`ServerName`), 5 s, `http://` added when missing |

Scripts run through Windows PowerShell 5.1, hidden, `-NoProfile -NonInteractive -ExecutionPolicy Bypass
-File` (`launcherd/src/platform/windows/scripts.rs`), behind the `setup::Scripts` trait (`FakeScripts` in
tests; tests never run an installer). The folder is found by `setup::find_scripts_dir` (next to
`launcherd.exe`, or the repository's `scripts/setup/`).

**One sound at a time (Wave 2b):** the daemon, not the UI, owns it: radio, the visualiser's audio and any
app's media session are never heard together. Starting one pauses (media) or stops (radio) the other.

**Run-loop seam** (`launcherd/src/ipc/mod.rs`): the pipe servers send `Incoming` (`UiConnected`, `Ui(msg)`,
`UiDisconnected`, `Ctl {request, reply}`, `Input(Action)` from the input reader, *added on slint-rebuild:*
`Voice(VoiceEvent)` from the listener, recognition and download threads (`launcherd/src/voice`), `AdminMenu` after the admin
sequence, `RawPress` during the input test, `JobDone {messages, changed, rescanBrowsers}` from background
jobs) on one `mpsc` channel to the run loop, which writes to the UI through `UiOutbox`
(`Sender<DaemonMessage>`). The input reader reads the context (home or app, test on/off) through
`InputShared`; in an app only Home (and volume, Wave 2b) is acted on.

The UI program is `tenfoot.exe` (`supervisor::UI_EXE`); `launcherd --setup` starts it with `--setup` (the
wizard).

`launcherctl` ↔ daemon: `CtlRequest` (`status`, `inject {action}`, `launch {appId}`, `reload {what}`, *added on
slint-rebuild:* `update {action}` (as above; `CtlResponse.update` carries the `UpdateStatus`),
`autolaunch`, `shellMode`, *Wave 2b:* `cec {action: status / on / standby}`) → `CtlResponse {ok, message?,
status?: DaemonStatus}`. `DaemonStatus` (state, foreground, running, background, uiFailures, safeTheme,
autolaunch, shellMode, and *added on slint-rebuild, owner's request:* network) is what the verification skill reads.

## 5. Browsers: `crates/core/src/browsers.rs`

`BrowserBackend` trait, one implementation per engine (`Chromium(Edge|Chrome|Brave)`, `Firefox`);
`H264Method` (`none`, `firefoxPrefs`, `braveExtension`, `tvUserAgent`). The trials pick the defaults in
`config.json` (`defaultBrowser`, `youtubeH264`); nothing else changes when they do. Fullscreen `auto` for a
browser = `--app` + `--start-fullscreen`; profiles `profiles/<id or shared name>-<engine>`.

## 6. UI: shells, data, focus (`launcher/ui/src`)

- **Shell module** `shells/<id>/`: `index.ts` exports a `ShellManifest` (`shells/types.ts`: id, name,
  description, `Home`, optional `Startup`, `defaultSkin` from `skin.json`, `tokens` from `shell.json`,
  `liteFallback`, `preview`). Structural sizes go in `shells/<id>/theme/tokens.css` as `--shell-<id>-*`.
  `shells/registry.ts` lists shells (lead-owned).
- **Data:** shells read only through `core/data/hooks.ts`: `useRows()`, `useWeather()`, `useStatus()`,
  `useNowPlaying()`, `useSession()`, `useDisplay()`, `useNotice()`, `useClock()` (once a minute, stopped
  while hidden). Shapes in `core/data/types.ts` (`Tile` icons are already resolved: `image | monogram |
  symbol`; `Weather` has 5 days and an `attribution` the shell must show). Shells start nothing: they call
  `openTile(tile)` (`core/actions.ts`).
- **Focus and input (`core/focus.tsx`, `core/input.ts`, `core/core.css`):** a shell marks items with
  `useFocusable(id, onSelect, autoFocus)` and spreads `props` on the element. The core owns: arrow keys
  (geometric, `core/navigation.ts`), OK, Back, Home (caught on window in the capture phase, so no shell can
  intercept it), rowPrev/rowNext, daemon `input` messages, mouse hover = focus, click = open, right-click =
  Back, wheel = rows, touch swipe = move, the on-screen Home button while a mouse is in use, and **one item
  always focused**. The focus ring and the Lite-mode limits are `!important` in `core.css`.
  Also exported by `core/focus.tsx`: `focusItem(id)` (move the focus to an item on screen, e.g. a new
  view's first choice; false when it is not there), `useBackHandler(fn, active = true)` (a sub-screen takes
  Back while `active`, the most deeply nested first; Home is never affected; keep a visible Back button
  too) and `ACTION_EVENT` (`"tvl-action"`, the window event that carries the actions the daemon forwards).
  `core/input.ts` `setRemappedKeys(vks)` is fed from the daemon's `inputMap` message: those keys are left
  to the daemon's remapping.
- **Text size:** `useDisplay().textScaleTotal` is the device's `textScale` times the skin's own
  `textScale`; use it, not either one alone, to size anything computed in script.
- **Display:** `?shell=`, `?lite=1`, `?reduceMotion=1`, `?text=1.5` in the preview; `<html data-mode=lite|full
  data-motion data-pointer data-shell>`.
- **Contract test:** `scripts/shell-contract.mjs` (run by `npm run shots`) on every shell in full and Lite
  mode: every item reachable by arrows, exactly one item focused after every key, ring ≥ 4 px on the
  focused item, Home goes to the first item and sends `home`, no label clips at 1.5× text, Lite animates
  only transform/opacity, mouse hover/Home button/wheel behave.

## 7. Session state machine and watchdog: `crates/launcherd/src/state.rs`, `watchdog.rs`

- `Session::handle(Event, now) -> Vec<Effect>`, pure. Events: `Tick`, `UiReady`, `UiFailed`,
  `LaunchRequested`, `AppWindowAppeared`, `HomePressed`, `HidePressed`, `ClosePressed`, `AppExited`,
  `AppsGone`. Effects: `RestartUi {after_ms, safe_theme}`, `ThemeReset`, `Spawn`, `HideUi`, `ShowUi`,
  `RaiseUi`, `RequestClose`, `KillTree`, `HideApps`, `Notify`, `LaunchFailed`. *Wave 2b:* `HidePressed`
  (Home on a `keepOpen` app) will give `HideApps` and keep the app in `background` (at most
  `maxBackgroundApps`, the oldest closed first); until then both act as `HomePressed`.
- `AppExited` is raised only once the app's main process has ended **and** its main window is gone (a
  launcher stub that exits while its window lives on is not an exit). Timeouts: boot 15 s, launch 20 s, close grace 3 s; backoff 1, 2, 4 …
  60 s; safe theme after 3 failures in a row; the count resets after 60 s of a ready UI. One app at a time.
- `Watchdog::check(&Snapshot, Phase) -> Vec<Action>`, every 500 ms. `Snapshot` lists UI processes, every
  non-hidden top-level window (minimized included), the foreground window, app tree PIDs and the last
  heartbeat. Rules 1, 2, 3, 6 here; 4 and 5 in the state machine. Exceptions never touched:
  `DEFAULT_EXCEPTIONS` (Task Manager, sign-in, UAC, on-screen keyboard, the daemon itself).

## 8. Platform traits: `crates/launcherd/src/platform/mod.rs`

`WindowSystem` (windows, foreground, raise, minimize, close, set_visible), `FullscreenControl`
(tv_monitor, window_rect, is_fullscreen, make_borderless_fullscreen, maximise, send_f11,
set_taskbar_hidden), `AppProcesses` (spawn, pids, exit_code, kill_tree, running; `pids` includes the
browser processes that use the app's profile folder and processes a Store app activated, not only the
spawned tree), `SessionControl`
(autolaunch, enable/disable_autolaunch, open_sign_in_settings, facts, shell, set_shell). Fakes in
`platform/fake/` record every call. Windows code: one file per owner (`windows/window_list.rs`,
`processes.rs`, `fullscreen.rs` | `session.rs`). Shell method (`winlogonUser` | `shellLauncher`) sits
behind `SessionControl`, so the Windows edition decision changes no other code. Other seams:
`setup::Scripts` (PowerShell runner and "open this page"), `jellyfin::Network` (UDP broadcast, HTTP GET),
`weather::http_get`. Unsafe code lives only in `platform/windows/` (`process.rs`: single instance, parent
console).

*Added on slint-rebuild, owner's request (7 December 2026):* `NetworkControl` (status, scan, networks,
connect, forget, disconnect, missing; `Send + Sync`, `&self`, called only off the run loop) with
`WifiError` (`NoAdapter`, `ServiceMissing`, `RadioOff`, `NotFound`, `NeedsPassword`, `WrongPassword`,
`TimedOut`, `Unsupported`, `Failed`). `NoNetworkControl` stands in by default, `fake/network.rs`
(`FakeNetwork`) records every call, and `windows/network.rs` (`WinNetwork`) uses `GetAdaptersAddresses`, the
Network List Manager and the WLAN API (`wlanapi.dll` loaded at run time). Plugged in through
`Hooks::network` and `Services::wifi`; `launcherctl network status` and `wifi scan` (read only) are in
`cli/network.rs`.

*Added on slint-rebuild (the app library, 7 December 2026):* `AppScan` (`installed` (slow, off the run loop
only), `find_program(paths)` and `known_store_app(aumid)` (quick); `Send + Sync`). Read only: nothing is
written, installed or started. `NoAppScan` stands in by default, `fake/apps.rs` (`FakeAppScan`) is
scripted, and `windows/apps.rs` (`WinAppScan`) walks the Start menu and desktop folders for `.lnk`/`.url`
and lists Store apps with `Get-StartApps` (or `shell:AppsFolder`) in a hidden Windows PowerShell. Plugged in
through `Hooks::apps` and `Services::apps`.

*Added on slint-rebuild, owner's request (7 December 2026, the signed updater):* in `launcherd::update`,
`Fetch` (a GET with a byte limit; `http::UreqFetch`: HTTPS only, the Windows certificate store; `fake::FakeRelease`
serves a release from memory) and `RunInstaller` (`windows/installer.rs` `WinInstaller`: `<installer> /S /UPDATE
/D=<install folder>`, detached; refuses in `TV_LAUNCHER_LAPTOP_TEST` and outside a `...\Tenfoot` folder;
`fake::FakeInstaller` records). Plugged in through `Hooks::installer` and `Services::update`
(`UpdateServices`: fetch, runner, the release key text, the repository, this version, the downloads and install
folders, a Unix clock). The public key is `launcherd/src/update/release-key.pub`; `build.rs` refuses the
placeholder when `TENFOOT_RELEASE=1`.

*Added on slint-rebuild, owner's request (7 December 2026):* `SystemKeyboard` (show, hide; `Send + Sync`,
called only off the run loop, errors are plain sentences). `NoSystemKeyboard` stands in by default (show
fails with a sentence), `fake/keyboard.rs` (`FakeSystemKeyboard`) records every call, and
`windows/keyboard.rs` (`WinSystemKeyboard`) starts `TabTip.exe`, or `osk.exe` when it is missing (no
unsafe code; with `TV_LAUNCHER_LAPTOP_TEST` set it only logs). Plugged in through `Hooks::keyboard` and
`Services::keyboard`.

*Added 9 December 2026 (basic now playing, lead-approved):* `MediaSessions` (`watch(changed)` (`Err` when
the system gives no events), `unwatch`, `current() -> Option<MediaSnapshot>`, `thumbnail()`,
`control(MediaRequest)`; `Send + Sync`, called only from the now-playing worker thread, never the run
loop). `MediaSnapshot {source, title, artist, album, state: playing / paused / stopped, canPlayPause,
canNext, canPrevious, canSeek}`; `MediaChanged` is the callback the platform calls on any change.
`NoMediaSessions` stands in by default (nothing plays), `fake/media.rs` (`FakeMediaSessions`) is scripted,
and `windows/media.rs` (`WinMediaSessions`) uses `GlobalSystemMediaTransportControlsSessionManager`
through WinRT (the `windows` crate). The worker (`launcherd::media`) is plugged in through
`Hooks::media` and reached through `Services::media` (`MediaLink`: `show`, `atHome`, `control`).

## 9. `launcherctl`: `crates/launcherd/src/cli/`

`mod.rs` routes only; each group (`apps`, `icons`, `theme`, `session` = autolaunch + shell, `daemon` =
status/inject/launch/weather/doctor) is one file with one owner, exposing `HELP` and `run(args)`. Commands
that change config files (`theme`, `icons`, `apps`) tell a running daemon with `reload {what}`, which
sends `configChanged` (and `skin`/`display`) to the UI. *Wave 2b:* `help set-token` and `cec`.
*Added on slint-rebuild (7 December 2026):* `theme reset-shell <id>`. *Added on slint-rebuild (the updater):*
`update status | check | install | rollback | auto on|off` (through the daemon; `check` follows the check until it
is over) and `update verify <folder> [--key <minisign.pub>]` (offline: a release folder's signature, size and
SHA-256, before it is published).
