# Status: what has been done and what is left (6 December 2026)

## Slint rebuild (branch `slint-rebuild`, owner's gaming PC; `docs/handoff/slint-rebuild.md`)

Not merged into `main` until the gate passes (Wyse test, Slint licence answer, screen readers).

- **Review of the updater, shell mode, Wi-Fi and the app files (12 December 2026).**
  - **Updates:**
    - The installer download has a time limit per read (a stall), not a total of 60 s, so a slow
      but steady connection can finish it. The manifest and its signature keep a total budget.
    - A new version whose daemon dies or hangs before its screen is ever ready goes back to the
      previous version at its third start, before anything else (`probationStarts` in `state.json`).
    - A failed check (offline, a broken download) is tried again after 1, 2, 4, ... hours instead of
      a day. `launcherctl update check` fails when the download is still going after 15 minutes.
  - **Shell mode:**
    - The trial is saved to `session.json` before the shell value is written. A crash, a power cut
      or a closed `launcherctl` console during the 30-second question now leads to the sign-in
      question (and Explorer coming back when nobody answers), never to a shell that was never
      confirmed. When `session.json` cannot be saved, shell mode is not turned on.
    - The self-check no longer asks for WebView2: the Slint screen does not use it. The setup
      wizard's own WebView2 line (`launcher/slint`) is left to the UI side.
  - **App files:** an app ID from the UI pipe or `launcherctl` that is not a valid ID (`../config`)
    is refused before any file is touched (remove, rename, `apps fullscreen`).
  - **Saving:** every JSON file is written to disk (`sync_all`) before it replaces the old one.
  - **Wi-Fi:** a network whose name is not UTF-8 is joined with its own bytes, and WPA2 with TKIP
    is joined as TKIP. Needs device test (an older router).
  - **Known, not changed:** a shared browser profile and an app with the same ID as its name use the
    same profile folder (`netflix-<browser>`); renaming the folders would sign everyone out, so it
    waits for the owner. Profile folders stay when their tile is removed.
- **Review of the untouched areas, UI part (12 December 2026).**
  - Setup and This computer no longer list or offer WebView2: the Slint screen does not use it, so a
    Tiny10 PC need not install it (`webview2_is_never_shown_or_added`). The daemon's shell-mode check
    is a separate fix.
  - A forecast kept while the TV was offline starts at today: past days are not shown, and the summary's
    high and low are today's only (`forecast_day_tests`).
  - One weather refresh at a time: start-up asks from several places, and two refreshes raced on
    weather.json's temporary file (`a_second_refresh_waits_for_the_first`).

- **Second review of the fixes (12 December 2026).**
  - **Running apps:**
    - The daemon works out the running apps once per tick.
    - Browser apps share one process snapshot per look. An app whose browser was closed is not
      looked for again, so an idle home takes no repeated snapshots.
    - The list counts what `app_alive` counts: an app that handed over outside its tree (Spotify
      from the Store) stays "Still open" while its window is open.
    - The UI keeps the daemon's last list and applies it after every reload of the rows, also to a
      tile that comes back. A dropped link clears it.
  - **Tile menu:**
    - Remove in Tiles waits until the tile has gone, and Rename until the tile shows the new name.
      Another change to the app files (a picture fetched for another tile) is not their answer.
    - Offline, where the sample tiles never change, the file's answer alone counts.
  - **Removing an app:** writes `rows.json` before deleting the app file. A refused write leaves
    the app where it was.
  - **Colours:**
    - The tile colour picker and plain tiles read the skin's colours, not the system palette that is
      on while a settings screen shows. The picker's verdict is the tile as home draws it.
  - **Icon plates:**
    - A bare glyph's plate is judged by its darker and lighter inks (a tenth and nine tenths up its
      lightness), not their mean, in every state the tile is drawn in.
  - **Known, not fixed:** two website apps that share one browser profile (`ProfileMode::Shared`)
    are both "Still open" while either runs.
  - **Needs device test:** the snapshot savings on the Wyse.
  - **Tests:**
    - `run_loop` `a_tick_asks_once_which_apps_run` and
      `an_app_that_hands_over_outside_its_tree_stays_running`;
    - `processes` `closed_browser_apps_cost_no_snapshots_at_home`;
    - `registry` `an_app_stays_when_its_rows_cannot_be_written`;
    - `guide` `still_open_follows_the_daemons_list_not_the_old_tiles` and
      `a_removal_is_said_when_the_tile_has_gone`;
    - the picker test compares with home;
    - `tile_icons` and `picture` cover two-ink logos and faded tiles.
- **Review fixes, daemon side (12 December 2026).** The running apps are said whenever they change
  (an app starts, ends or is closed), not only after `ready`, so "Still open" stays true; a new UI
  always hears `nowPlaying`, `null` too, so an old song card never stays. Adding or removing an app
  checks the changed `rows.json` before the app file is written or deleted (both change, or
  neither), and the first app in a file with no rows keeps its Recently used choice. In the laptop
  test, raising a window never attaches to another program's input queue. Tests: `run_loop`
  `the_running_apps_are_said_whenever_they_change`, `a_new_ui_is_told_when_nothing_plays`;
  `registry` `a_rows_json_that_would_not_save_stops_the_change_first`,
  `a_first_row_keeps_the_files_other_choices`; `window_list`
  `the_laptop_test_never_attaches_to_another_programs_input`. Needs device test: "Still open" after
  an app closes itself.
- **Nothing runs when nothing changes, daemon messages (12 December 2026, code-quality review #13):**
  the UI rebuilds the screens' data once per daemon message and only when what they show changed
  (`app/daemon.rs`). A repeated `nowPlaying` does nothing at all; one that only moves the song's
  position updates the position the progress line counts from and nothing else (no rebuild, no new
  look at the focusable items); a repeated `display`, `running` or `shellSettings` changes nothing.
  Test: `tests/rebuilds.rs` (counts rebuilds and looks; failed on the old handler). **Needs device
  test:** CPU on the Wyse with music playing while home is in front, before and after.
- **Design audit fixes, Settings and Tiles (12 December 2026):**
  - *Chosen stands out from the rest:* the system screens' chosen fill is a step lighter (#44505f, was
    #3a4352; light text on it 7.4:1, about 2:1 to both surfaces), and the check mark is three quarters
    of the label size (was 0.6).
  - *The rail on the list of sections marks nothing* (it said "General, you are here" while General had
    the focus on the overview); in a section, that section is marked as before (`a11y_screens`).
  - *One Back on Tiles:* no Back inside the tile menu, the row view, Move, the pictures, the folder or
    the colours; the page's Back at the top steps back one view, as the remote's Back does, and leaves
    on the list of tiles (`tile_menu`). The crop's "Choose a different one" stays.
  - *Tile colour cards* have one width (`IconsTokens.colour-card`), so the rows line up; the words wrap.
  - *General:* "Browser full screen" and "Largest window" instead of "Press F11" and "Make it big"; the
    town field shows "For example, Leeds"; "Find this place" is a button under the field.
  - *Not done, the design direction says otherwise* (`docs/handoff/visual-redesign-prompt.md`, which
    settles disagreements): an On | Off pair for switches (the prompt keeps one On/Off pill), dropping
    the check on the open section in the rail (the active tab uses the chosen grammar), and Setup's
    buttons as Go back, Skip, Next with Next styled as primary (no accent buttons; Next comes first so
    Down from anywhere in a step lands on it, and the arrow rule picks the nearest button). The owner
    can overrule. The README pictures still say "Icons" (they need `readme_shots`, which downloads the
    apps' icons). Needs device test.

- **Design audit fixes, home screens (12 December 2026):**
  - **Text floor:** `font-size-floor` is now 1 rem (was 0.75 rem) and `font-size-micro` 1.1 rem × the
    text scale (was 0.9). The weather forecast's days and temperatures use the body size. Lavender's
    key size keeps its own 0.75 rem floor (owner's design); Guide and Split never used these tokens.
  - **Tile labels:** the light or dark label is chosen against every state a tile is drawn in
    (resting, faded over the row; plain; focused, with the lift and the brighten), not only the
    plain face, and reaches 4.5:1 in all of them (rule 8: a tile's name is an interactive label). A
    face on which neither does (a mid tone) is darkened just enough for the light label. Brand
    colours that already read are left alone. Tested over 4,096 faces (`data::tile_label_tests`).
  - **Living Room network chip:** a word beside the glyph ("Wi-Fi", "Cable", "Offline"), or the
    problem when there is one.
  - **Guide (owner's design, behaviour only):** a line the scroll cuts at the top is hidden whole
    under the screen's background instead of shown in half under the banner; the remote still
    moves to it and it then scrolls into full view (`a_line_cut_by_the_scroll_is_hidden_whole`).
    The hint reads "Press right for Spotify's controls".
  - **Follow-up done:** tile pictures on Living Room show at one optical size. The daemon's icon
    files are unchanged; when a tile is drawn, the UI works out the square of the picture that is
    visible (`icons::picture::visible_box`, kept per file and change time) and shows only that, so
    a logo saved with wide empty borders fills the icon box like one that fills its picture. A
    glyph on nothing (all four corners transparent) sits on a plate (`LivingRoomTokens.icon-plate`,
    inset by `plate-pad`); a picture with its own background is drawn whole, as before
    (`tests/tile_icons.rs`). Guide: a section's first app brings its heading into view when the
    list moves up; when both do not fit, the line wins (`a_sections_first_app_shows_its_heading`,
    which failed before at every size). One row uses Living Room's tile and gets the same; Lavender,
    Guide and Split draw tile pictures their own way and are unchanged (owner's designs). Needs
    device test (how the plate looks on real logos).
- **Code-quality review, daemon side (12 December 2026):**
  - *Laptop test mode guards every window change:* raise, show/hide, borderless, maximise, minimize
    and close touch only windows of programs the daemon started (`supervisor::touch_allowed`, tested),
    and no key press is ever sent there (no F11, no key tap to take the front: `send_f11` answers
    "laptop test: no synthetic input"). Needs a look in the next laptop test run.
  - *The app and row files* live in `crates/launcherd/src/registry.rs` with one `place_in_row`; every
    change reads `rows.json` first, so an unreadable one stops a new app (no app file without a tile)
    and a removal (no tile left pointing at nothing) instead of reporting success. Tested.
  - *Unreadable safety records are logged:* `session.json` (the shell trial) and the update record
    (probation, going back after failed starts) still fall back to a fresh record, now with a line in
    the log. **Owner's call:** whether an unreadable `session.json` should count as "trial pending"
    when started as the shell. A desktop (Explorer) that does not start is now reported, not ignored.
  - *One set of sentences:* Wi-Fi, the library and "close" words come from `launcher_core::sentences`
    for both the daemon and the offline link; the offline link now answers renames with
    `configChanged` (unknown ones with the daemon's notice), says "needs a password" for a secure
    network with none, and refuses to close an app that is not in front, as the daemon does. Follow-up
    done (review #4): after a Wi-Fi join, forget or disconnect the offline link sends the result, the
    new `network` status and the list in the daemon's order (a refused join: the result and the
    status), so the offline Network screen's headline follows; `link::offline` test
    `wifi_changes_send_the_status_in_the_daemons_order` and `tests/network.rs`.
- **Code-quality review, UI side (12 December 2026, phase-end review):** every change from the tile
  menu and Settings > Tiles (rename a tile or row, add, remove or move a row, move a tile to another row,
  the Recently used switch) now waits for its `configChanged` before saying it is done, and a
  `notice` counts as a refusal only while a change waits (a refused Recently used switch flips back);
  the shown row order comes from rows.json alone. A daemon error is no longer shown as "nothing
  found": Buttons and Setup's remotes step say why the devices could not be listed, Setup's apps
  step why the check of this PC did not finish, Sign in why the Jellyfin search failed
  (`tests/daemon_errors.rs`). Back home after an app whose tile is gone: the first item
  (`races.rs`). The tile label colours come from the tokens, the shared move curve is
  `MotionTokens.ease`, `check_tokens.py` flags `cubic-bezier(` outside tokens files, and the full
  check now runs the token check on `launcher/slint` too. The home chip and the Network screen say
  the connection from one `network_words`. Setup's own status line is `SetupStatusLine`.
  Not done (owner's call): a `requestId` echoed by the daemon, so answers match requests exactly.
- **Ready-made colours for Guide and Split (12 December 2026):** three sets each, laid over the
  screen's own skin like the others; the owner's own colours stay the default. Guide: Night guide
  (darker navy, gold), Late show (warm deep red, peach), High contrast (black, yellow ring). Split: Deep
  sea (darker teal, mint), Golden hour (warm brown, gold), High contrast (black, pale mint). Every set
  passes the contrast tests (text 7:1, labels 4.5:1, ring 3:1 on the background, the see-through panel
  and the strong surface), and the core test now requires three sets for *every* built-in home screen,
  so a new screen without sets fails. `tests/themes_presets.rs` chooses one on each. How they look on a
  TV: needs device test.
- **Review fixes for hold-for-home (11 December 2026):** a hold whose release was lost (the secure
  desktop, Ctrl+Alt+Del, a modifier pressed meanwhile, another key) no longer makes the next Esc tap go
  home: a down more than 1.2 s after the last one is a new press, and a modifier or another key ends the
  hold. In a game (`Context::Game`, not used by the run loop yet) neither Esc nor Back held goes home;
  only the Back+Start chord does. Back held until Home and then Start joining no longer sends Home twice.
  A remote's Browser Back key and HID AC Back (consumer 0x224, through the existing raw-input path) get the
  same hold as Esc. Modifiers stuck after Win+L or Ctrl+Alt+Del are cleared from what Windows reports
  (`GetAsyncKeyState`, read only) on the first key after a quiet second. Tests in `input/mod.rs` and
  `input/gamepad.rs`. **Needs device test** with the family's remote (does its Back send Esc, Browser Back
  or AC Back, and does it repeat while held?).
- **Review fixes for the song's position and Recently used (11 December 2026, second review):**
  - A position the player gives without a time counts from when it came, so the line no longer snaps back on
    a redraw (`data::anchor_position`).
  - The daemon moves the anchor itself when a player pauses or plays without a new timeline: no jump back on
    pause, no jump ahead by the pause on play.
  - A burst of media events is read after at most 500 ms (`SETTLE_MAX`), so a chatty player can't hold back
    the card or a button press.
  - A routine position update within 1.5 s of where the count already is isn't sent again (no message and
    redraw every second while music plays; rule 5). A seek still is.
  - A rows reload (a rename, a move) leaves the Recently used row's order alone until home starts again.
  - One row returns the focus to the tile the app was opened from, not its copy in Recently used.
  - Living Room's Add an app tile goes in the first of the person's own rows, never in Recently used.
  - Tests: `media.rs` (`pause_and_play_without_a_new_timeline_keep_the_place`,
    `a_position_where_the_count_says_is_not_sent_again`, `a_stream_of_events_settles_within_the_cap`,
    each seen failing without its fix), `data.rs` `a_position_without_a_time_counts_from_when_it_came`,
    `behaviour.rs` (Recently used after a rows reload), the One row and Living Room unit tests.
  - Follow-up done: a "Most used first" row keeps the order it shows when the rows are read again (a rename,
    a new tile at the end, a removed one dropped); it re-sorts only when home starts again, at startup, or
    when the row is just switched to Most used first (`data::keep_most_used_order`; `behaviour.rs`
    `most_used_first_and_only_when_home_starts_again`, seen failing without the fix, and a `data.rs` unit
    test). Needs device test: Spotify, a browser and the Media Player app around pause and play.

- **Accessibility review of tonight's screens (11 December 2026, rule 8):** a screen reader now hears
  "unavailable" on a button that waits (Check again during an install, and every disabled row, switch,
  choice and button: `Focusable.enabled`), chosen or not on both "In my own order" and "Most used first",
  What's new lines as text rather than buttons (they still take the focus so the remote scrolls), and
  Themes' status line read aloud when it changes. The ready-made colours are also checked on the
  see-through panel surface, with muted text and warnings at 4.5:1. `tests/a11y_screens.rs`. Narrator
  and NVDA on the TV PC: needs device test.
  **Every button does something (follow-up):** `tests/a11y_buttons.rs` shows every registered view and
  activates each enabled button the focus can reach, as a screen reader does (a click), in a fresh copy of
  the view; something must change (screen, focus, items, a message to the daemon, the keyboard or what is
  said). App tiles are left to the behaviour tests, and a code's Delete/Clear with nothing typed is exempt.
  It found no other information-only button: the rest of the screens already use non-focusable `NoteRow`
  for notes (checked by taking NoteLine's text role away: the walk then fails on What's new). Lavender's
  progress line is now a progress indicator ("How far the song has played", its percent).
- **Review fixes for rows and tiles (11 December 2026):** Move left/right sends a relative `moveApp {by}`
  that the daemon resolves against rows.json, stepping over tiles whose app file does not load, so two quick
  presses move twice and a hidden ID no longer makes a move miss. In a "Most used first" row Move left/right
  says "This row is sorted by use; choose In my own order to move tiles." and sends nothing. The tile menu
  says "moved" or shows the new order only after `configChanged rows`, and shows the daemon's refusal as a
  problem otherwise. Move the row up/down from a tile's menu steps over rows home hides (`pastHidden`); the
  Rows list in Settings > Tiles shows every row, empty ones too, so there it still moves one place. A
  launches.json that does not read is no longer overwritten with one count. Needs device test.
- **Offline mode has a launch history** (11 December 2026): the sample keeps a small launches.json (YouTube most used, The Roku Channel opened last) and the rows.json switches the UI sends, so the Recently used row and "Most used first" show in `--sample`, demos and screenshots as they would with the daemon. Tested in `tests/offline_history.rs`.
- **Recently used row and every row in Settings > Tiles (11 December 2026, order-by-use follow-up):**
  Settings > Tiles has a Rows section: "Show a Recently used row" (off by default; `recentRow`, rows.json
  `recentlyUsed`) and every row, an empty one too ("Games: no tiles yet"), each opening its own actions
  (Rename the row, In my own order or Most used first, Move up or down, Remove the row asked once with
  Keep it focused), and Add a row. When on, home shows "Recently used" first: the last 8 apps opened,
  newest first (launches.json `recent`, written by the daemon), re-sorted only when home starts again,
  never under the focus. It is not a rows.json row; its tiles' menu works on the app and its own row.
  Tested in core, `run_loop.rs`, `tile_menu.rs` and `behaviour.rs` (real daemon). Needs device test.
Device test for 0.1.5 in plain words: `docs/testing/0.1.5-checklist.md`.

- **Ready-made colours (11 December 2026, "More themes" cheap fill-in):** Settings > Look and colours
  has a "Ready-made colours" row under Colours with three sets for the look in use: Midnight, Ember and
  High contrast for Living Room and One row; Deep violet, Rose dusk and High contrast for Lavender. The
  sets are data (`crates/core/src/theme/presets.rs`): 13 colours laid over the look's own skin (its fonts,
  picture and settings stay). One press saves the set like the colour editor's Save (`theme save`, the
  daemon writes it), the row shows the set in use, and Reset brings the look's own colours back. A core
  test checks every set against the contrast floor (text 7:1, labels 4.5:1, the focus ring 3:1 on its
  inner ring, the background and the strong surface); `tests/themes_presets.rs` chooses one with the
  remote. Needs device test: how the sets look on the TV, and the row at large text.
- **One file browser for all (11 December 2026, plan item 10):** Add an app's Browse, the Tiles screen's
  picture or program, and Themes' background picture use one browser: `src/core/browser.rs` (the folder,
  Up, what OK does, the offline sample folders) and `FileBrowser` in `ui/core/browser.slint` (where it is,
  what is shown, Up one folder, each entry's kind, name and what OK does, in the theme's colours). Each
  screen keeps only when it opens, what it asks for and what the chosen file does; the focus ids are the
  screens' own as before. Tested in `core/browser.rs`, `add_app.rs`, `tile_menu.rs` and
  `themes_picture.rs`. The Tiles screen's offline answers still come from its own mock of the daemon.
- **Order by use (11 December 2026, owner's request of 9 December):** the tile menu's row section
  offers "In my own order" and "Most used first" (`setRowOrder`; rows.json `order`). The daemon counts
  each app start that worked in `launches.json` (config folder only, never sent anywhere); the home
  screen shows a most-used row most opened first, ties keeping their own order, and re-sorts only when
  home starts again from its first item (Home), never under the focus (back from an app, the tile just
  opened keeps its place until the next Home). Tested in core, `run_loop.rs`, `tile_menu.rs` and
  `behaviour.rs` (real daemon). Needs device test.
- **Brave offered and preferred (11 December 2026, brother's request of 9 December):** Setup's
  "What this computer has" lists every browser found and offers "Add Brave (blocks ads, recommended)"
  whenever Brave is missing (before, only when no browser was found, which never happens on Windows).
  Website tiles on Automatic use Brave first, then Edge, Chrome, Firefox. A site that already has a
  profile folder in another browser (signed in there) stays in that browser, so installing Brave signs
  nobody out; only sites never opened go to Brave. Tested in `run_loop.rs` and `ui_settings.rs`.
  **Settings, This computer** (same day) shows the same rows after Setup, without Skip: Add / Try
  again, "Show me how" for the graphics driver, install progress, and Check again. Setup's System step
  and this view share `launcher/slint/src/screens/setup/components.rs`. Tested in `this_computer.rs`
  (offline: Setup's pretend daemon answers) and the component unit tests. Needs device test: a real
  install from Settings.
- **Shared PC or TV box, asked once (11 December 2026, Saturday item 1):** Setup's start-up step asks
  "When another program comes in front" (Let it / Keep Tenfoot in front). An install from before the
  choice hears a one-time notice on home pointing to Settings, General, and Shared PC is stored so it
  is not repeated. Tested in `ui_settings.rs`.
- **Choose its picture after adding (11 December 2026, Saturday item 6):** a website or program added
  by hand gets "Choose its picture" (focused) on the form; it opens that tile in Tiles, and Back comes
  back to the form. Tested in `add_app.rs`.
- **Rows your way, like Projectivy (11 December 2026):** the tile menu (Menu on a home tile, or
  Settings > Tiles) moves the tile left or right along its row (the item keeps the focus, so OK again
  moves on), to another row, or into "A new row" named on Tenfoot's keyboard; and moves its row up or
  down or removes it (asked once; its tiles go to the first row; the last row stays). The home screen's
  Add a row tile (behind the settings code when adding apps asks) names an empty row; the Living Room
  hides empty rows, so the note says to fill it with Move to another row. The daemon writes rows.json
  (`addRow`, `removeRow`, `moveRow`, `moveApp`). Tested in `run_loop.rs`, `tile_menu.rs` and core.
  An empty row is renamed or removed in Settings > Tiles' Rows section. Not done: a row ID in
  rows.json with no app file can make one Move left or right look like nothing happened. Needs device
  test.
- **Your own picture as the background (11 December 2026, Saturday item 10):** Themes > Background
  picture > "Use my own picture" opens a folder-and-USB browser (the daemon's `icons browse` lister,
  pictures only), Up a folder, Back leaves it; a picture sends `theme wallpaper`, and a daemon
  worker checks it (JPG/PNG/WebP, at most 40 MB read with a bounded reader, no network paths, decoded
  once), scales anything over 3840×2160 down (aspect kept) and keeps it in `wallpapers/` under a name
  made from its content (`picture-<hash>`; temp file and rename, so it never replaces another picture);
  the run loop then updates the active skin, with the accent from the picture. A skin the person saved
  is updated in place (no new "(my colours)-N" per picture). "Use the look's own picture" goes back and
  keeps an accent chosen by hand. With unsaved colour changes, both are refused ("Save or undo your
  colour changes first."). Tested in `theme/mod.rs`, `run_loop.rs` and `themes_picture.rs`, including
  the Themes screen taking other answers while the browser waits for a folder (its folders now come
  through the link, which offline mode answers from the sample places). Not done: a fit/fill choice (the picture fills the screen as the bundled ones do). Needs device test: a large
  phone photo on low-spec graphics (load time, memory).
- **What's new (11 December 2026, rest of Saturday item 12):** `CHANGELOG.md` at the root (0.1.0 to
  0.1.4 and Unreleased, plain words). Settings, Updates has a "What's new" row (after an update:
  "Updated to 0.1.x: see what's new") that opens the notes of the version on offer and of this one; no
  pop-up. This version's notes are its section of `CHANGELOG.md`, built into the UI
  (`launcher_core::changelog`); the offered version's come from the signed manifest's new optional
  `notes` (`installer\build.ps1` copies the version's section), carried in `updateStatus.notes`.
  Tests: core parser, protocol wire, manifest notes, daemon (`the_version_on_offer_brings_its_notes`,
  `updatedFrom` after a confirmed update), `ui_settings.rs` (`whats_new_in_updates`). Needs device test:
  a real signed release with notes. Release step: move "Unreleased" under the new version before
  `npm run dist`, or the update has no notes.
- **Apps at the bottom, 5 to 8 per row (11 December 2026, Saturday item 10):** the Living Room and One row
  have two new settings of their own in Themes (shell.json `options`, stored by the daemon in
  `shellOptions` like Row names): "Where the apps sit" (In the middle, as before / At the bottom) and
  "Apps per row" (Standard, as before / 5 / 6 / 7 / 8). At the bottom the first row rests on the bottom
  edge and the next rows stack above it; rows higher than the line under the header are cut there (the
  next one peeks in), and a focused row slides down to just under the header, so the clock stays and Up
  from the top row reaches Settings. Only a row too tall for the room below the header (very large
  text) makes the header step back. With 5 to 8 across, that many tiles fill the row; a tile is never
  narrower than 9 rem times the text size, so with large text fewer share a row (no text is shrunk).
  One row names its apps in the Living Room's label size when its tiles are narrower than its own.
  Tested in `apps_bottom.rs` (both shells, 1x and 1.5x, full and Lite: placement, Up/Down, every item
  reachable, Home, no cut text with 8 across, chosen in Themes). Needs device test: how the bottom
  placement and 8 across look from the sofa, and the clip line with the family's wallpapers.
- **An update is told (11 December 2026, Saturday item 12):** when an update has downloaded, a short
  notice says "Tenfoot 0.1.x is ready. Install it in Settings, Updates." (once per version; nothing
  installs by itself). Setup's start-up step asks "Check for Tenfoot updates every day" (off until
  turned on, as before). Tested in `ui_settings.rs`.
- **Hold Esc for home (11 December 2026, Saturday item 8):** Esc held for a second goes home from any app
  (on a key repeat, or on the release for remotes that send no repeats); a short Esc stays with the app.
  A controller's Back (View) held a second does the same. Buttons > Going home switches it off. Tested in
  `input/mod.rs`, `gamepad.rs` and `buttons.rs`. Needs device test: the family's remote's Esc/Back key,
  and that Raw Input sees the repeats while a fullscreen app is in front.
- **Weather wording and the any-PC driver help (11 December 2026, Saturday item 11):** home's weather
  card says why it is empty: no town chosen ("Choose your town in Settings, General"), offline, or the
  service did not answer (tries again every 30 minutes); back online, the forecast is asked at once. The
  widgets view says "Where on the screen" (was "Place") and the Weather widget has "Choose the town",
  which opens General's town field. "Columbus Ohio" (no comma) finds Columbus, Ohio: the town alone is
  searched again and the places in the named state or country kept. Setup's missing-driver help names
  this PC's own graphics adapter (it named the Wyse's chip for everyone). Tests: `weather.rs`,
  `data.rs`, `ui_settings.rs`, `system.rs`. Not done: the empty card as a button to Settings.
- **Browse in Add an app (11 December 2026, Saturday item 4):** "Choose the file" under the program's
  path opens an on-TV folder browser (remote, keyboard or mouse): the Start menu's shortcuts, the desktops,
  Program Files and Downloads first, then the drives and USB sticks; a folder opens, a program (.exe) or
  shortcut (.lnk) fills in the path and the focus goes to Add. The daemon lists the folders (`icons
  browse` with `want: program`). Tested in `add_app.rs` (sample folders); the real folders: needs device
  test. Not done: the Windows Open window for mouse users (the browser serves both).
- **The tile menu (11 December 2026, Saturday list items 5 and 7):** the Menu button on a home tile (the
  remote's Menu key, the keyboard's menu key, a controller's Start) opens that tile's page in Settings >
  Tiles (was "Icons"): Rename, Rename the row, the picture and colour as before, and Remove from home
  after one question ("Keep it" has the focus; nothing is uninstalled). The settings code asks first when
  it protects adding apps; Back goes home. Tested in `tile_menu.rs` and `run_loop.rs`. Not yet: a mouse
  right-click, moving tiles and rows (Projectivy-style), hiding.
- **Shared PC or TV box, and Go to the desktop (11 December 2026, Saturday list items 1 to 3):**
  Settings > General > The Windows desktop asks what happens when another program comes in front:
  "Let it (shared PC)" (the default) or "Keep Tenfoot in front (TV box)". "Go to the desktop" steps
  aside without closing (the window is minimised); "Close Tenfoot" still ends it. The desktop key
  (Ctrl+Alt+D by default, reassignable on the Buttons screen) goes to the desktop and back; Home comes
  back too. While aside the watchdog rests and only Home and the desktop key count (the Windows key opens
  Start). Tested in `run_loop.rs` (fake desktop) and `ui_settings.rs`. **Needs device test:** minimising
  and raising Tenfoot's window, Alt+Tab seen through Raw Input (a TV box must not push the switch back),
  the Windows key on the desktop, Ctrl+Alt+D on keyboards where AltGr is Ctrl+Alt.

- **Home screens now (9 December 2026, owner):** three: Living Room (default), Living Room one row and
  Lavender. Big & Clear, Reactor, Meadow and Marquee were removed with their screens, art, tests and
  Themes and setup miniatures (the React Big & Clear too); they remain in git history, and the entries
  below that describe them are history. A config, saved skin or TVL1/TVL2 code that names one of them
  shows the Living Room's own look (no error; the import says why). Album art for now playing is a
  JPEG (quality 85) instead of a PNG; Lavender's banner shows the music note when there is no art.
  **Needs device test:** the JPEG art on the Wyse.

- **0.1.4 (9 December 2026, the brother's weather report):** (1) a town picked in Settings now fetches
  the forecast at once: `ConfigChanged` calls `refresh_weather` (it was every 30 minutes, so the town
  looked unsaved); (2) a failed town search shows its reason in Settings' weather status instead of
  "Looking…" for good (`weather::SEARCH_FAILED`, shared with the daemon). Regression tests:
  `behaviour::a_chosen_town_fetches_the_weather_at_once`, `ui_settings::a_failed_town_search_says_why`.
  Needs device test: picking a town on the brother's PC.
- **0.1.3 (9 December 2026, from the owner's brother's first days):** (1) `launcherd --setup` opens the
  wizard on the first start only; a restarted window opens home (regression test
  `setup_flag_reaches_only_the_first_ui_start`). (2) With TV-only mode off, other windows are left alone:
  watchdog rules 2 and 3 and the fullscreen focus take-back run only in TV-only mode
  (`set_keep_in_front`), so Alt+Tab to the desktop works and nothing of the person's is closed. (3)
  Settings > General > "Close Tenfoot and go to the desktop" (`exitToDesktop` now ends the window and
  shows the taskbar before the daemon stops; not shown in TV-only mode). **Needs device test:** Alt+Tab
  away and back at home and during an app; Close Tenfoot, then reopen from the Start menu.

- **Wave 1 (foundation) done:** crate `launcher/slint` (package `tenfoot-ui`, binary `tenfoot.exe`,
  software renderer by default, `femtovg` as a feature; `--safe-theme` always uses software). It
  replaces `launcher/src-tauri` in the workspace; that folder stays until Wave 4.
  - Core focus and input in plain Rust (`src/core/`): geometry, one item always focused, Back stack,
    Home caught before any screen, mouse rules.
  - Daemon pipe client (`src/link/`) on its own thread. The heartbeat follows the daemon's session
    (every 2 s unless an app is in front). There is also an offline sample mode.
  - Skins, pack.css, icons and fonts ported from spike 0.13. A `Tokens` global; `check_tokens.py`
    now also checks `.slint` files.
  - Screen registry with one folder per screen; placeholders for every screen
    (`launcher/slint/README.md`).
  - Slint contract test (`launcher/slint/tests/contract_*.rs`, six programs run side by side) over every screen, full and Lite.
    Screenshots: `cargo test -p tenfoot-ui --test shots -- --ignored` writes them to `shots/slint/`.
  - Screen readers: `accessible-delegate-focus` is wired to the focused item. Not yet tried with
    Narrator or NVDA: needs device test.
- **Wave 2 (screens, parallel) done:** every screen rebuilt in Slint and compared with the React
  screenshots; every difference is listed in the agents' reports (summarised here):
  - **Living Room and Big & Clear:** at React's level. Owner's changes: network/USB chips and Settings
    at the top right; tiles, docks, chips and the weather card about 15–20 % smaller (text unchanged).
    Slint's software renderer ignores transforms, so focus growth moves the tile's edges instead.
  - **Settings** (code gate, list, General), **Icons** (every view), **Themes** (looks, colour editor
    with live preview and contrast warnings, theme codes), **setup wizard** (nine steps and the step
    list; the same `setup` requests, progress saved and resumed). The About line gives Tenfoot's licence
    (GPL-3.0-or-later since 9 December 2026) and says it uses Slint (under GPLv3).
  - **Owner's Wyse notes fixed:** the Win key is Home while the launcher is in front (the daemon's hook
    is now on at home and in setup); a new app gets a place in `rows.json` (it never appeared once
    `rows.json` existed, in React too); "Opening…" covers the screen from the click in the skin's
    colours and the window is never white; the on-screen Home button is no longer yellow.
  - **Core:** items below the fold are reachable (the focus walk no longer skips clipped items; the
    contract test now counts every item); the heartbeat goes out only while the UI thread answers;
    `Screen::home`, `Screen::text`, input capture, in-screen notices.
  - **Behaviour tests** (`cargo test -p tenfoot-ui --test behaviour`): launch and return, a failed
    launch, Home from every screen, still open, input capture, typing, the Home button colour, and an
    add-launch-return test that joins the real daemon (fake desktop, temporary config) to the Slint
    window.
  - Release `tenfoot.exe`: 14.6 MB (software renderer), no WebView2.
- **Next:** wire the screens to the new core hooks (Home in setup opens the step list, text fields,
  input capture, in-screen notices), then Wave 3 (review), then Wave 4 (installer, retire Tauri, move
  the shell JSON out of `launcher/ui`).
- **Network status and Wi-Fi (owner's request, 7 December 2026):** additive protocol messages
  (`network`, `wifi`, `wifiNetworks`, `wifiResult`, `DaemonStatus.network`; contracts §4 and §8).
  - In the daemon: `NetworkControl` with a fake and a Windows version (GetAdaptersAddresses, NLM,
    and the WLAN API loaded at run time). A poll every 5 s sends `network` only on a change. Wi-Fi
    work runs as background jobs. `launcherctl network status` and `wifi scan`.
  - In the UI: the home chips are buttons that show the cable, Wi-Fi bars or offline icon and open
    the network screen, which Settings also lists. The core's shared on-screen keyboard
    (`Ctx::request_text`) takes the password; Forget asks for the settings code when one is set.
  - On this laptop, reading the status and a scan were tried (the radio is off: a plain message);
    joining is tested only on the fake.
  - **Needs device test:** the status on the Wyse (cable and Wi-Fi), a scan, joining a WPA2 network,
    a wrong password, rejoining after a restart, forgetting, a Tiny10 without the WLAN service (one
    MISSING line, no Wi-Fi list), the keyboard with the family's remote, and the chip at 1.5× from
    across the room.
- **Test hardening (7 December 2026; `docs/testing.md`):** race, stress, random-input (proptest),
  soak and end-to-end suites. They found 7 bugs, all fixed:
  - the UI was not restarted after the fifth failure;
  - a stub that exits while its window lives counted as an exit;
  - the focus was lost after a text-size, skin or rows change;
  - "Opening…" stayed up when the pipe dropped;
  - a notice was drawn under "Opening…" (it came back after the network merge and is fixed again);
  - fast and held presses ended elsewhere than slow presses, because the focus walk read positions
    mid-slide. Screens now move containers with the core's `Glide` and fade them with `Fade`, and
    the walk measures where those are heading.
  
  The soak ran 20 000 steps; memory levels off after about 1 000 steps but still creeps by about
  0.2 MB per 1 000 steps (8 December: the heap keeping freed room committed, not a leak; see the
  soak entry below).
- **Open:**
  - `i-slint-backend-testing` and `i-slint-core` (exact 1.19.1) ship in the release build (focus walk).
  - The setup wizard's loading view has no focusable item while the daemon is slow.
  - A setup Look card is 1193 px tall at 2× text in Lite.
  - The focus style: the owner's pick is pending (C, the accent ring, is recommended); it is on branch
    `worktree-agent-a26c268d94527aaf0`.
- **Shell packs (spike 0.14, merged behind the `shell-packs` feature; `spikes/0.14-shell-packs/RESULTS.md`):**
  - A pack is `.slint` code loaded at run time (`--shell-pack <folder>`, about 10–25 ms to compile). The
    focus, Home, Back, the overlays and Lite mode keep working. `--check-pack` passes the two sample
    packs and refuses the 11 bad packs that still could do harm (three ring tricks now pass: the core ring makes them harmless).
  - On the laptop the feature adds 4.5 MB to the exe and about 15 MB of memory while a pack is shown.
  - Hardened (second round): the core draws the focus ring over every pack, so a pack cannot hide,
    cover, fade or recolour it; `@tenfoot` exports `Glide` and `Fade`; `--check-pack` refuses a pack
    whose focus-move frames take more than 2x the built-in Living Room's (laptop: Living Room pack 0.88x,
    Tall List 0.74x, a pack with full-screen SVGs 5.8x) and stops at 120 s or 512 MB; a pack that fails
    to load, panics, stays slow or shows no focusable item switches back to Living Room with a notice,
    remembered in `shell-pack-failures.json` until the pack changes. The re-ported Living Room pack
    differs from the built-in by 0 pixels (full, Lite, 1.5x, 6 moves). Tests: `tests/packs.rs`,
    `tests/packs_runtime.rs`.
  - Not done: a bound on `for` counts in the scan; a settings screen for packs.
  - Needs device test: memory, start time and frame time on the Wyse; the 2x speed limit and the
    run-time limits (100 ms frames for 3 s, 3 s without an item); launcherd restarting Tenfoot after a
    pack panics in a release build.
- **Shared controls, keyboard choice, home-screen widgets (7 December 2026; `launcher/slint/README.md`):**
  - `ui/core/controls.slint`: section header, toggle, choice, stepper and text-field rows, all core
    `Focusable`s. Settings, Themes and the setup wizard use them; their text fields ask the core
    (`request_text`). Setup's own address key grid is gone: the Jellyfin address uses the core keyboard.
  - config.json `onScreenKeyboard: tenfoot | system | off` (default tenfoot), stored by the daemon
    through the new `uiSettings` message (`docs/contracts.md`). Chosen in the setup wizard's Look step
    and in Settings (second row). With `off` or `system`, fields type in place and a bar shows the text;
    with `off`, OK on a field says how to turn a keyboard back on. `system` sends `systemKeyboard`;
    the daemon shows the Windows touch keyboard behind the `SystemKeyboard` trait (fake in tests).
  - config.json `homeWidgets`: clock, date, weather and the network chip, each on/off in one of the
    home shell's four slots (Living Room and Big & Clear). Settings, "Home screen widgets". The
    defaults draw the home screens as before (screenshots compared pixel for pixel).
  - Tests: `tests/ui_settings.rs`; the behaviour test's text fields were updated.
  - Needs device test: the Windows touch keyboard (`TabTip.exe`, `osk.exe` when it is missing) opening
    and typing into Tenfoot on Tiny10; whether TabTip exists on Tiny10 at all; a real USB keyboard on
    a field with each choice; the widgets view and moved widgets with the family's remote.
- **App library and "Add an app" (7 December 2026; screen `add-app`, `launcher/slint/README.md`):**
  - `resources/catalog.json`: Tenfoot's own list of 41 common TV apps in 7 categories. It is data, read
    by `launcher_core::catalog` (a copy is built in; a newer file in the resources folder replaces it).
    Streaming sites are website tiles, each with its own browser profile. Game launchers (Steam Big
    Picture, Playnite full screen, Heroic, RetroArch, Moonlight, the Xbox Store app) and media players
    (Kodi, Jellyfin Media Player, Plex HTPC, VLC, VacuumTube, BackWhenTV) are found by their usual
    install paths. Names are text only; no logos ship.
  - The screen: search with the keyboard choice, categories, and one press to add (`catalog add`). A
    Windows app that is not installed says "Install first"; Tenfoot installs nothing. "Apps on this PC"
    lists Start-menu and desktop shortcuts and Store apps; "A website" adds a full-screen site or a web
    app (PWA) window; "A program or shortcut" adds an `.exe` with options (split like Windows does) or
    a `.lnk`/`.url`. New apps go in a chosen row.
  - Daemon: `launcherd/src/library.rs`, and the `AppScan` platform trait with a fake and a Windows
    version (`platform/windows/apps.rs`: a folder walk plus `Get-StartApps`, read only). New messages
    `installedApps` and `addApp`/`appAdded`, plus fields added to `catalog`; see `docs/contracts.md`. A
    new tile never overwrites an app: it gets a free ID (`news-2`).
  - Tests: `tests/add_app.rs` (the whole flow on the offline link), `library.rs` (the daemon side with
    a temporary config folder), proptest suites in `catalog.rs` (search, IDs, program options round
    trip). The screen is in the contract, stress and race tests.
  - On this PC the Windows scan found the shortcuts and Store apps in about 2 s (read only).
  - **Needs device test:** the scan on Tiny10 (no Store, maybe no `Get-StartApps`), whether each
    catalog path matches a real install (Steam, Playnite, Kodi, Jellyfin Media Player `--tv
    --fullscreen`, RetroArch), the Xbox app's ID, starting a Store app and a `.url` from a tile, and the
    library with the family's remote at 1.5× text.
  - Real-app launch test on the owner's desktop, 8 December 2026 (`docs/testing/app-launch-behaviour.md`,
    `docs/testing/app-launch-results-2026-12-08.md`): `.lnk`, `.exe`, website and web-app tiles, Steam Big
    Picture and Battle.net started, came to the front (z-order; the session was disconnected) and closed on
    Home three times each. Fixed: a Store app that hands over (Spotify) was reported as "closed before it
    opened". **Needs device test:** foreground focus, UWP Store apps (Calculator's window stayed cloaked),
    Epic at a real resolution, Home closing windows outside the tree, web `.url` shortcuts (open in the
    default browser). Five no-sign-in utility sites (full screen and `windowMode: app`) passed 3×3 each.
    The installed-PWA path (`installedAppId`, `--app-id`) is untested and cannot work as built: it opens
    Tenfoot's own empty profile, and nothing sets the field.
- **Three more shells: Reactor, Meadow, Marquee (7 December 2026; `launcher/slint/README.md`):**
  - Built in, not packs (packs are an optional build feature, and their draft API has no sub-menu
    state or widget slots). Each has its own layout, movement and original pictures
    (`scripts/make_shell_art.py`); they share the core walk, `Glide`/`Fade`, the core ring, the
    widgets in four slots and one Rust module (`src/screens/menu_shell/`). Selectable in Themes (with
    a miniature in the live preview) and in the setup wizard's Look step; `launcher-core` lists them
    with their default skins (`launcher/slint/ui/screens/<id>/skin.json`).
    - Reactor (early-2000s console feel): blades turn around a glowing orb's centre line; the row on
      show slides out to a glowing panel of its apps; glows are prepared images, off in Lite.
    - Meadow (early-2000s desktop feel): original hills picture, glossy blue bar with a round Settings
      button, a start panel with the clock and groups, each group's apps in a cascading fly-out.
    - Marquee (media-centre feel): big words glide through a fixed band; the row's apps slide out
      beside it; the stage is lit in the focused app's colour.
  - Meadow and Marquee follow the owner's plan-amendments (Meadow is the XP-era shell, Marquee the
    media-centre one).
  - Tests: the contract test covers all three (registry); stress, races, random input, widgets and the
    network chip now include them; `tests/menu_shells.rs` checks rows, Settings, the chip, the menu
    walk and no clipped text at 2x. Text contrast measured from the tokens: 7:1 or more for text,
    4.5:1 or more for labels. The three share one Slint state, so only the current home shell
    writes it, and a home switched under another screen redraws itself. The contract test's focus
    sampling now shows the screen again when an earlier sample lit another row.
  - Needs device test: frame times of the blade, word and fly-out glides and of the tinted spotlight
    on the Wyse (software renderer); the orb and glow pictures on the TV; all three with the family's
    remote, at 1.5x and 2x from across the room; `better-accessibility` and Impeccable `critique`
    passes on the screenshots (not run yet).
- **Lavender, the owner's home design (8 December 2026; `src/screens/lavender/`, `ui/screens/lavender/`):**
  - A selectable home screen, not the default (Living Room stays the default). Picked in Themes (with
    a miniature in the live preview) and in the setup wizard's Look step like the other shells.
    Its own setting in Themes, "Show the Tenfoot name" (off by default), shows the lowercase
    "tenfoot" at the top left (`shellOptions.lavender.name`).
  - Built from the owner's two pictures: deep purple-black, lowercase "tenfoot" (when the setting is on), date, weather and time
    at the top right (the home widgets' four slots), the focused app's name written large with "OK
    Open" under it, rows Watch/Listen/Play as plain words with a lavender label column and thin
    dividers, the focused word on a pale-lavender fill with dark text, "Add an app" and "Settings" at
    the bottom right (Down from the last row). Up and Down move exactly one row. Long rows slide
    sideways with the next app peeking; long names wrap to two lines.
  - Bundles Inter Tight (OFL, two static weights cut to the Lexend character set, about 100 KB) and a
    CC0 city photo graded purple (73 KB); both credited in `themes/default/LICENSES.md`. The photo is
    graded so white text keeps 7.7:1 on its brightest pixel and ends before the first row (measured
    from the screenshots: top line 8.1:1 or more, hero name 7.7:1 or more).
  - The now-playing banner (image 13) shows what plays since basic now playing (9 December 2026,
    below), without the progress line; `tests/lavender.rs` still draws it with demo data
    (`lavender-DEMO-banner-*` pictures).
  - `HomeData` gained `date-short` and `condition` (short date and lowercase weather word); the lead
    may want them in `docs/contracts.md`.
  - Tests: the contract and screenshot tests cover it through the registry; `shell_shots`, emoji and
    random-input tests list it; `tests/lavender.rs` drives it with the remote at 1x, Lite, 1.5x and 2x.
  - Needs device test: on the Wyse with the family's remote, at 1.5x and 2x from across the room, the
    row glide and photo on the software renderer.
- **Living Room, one row (8 December 2026, Part A of the owner's brief: the look; `src/screens/one_row/`, `ui/screens/one-row/`):**
  - A selectable home screen (shell id `one-row`; a longer id made its theme code too long), not the
    default (Living Room stays the default and looks as before).
    Picked in Themes (a miniature: the Living Room's with the first row's apps and no panel) and in
    the setup wizard's Look step. Its own "Row names" setting, as on the Living Room.
  - From the owner's images 15 and 16: the Living Room's clock, date, weather card with its credit,
    network chip, Settings and navy wallpaper; the family's rows with each row's name above its apps
    and no panel or outline; apps only (no Settings tile, no "Add an app" tile, no "Make it yours"
    row). Tiles are all one size (19.6 x 12 rem), names title-sized in the 450 weight, the gold ring,
    the app's icon or the Living Room's monogram. Three apps leave the wallpaper free on the right; a
    longer row runs off the screen and slides only as far as the focused app needs. Right at the end
    of a row and Left at its start stay put; Up reaches the header and Settings. No apps at all: one
    "Add an app" tile and a line of help, so something always has the focus.
  - Back on the home screen after Settings, the app library or an app, the focus returns to the
    last app it was on if it is still there, else the first app; Home always goes to the first app.
    For this a home screen may now name the item to return to (`Screen::return_focus`, used by
    `close` and after an app), and `Screen::arrow` returning the item itself keeps the focus.
  - The Living Room's tile takes four properties with its own values as defaults (name size and
    weight, resting height, room above the picture); its header pieces are exported for reuse.
  - Adding an app from this shell: there is no "Add an app" tile once there are apps, and Settings
    has no direct "Add an app" either (only "Run setup again" ends in the app library). Part B (not
    started) adds Menu options and a Settings route.
  - Tests: the contract and worst-case tests cover it through the registry; `shell_shots`, emoji,
    widget settings and random-input tests list it; `tests/one_row.rs` drives it with the remote at
    1x, Lite, 1.5x and 2x (apps only, one size, the end of the row, Settings, the focus coming back
    after Settings and after the app went, Home, a long row in view, no apps) and draws pictures
    (`-- --ignored`, to `shots/slint/one-row/`).
  - Needs device test: on the Wyse with the family's remote and controller, at 1.5x and 2x from
    across the room; the row slide on the software renderer; the 450-weight names from the sofa.
- **Buttons your way (7 December 2026; screen `buttons`, `launcher/slint/README.md`):** Settings,
  "Buttons" remaps any remote, keyboard or controller button to a Tenfoot action, per device (the
  remote/keyboard, one controller, or every controller): choose an action, press the button. A button
  that does something else asks first; reset asks first. "Press your voice button" records any code and
  picks hold or tap from whether the button sends a release; the setup wizard's input test links to it.
  - The model moved to `launcher_core::buttons` (shared by the daemon and the screen); new protocol:
    `buttons {action}` / `buttons {file}`, actions `voice` / `voiceEnd`, `rawPress.released`, `input.json`
    `voiceMode` and per-controller `slot` (`docs/contracts.md` §3, §4). Default voice codes: the
    browser-search key and HID Voice Command. The daemon applies the map, so every screen and shell gets
    it; voice to text (below) consumes `voice` and `voiceEnd`.
  - **Always a way out (chosen):** Home buttons can never be captured or reassigned (Home ends every
    capture); a keyboard's arrows, Enter, Escape and Home and a controller's D-pad, stick and Back+Start
    chord are fixed; a controller always keeps an OK and a Back (refused, and repaired when a hand-edited
    file drops them); a capture with no press ends after 10 s with nothing changed. Property tests check
    that no sequence of changes breaks these.
  - In the contract, stress and race tests; `tests/buttons.rs` drives captures, conflicts, refusals,
    the voice step and reset.
  - **Not done:** per-device bindings for separate keyboard-like remotes (Windows gives the daemon one
    key stream; it would need the Raw Input device names); a remapped letter key still types a letter
    into a focused text field; the remap does not apply in `--sample` mode without the daemon.
  - **Needs device test:** captures with the family's remote and controller, generic voice remotes
    (G20S, MX3 and the like: which code their voice button sends, and whether it sends a release),
    HID release reports from real remotes, and the screen at 1.5× and 2× text on the TV.
- **Theme codes and per-shell looks (7 December 2026; Themes screen, `launcher_core::theme::share`):**
  - **Theme codes, version 2:** `TVL2-` followed by Crockford base32 (no I, L, O or U; case, spaces and
    dashes don't matter) in groups of 5. The body is a byte for the form (raw or deflate), then JSON
    `{s: shell, p?: merge patch against the shell's default look, o?: shell settings, h?: pack hint}`
    with short field names, then a CRC-32. A shell's default look is about 40 characters; one colour
    plus one setting is about 100. `TVL1-` codes still read; a newer version says so.
  - Import is strict: unknown fields, values out of range, paths and URLs are refused in plain words.
    A colour pair below the floor (text 7:1, labels and on-accent 4.5:1, focus ring 3:1) is raised
    rather than refused, and the screen says "This code makes text hard to read; Tenfoot raised the
    contrast." A picture wallpaper never travels: it becomes the shell's own, and the screen says so.
    Property tests: any text, body or JSON is refused or read without a panic; a damaged code never
    changes the look; any colours meet the floor after raising.
  - Themes, "Share this look": show the code, copy it, save it to a file; type or paste a code.
    "Theme code files" lists `.txt` files in `<config>/theme-codes` (newest first, at most 20, each at
    most 16 KB) and uses one on OK.
  - **Per-shell looks:** each shell keeps its own skin (`config.json` `shellSkins`) and settings
    (`shellOptions`, declared in each `shell.json` under `options`), next to its widgets
    (`homeWidgets`). Switching shells brings them back. "Reset <shell> to how it comes" clears all three
    for that shell only. Settings so far: Living Room row names, Reactor glow, Meadow hills, Marquee
    stage light (the app's colour or the accent). New protocol: `shellSettings` (both ways),
    `theme {resetShell | exportFile | codeFiles | importFile}`, `themeCodeFiles`; the CLI has
    `theme reset-shell <id>`. Not yet in `docs/contracts.md` (the lead adds them).
  - Tests: `crates/core` (share, contrast, theme), `launcherd` run loop and CLI, and
    `launcher/slint/tests/theme_codes.rs`; the Themes share view joined the stress places.
  - **Not done:** the web UI's `code.ts` still writes and reads TVL1 only. An import also shows the
    message as a notice at the bottom, so it appears twice on the Themes screen.
  - **Needs device test:** typing a 100-character code with the family's remote; the code file folder
    on Tiny10; the four shell settings on the TV at 1.5× and 2×.
- **The settings code and text size (7 December 2026; `launcher/slint/README.md`):**
  - Five switches in config.json `codeAsks` (Settings, Adding apps, Wi-Fi changes, Look on; On startup
    off), in Settings, "Settings code" (always behind the code; also new code and remove code) and the
    setup step "What should ask for the code?". One gate, `launcher_core::admin::Gate`, decides for every
    screen; a right code counts until the home screen. On startup: a code screen (`lock`) comes first and
    Back/Home stay on it; once right nothing asks until restart. No code: nothing asks. New protocol:
    `uiSettings.codeAsks`, `setup clearAdminCode`; the daemon sends `configChanged` after a code change.
  - Text size: 0.75, 0.85, 1, 1.15, 1.25, 1.5, 1.75 and 2, one step at a time with Smaller/Bigger in
    Settings and in the setup step "Can you read this from your seat?"; applies at once. A readable
    floor (`Tokens.font-size-floor`) in the type tokens. The contract test checks every screen and view
    at 0.75 and 2; the stress test drives every screen and home shell at both. Fixes for 2×: choice
    rows stack, the on-screen keyboard's rows give way (not its text), the setup wizard's introduction
    scrolls with the body, its look cards stand one a row, and Down in the wizard's body reaches every
    item before the footer (`Screen::arrow`). Back now goes to the screen on top only (it reached the
    code screen's handler under Settings before).
  - **Needs device test:** reading 0.75 and 2 from the sofa; the code screen at start-up on the Wyse with
    the family's remote; that the code screen survives the daemon restarting the launcher.
- **Voice to text (7 December 2026; `launcher_core::voice`, `launcherd/src/voice`, `launcher/slint/README.md`
  "Voice"):** offline, no cloud. The voice button on Home, or the Speak key on Tenfoot's keyboard, opens the
  microphone; "Listening…" shows on every screen while it is open. In a text field the words are typed in;
  elsewhere "open <app>", "go home", "settings" and "search <words>" work, and anything else shows what was
  heard with "Try 'open' and an app name." Settings, "Voice": on/off, the model download, the microphone,
  and a link to Buttons for hold or tap.
  - **Engine: whisper.cpp** (`base.en`, 5-bit, 60 MB), through `whisper-rs` behind the `launcherd` feature
    `voice` (off by default; `npm run dist -- -Voice`). Compared on this laptop with 272 of the generated
    samples each (below); "dyn" is a window cut to the phrase (the sound plus 2.5 s):

    | engine | size | word accuracy | ms per phrase (4 threads) | ms (1 thread) |
    |---|---|---|---|---|
    | Vosk small 0.15 | 41 MB zip, 68 MB unpacked, plus a 26 MB DLL and 26 MB libstdc++ | 35.0 % | 438 (1 thread) | 438 |
    | whisper tiny.en q5_1, dyn | 32 MB | 33.6 % | 148 | 480 |
    | whisper tiny.en q8_0, dyn | 44 MB | 37.5 % | 111 | – |
    | **whisper base.en q5_1, dyn** | **60 MB** | **47.4 %** | **279** | **946** |
    | whisper tiny.en q5_1, full 30 s window | 32 MB | 51.1 % (75 files) | 2014 | – |
    | whisper base.en q5_1, full 30 s window | 60 MB | 55.6 % (75 files) | 4093 | – |

    Why: base.en with the short window is the most accurate choice that stays fast (the full window is
    15 times slower for a few points); it understands open speech (Vosk's pure-Rust port takes only fixed
    grammars, and the Vosk DLL alone breaks the size budget); MIT licence (Vosk: Apache 2.0); it builds
    into `launcherd.exe` with no extra DLL. The cost: building needs CMake and libclang (`pip install
    cmake libclang`; `CMAKE`, `LIBCLANG_PATH`), and the cmake crate leaves whisper.cpp unoptimised on
    MSVC (ten times slower) unless `crates/launcherd/voice-msvc.cmake` puts `/O2` back
    (`.cargo/config.toml`). It is built for AVX without AVX2, FMA or BMI2, so it runs on the Wyse's
    Jaguar cores. A short window makes whisper repeat itself ("Open YouTube. Open YouTube. …");
    `collapse_repeats` keeps the phrase once (a wider second try was measured and did not help).
  - **The model is never bundled:** Settings offers "Voice: download the speech model, about 60 MB" from
    a pinned Hugging Face commit with a pinned SHA-256 and size; it is written as `.part` and kept only
    when both match. Nothing downloaded is run. Without it: "Voice needs the speech model. Download it in
    Settings."
  - **Privacy and lightness:** only the daemon opens the microphone (rule 1), only while listening (tap:
    until a 1 s pause, 6 s of nothing or 15 s; hold: until let go, at most 20 s), and closes it when an app
    comes to the front. Recognition runs on its own thread (at most 3 of 4 cores), loads the model for one
    phrase and frees it afterwards (nothing stays in memory). No microphone: "No microphone was found…".
  - **Recognition test** (`cargo test -p launcherd --features voice --release --test voice_samples --
    --nocapture`): 816 WAVs from `scripts/make_voice_samples.py` (51 phrases from `tests/voice/phrases.txt`,
    four of the owner's Piper voices, normal and fast, clean and with TV noise at 10 dB). It skips with a
    plain message without the feature, the samples or the model. "commands" is the share of phrases that
    did the right thing (`interpret` against `tests/voice/tiles.txt`). This laptop, base.en q5_1:

    | voice | speed | noise | words | commands | ms |
    |---|---|---|---|---|---|
    | voice A | fast | clean | 64.0 % | 62.7 % | 319 |
    | voice A | fast | noisy | 57.3 % | 66.7 % | 315 |
    | voice A | normal | clean | 60.0 % | 64.7 % | 330 |
    | voice A | normal | noisy | 64.7 % | 66.7 % | 328 |
    | voice B | fast | clean | 4.7 % | 33.3 % | 310 |
    | voice B | fast | noisy | -0.7 % | 31.4 % | 312 |
    | voice B | normal | clean | 2.0 % | 31.4 % | 322 |
    | voice B | normal | noisy | -6.0 % | 29.4 % | 323 |
    | voice C | fast | clean | 76.0 % | 70.6 % | 322 |
    | voice C | fast | noisy | 76.0 % | 80.4 % | 323 |
    | voice C | normal | clean | 74.0 % | 74.5 % | 329 |
    | voice C | normal | noisy | 76.7 % | 82.4 % | 331 |
    | voice D | fast | clean | 62.0 % | 54.9 % | 325 |
    | voice D | fast | noisy | 48.0 % | 47.1 % | 321 |
    | voice D | normal | clean | 73.3 % | 62.7 % | 336 |
    | voice D | normal | noisy | 62.0 % | 52.9 % | 332 |
    | **all** | | | **49.6 %** | **57.0 %** | **324** |

    The generated voices are character voices and hard: Vosk understood 3 % of voice B and 10 % of
    voice D too, so those samples say little about real speech. Noise at 10 dB costs only a few points.
    Common misses: short app names heard as other words ("Kodi" → "code it", "Plex" → "Prx"), "go home"
    heard as "give him", and loops that keep only part of the phrase ("find find find"). The test fails
    below 50 % commands right (a guard against getting worse).
  - **App names (8 December 2026):** the hint (whisper's prompt) now names each tile once (case aside),
    in the home screen's row order (only apps that have a tile; every app without a `rows.json`), and
    as many as fit in an estimated 192 tokens, whole names only. whisper.cpp keeps only the last 224
    prompt tokens and silently drops the start, so a long list or long non-Latin names used to lose the
    first tiles; before, the hint was the first 40 apps by id, with no limit on its length. The
    estimate errs high (a token per UTF-8 byte outside ASCII). The matcher hears names better:
    accents do not count ("pokemon" opens Pokémon TV, "musica" Música, "strassenfeger" Straßenfeger),
    an English silent final "e" is dropped when comparing sounds ("code it" opens Kodi), and "search"
    with words that sound like a tile's name (score ≥ 0.86) searches for the name as the tile spells it
    ("search streamio" looks for Stremio; "search cartoon" stays as said). Names come only from the
    user's tiles. Measured by replaying recognizer transcripts through the matcher
    (`tests/voice/misheard.txt`, 56 lines: names heard right, misheard, in other languages, and
    controls that must not open anything): **before 49 of 56 (87.5 %), after 54 of 56 (96.4 %)**; the
    test fails below 95 %. Still missed: "Prx" for Plex and "give him" for "go home". The generated-
    speech test above was not rerun (this PC has no voice build, model or voices); its 13-tile prompt
    is the same as before, so only the matching changed.
    - **Needs device test:** the new matching and the row-ordered hint with real voices and the
      family's tiles on the Wyse; the sample test's numbers after this change on the voice build PC;
      whether a hint near 192 tokens slows recognition on the Wyse.
  - Tests: matcher unit and property tests and `collapse_repeats` in `crates/core`; the endpointer,
    resampler, WAV reader and run loop with fake microphones and a fake recognizer
    (`launcherd/tests/voice.rs`); `launcher/slint/tests/voice.rs` (words into the keyboard, the Speak key,
    OK/Back/Home while listening, every command, search into the app library, the Settings view); the
    Settings Voice view is in the contract and stress tests and a voice race is in the races test.
    Pictures: `cargo test -p tenfoot-ui --test voice_shots -- --ignored` (`shots/slint/voice/`).
  - **Not done:** a "Say something" test button in Settings; voice outside Home with the voice button (the
    daemon listens to the button only on Home; the Speak key works in any text field); a different model
    choice in Settings; a model update path (a new pin means a new download).
  - **Needs device test:** recognition time on the Wyse (expected about 1–3 s for a phrase from the
    1-thread numbers; whether the UI stays smooth while 3 cores recognize), a real USB microphone and
    a voice remote (which capture device Windows offers, its sample rate), real voices from across the
    room, the endpointer's thresholds with a TV playing, the download on Tiny10 (TLS through the
    platform verifier), and the overlay and Settings view at 1.5× and 2× on the TV.
- **Visual redesign, step 1 (tokens and states) done** (`docs/handoff/visual-redesign-prompt.md` §5.1):
  - Six type roles (`font-size-micro/body/label/title/display/clock`, 0.9/1.15/1.35/1.8/2.6/7.4 rem) with
    floors after scaling (no text under 0.75 rem, no label or larger under 1 rem); the clock is fixed and
    never scales. `font-size-small` stays as the shell-pack API's name for micro.
  - Spacing roles documented; radii per skin (the skin's `tile` is the control radius); the system
    screens use the Neutral radii 0.6/0.8/1.0 rem. Every skin's surfaces are lighter than its background
    (a test), and the shared controls draw a hairline top edge (`TopEdge`).
  - State contract: the accent is the focus ring only. New colour roles `selected` / `onSelected` in
    `SkinV1` (old skins, TVL1 and TVL2 codes still load: a dark skin gets #d9dde3/#14171c, a light one
    #1f3d68/#ffffff), in the colour editor, the contrast warnings and the theme-code contrast floor
    (7:1). Chosen chips, On pills, the keyboard's Shift/Caps, "In use" and "Chosen" use the selected fill
    with a drawn check mark (`CheckMark`); Off pills and unchosen chips are quiet; primary buttons and
    Done lose the accent; unfocused labels are muted; unfocused app art is at 0.85 opacity; the accent
    ring is max(6 px, 0.3 rem); focus scale 1.05. Big & Clear keeps its fill swap.
  - New skin colours for all five shells (prompt §3.4). Meadow is light now: its background is a lighter
    sky (#86b8e6, so even text on it would read at 8:1), its warning #862516 (7.1:1 on its surfaces), and
    its accent is the dark green ring #1c5c2e. Its bar controls sit on light trays so the ring never
    meets the blue (`tests/menu_shells.rs` `meadow_ring_sits_on_surfaces`). Every pair is recomputed by
    `cargo test -p launcher-core palette_table -- --nocapture`.
  - The system screens (Settings, Buttons, Network, Icons, Add an app, Themes, Setup, the code screen,
    the voice overlay) draw in the fixed Neutral palette (`theme::system`) with the skin's accent as the
    ring where it keeps 3:1 there, else the Neutral text. The home shells keep their skins.
  - **Not done (steps 3–4):** shell art; see the redesign prompt.
  - **Needs device test:** the new sizes and the 6 px ring from the sofa; Meadow's light look on the TV.
- **Visual redesign, step 2 (the system screens) done** (prompt §3.5, §3.6, system parts of §3.3/§3.8):
  - Shared grammar in `ui/core/controls.slint`: `ConsoleFrame` (a left rail with drawn line glyphs
    showing where you are, never focusable, plus a right pane with Back, title and an optional action),
    `TaskFrame` (a centred card for code entry, button capture, a question and no adapter), `Section`
    (title, hairline rule, `space-xl` between sections), `PushRow` (label, hint, value preview, chevron),
    `NoteRow` (info glyph), `StatusLine` (waiting dots or warning glyph), `ToggleRow`/`ChoiceRow` with
    `disabled` (a taken widget place is a hairline chip said as "taken", not "(taken)"), `CodeEntry` with
    `CodeSlots` (a marker under the next slot, the warning's room kept, a warning edge on the card).
  - Continuation cue: when a pane, card or the setup body runs past the screen, the next row peeks out of
    a static fade (`ui/core/art/fade-neutral.png`, made by `scripts/make_system_art.py` from the Neutral
    background token). The core scrolls with a larger margin (`scroll-margin`), so the row after the
    focused one shows.
  - The Neutral chosen fill is toned down to #3a4352 with #f2f4f8 on it (9.1:1, ring 6:1 on it) so a
    chosen chip is never brighter than the focused item; `palette_table` passes.
  - Screens: Settings (list with value previews, General, Widgets, code, code asks, Voice, and the new
    **Updates** view), Buttons (list, capture, confirm), Network (status card, list with Forget inside
    each row, password, code, no adapter), Icons, Add an app (rail of the four ways; the website and
    program forms show the tile they will make, name and letters from the same rules as adding), Themes
    (section rules, chosen roles and swatches in the chosen grammar with a check badge, Marquee's mini
    band in its own colours), the start-up code screen, the setup wizard (step strip, title at title
    size, a way out while loading, the look card side by side at 2×), the keyboard (room for Done's
    ring at 2×) and the voice overlay (quiet edge, the line at body size).
  - **Updates** (Settings → Updates, behind the settings code): the version, Check for updates, the
    download's progress, the result in plain words, Install when ready, Go back to the previous version,
    and a daily automatic check (off by default), over `update {action}` and `updateStatus`. The
    offline link answers with a sample (Check finds 0.2.0).
  - Themes quiets the launcher's notice while it is open (the import sentence showed twice); another
    notice shows as a line under its header.
  - The contract test's clipped-text check now also catches a wrapping label squeezed narrower than its
    longest word. `tests/shots.rs system_screens` writes every system view at 0.75×, 1×, 2× and Lite 1×.
  - Left: no countdown on the capture card (it needs a ticking timer: an idle change). The setup footer
    keeps Next, Skip, Go back on the left (moving Next to the right would change the spatial walk).
  - **Needs device test:** the rail and panes from the sofa at 1× and 2×, the fade's look on the TV,
    Updates against a real release, the Themes preview pinned while scrolling.
  - **Needs device test:** the new sizes and the 6 px ring from the sofa; Meadow's light look on the TV.
- **Visual redesign, step 3 (the five home shells, placeholders, shell art) done** (prompt §3.7–§3.9):
  - **Living Room:** Dusk recomposed (quiet dark corner behind the clock, warm lamp light from the top
    left, the warm disc moved to the lower right); docks stand on a shelf (a printed shadow picture and a
    warm top hairline). Monogram tiles are plain; the colour lives on the badge. The focused tile gets a
    light lift on its face, the shadow picture and the ring, so it is the brightest tile whatever the
    other apps' colours are. Clock Lexend 500, capped at 6.6 rem, in a softer ink.
  - **Marquee:** a theatre, not cards in a list. Menu words at title size split by hairlines, a stage of
    16:9 cards under a printed spotlight cone (tinted by the app or the accent: the stage-light option),
    a vignette and a row of static bulbs, and a readout strip at the bottom right. The ghost "+" is gone.
    The card art gives up height first, so one whole card always fits the stage (2× text).
  - **Meadow:** era chrome instead of trays. The start panel is a window standing on the taskbar
    (gloss title bar holding the clock, white body, pale footer), flyouts are real windows with title
    bars, the taskbar is a gloss bar with a green Settings pill on a light bezel and a pale notification
    area. Radii 10–12 px. The dark green ring meets only light surfaces (`meadow_ring_sits_on_surfaces`).
    A flyout's first app stays level with its group (so Left goes back to it); a long list rises only
    that far and scrolls inside its window.
  - **Reactor:** a printed room (scanlines baked in), a calmer static orb that lifts 0.4 rem and
    brightens only while a menu entry has the focus (y and opacity, 150 ms, off in Lite), glossy
    bevelled blades without a focused fill, the clock in a hairline frame with an "N apps" status line.
  - **Big & Clear:** skin text scale 1.25; fill-swap focus kept; the line is centred when short; the
    focused name at title size (no display-size echo); the hint gives its place up first at the largest
    text sizes so nothing clips.
  - **Placeholders (§3.8):** monogram tiles (the app colour at 18 % over the strong surface, letters in
    the text colour, a corner fold; a Rust test checks ≥7:1 for 15 face colours in every skin); one
    quiet "Add an app" tile at the end of the first row (Big & Clear: of the line); no apps at all: the
    add tile plus one line of help in each shell; "N apps" never counts the add tile ("No apps yet").
  - **Shell art** (`scripts/make_shell_art.py`, `themes/default/wallpapers/make_wallpapers.py`, all
    original): shelf-shadow 4.7 KB, soft-shadow 7.4 KB, cone 31.3 KB, vignette 8.4 KB, spot 9.6 KB,
    gloss-bar 0.2 KB, gloss 0.2 KB, glow 4.3 KB, halo 9.0 KB, orb 23.4 KB (was 45.3 KB), hills 25.8 KB,
    room 124.0 KB, dusk 64.0 KB (was 70.2 KB). About 0.32 MB of shell art in all.
  - **Changed expectations:** the add tile at the end of the first row; Meadow's slot names and its side
    slot is Small (taskbar); Big & Clear's tile width follows the full text scale (skin × owner);
    Marquee's stage is a card grid. `tests/stress.rs` `nothing_half_grown` takes the row's plain size from
    the unfocused tiles (a two-tile row, now common with the add tile, tied grown against plain).
  - **Focused item brightest and most elevated (screenshots at 0.75×/1×/2×, Lite, sample, forty, no
    apps, long names; `cargo test -p tenfoot-ui --test shell_shots -- --ignored`):** Living Room yes
    (lift, shadow, ring); Marquee yes (amber band or the ring and shadow on the lit card; unfocused cards
    at 0.85); Meadow yes (deep blue fill and ring on white); Reactor yes (ring, glow picture, unfocused
    blades muted); Big & Clear yes (accent fill swap).
  - **Left:** Living Room's settings-style symbol tiles (Wallpaper, Themes) have faces about as light as
    the lifted focused tile; the ring and shadow still carry focus. Meadow's notification area leaves
    space when the weather is missing. Meadow's flyouts show two or three apps at a time for the lower
    groups, with no scroll cue yet.
  - **Needs device test:** smoothness on the Wyse software renderer of Marquee's card glide and stage
    fade, Reactor's orb lift, Living Room's lift fade and dock slide, Meadow's flyout fade; the printed
    room and cone pictures at 1080p on the TV; Meadow's gloss chrome and Dusk's lamp from the sofa.
- **Visual redesign, step 4 (empty states, polish, the review set) done** (prompt §3.8, §5.4, §6):
  - **Step 3's leftovers:** "Add a row" has its own drawn glyph (two rows of tiles and a plus; "add-row"
    symbol). Living Room's launcher tiles (Settings, Wallpaper, Themes, Add a row) have plain faces, so
    the lifted focused tile is the brightest. Meadow's fly-outs scroll so the next app peeks out of a fade
    at the bottom (and the one above out of a fade at the top), never over the focused app. A chip
    without a picture ("No weather yet") no longer keeps an empty square (Meadow's notification area,
    Living Room). Marquee keeps two whole lines of cards on the stage for a row longer than one line (the
    art gives up height, down to 0.2 of the card's width), so its last line never sits alone; the stage
    also leaves room for the focused card's growth, so the ring is never clipped (it was 3 px at 2×).
  - **Step 2's leftovers:** the Buttons capture card counts down in a large numeral (a once-a-second
    timer that runs only while a capture waits, stopped with it; `tests/buttons.rs`
    `the_countdown_ticks_only_while_listening`). The Living Room's notice uses the core notice's
    grammar (a warning hairline, body text), not a ring-thick warning edge that read as focus.
  - **Empty and placeholder states (§3.8), checked on every screen:** Add an app's empty search says
    "Nothing found. Try a shorter name, or add it as a website." with one button, "Add it as a website"
    (the searched words become the tile's name); an empty list of apps on this PC offers "Add a program
    or shortcut". A new view, `add-app` `nothing`, shows it (and is in the contract test). Themes shows a
    shell with no miniature (a shell pack) as its wallpaper and its name, not as a Living Room. The
    others were already in place (monograms, the add tile, no apps, weather before online, no adapter,
    code slots, waiting lines).
  - **Continuation cues everywhere:** the console and task frames and the setup body now also fade at
    the top once scrolled; Marquee's and Reactor's menu columns fade where words run off the screen;
    Living Room docks fade at an end that runs past the dock (not on the side where the focused tile
    stands at the edge). The pictures are `fade-neutral(-up,-left,-right).png` from
    `scripts/make_system_art.py`, tinted to each shell's colour (`colorize`).
  - **Accessibility review findings fixed:** Marquee's unfocused cards dimmed their names with the art
    (6.0–6.4:1): only the art steps back now. Reactor's unfocused blades did the same (6.5:1): the face
    is fainter instead and the words keep full strength. The Marquee 2× ring clipping and the cut
    heading on setup's text-size step at 2× (top fade) above.
  - **Motion and Lite:** every `animate` in the Slint UI is x, y or opacity, with `motion-focus` (150 ms)
    or `motion-screen` (200 ms), off with reduced motion; growth is `focus-scale` (capped at 1.06).
    Nothing runs while idle (the orb only moves with focus; the countdown only during a capture). Lite
    keeps movement and fades and drops the shadow pictures: the owner's plan amendment ("in Lite mode
    only movement and fades are animated") wins over the prompt's "movement stops".
  - **Contrast, recomputed:** `palette_table` (launcher-core) already covered every §3.4 pair. New:
    `ring_shows_on_every_tile_colour` (tenfoot-ui) checks the ring against every app colour, monogram
    plate and Big & Clear's accent fill in every skin and on the system screens with each skin's accent
    (the ring or the gap under it must differ from the tile by 3:1; weakest 3.29:1); the tile colours
    are read from `ui/tokens.slint`, and the monogram test now reads them there too.
  - **Pictures:** `tests/shots.rs system_screens` and `tests/shell_shots.rs` write 0.75×, 1×, 1.25× and
    2×, full and Lite (shells: menu, app, and the second row's last app).
  - **Install budget:** Slint embeds the pictures as their files (`include_bytes`), so the program grows
    by their size: all shipped pictures are 0.50 MB (0.24 MB in the UI, 0.27 MB of theme wallpapers);
    step 4 adds four fades of 0.16 KB each. The program files were 28.6 MB at Wave 4, so they stay under
    30 MB (the rollback copies are the owner decision above).
  - **Changed expectations:** none of the tests; the add-app library's empty note is new text.
  - **Left after step 4, now fixed** (the leftovers pass, 8 December 2026; pictures in
    `shots/redesign-5/`):
    - *Emoji titles (blocking):* the software renderer draws colour-emoji glyphs in their own colours, so
      a row named "🎵" drew Segoe UI Emoji's dark note (1.35:1 in Living Room). The app now puts Segoe
      UI Symbol after Segoe UI in the system-UI font family (`src/fonts.rs`, Slint's
      `unstable-fontique-012`), so emoji it has draw as monochrome text in the text colour (Living Room
      18:1, Meadow 9.1:1, Reactor 7.5:1, Marquee 13:1). Without the font it prints a `MISSING:` line.
      Monograms skip emoji ("🎬 Films" gives "F"). Regression test: `tests/emoji.rs`
      `an_emoji_title_reads_at_seven_to_one` (every shell, ≥7:1). Emoji that Segoe UI Symbol lacks still
      draw in colour.
    - *Setup:* the page is centred and narrower; Next, Skip this step, Go back stand at the bottom
      right in that order, so Down from the content still reaches Next first (the walk is unchanged;
      `keyboard_choice_in_setup` now also checks that Down reaches Next). The look step shows the real
      miniatures from Themes (`MiniHome`), and unchosen cards no longer say "Not chosen" (the spoken
      label keeps it).
    - *Themes:* one column at large text, each look a row with its picture beside the words and "In
      use" under the name. The miniatures use the plain monogram grammar (strong surface, tinted badge,
      corner fold) of `placeholder.slint`.
    - *Icons → colour:* "Chosen" is a chip with a check mark; "Easy to read" now means ≥7:1, the
      text floor ("Readable" from 4.5:1, test `easy_to_read_means_the_text_floor`).
    - *Updates and Voice:* the version and status lines and the speech model's lines are in status
      rows (`StatusRow`), not loose paragraphs.
    - *Buttons:* a value preview gets 26 rem before it wraps (was 16).
    - *Big & Clear at 2×:* the cut edge tiles fade into the background behind the chevrons.
    - *Marquee at 2×:* the art gives up height so the next card peeks out of a fade at the bottom.
    - *Living Room:* Dusk's warm disc rises from the top edge between the clock and the status chips,
      clear of every panel at 1× and 2× (`make_wallpapers.py`).
  - **Changed expectations (leftovers pass):** none of the tests changed; one assertion was added (setup
    Down reaches Next). Intended moves: the setup footer's place and the page width, the look step's
    pictures, the "Not chosen" text gone, Themes' 2× list.
  - **Still left:** Themes' big preview at 2× scales its text with the setting (the weather wraps and
    the tiles are cut at the bottom); emoji outside Segoe UI Symbol stay in colour; the Meadow and
    Marquee miniatures show their unfocused names faintly (they copy the shells' muted names at
    miniature size).
  - **Needs device test:** the fades' colours over the real wallpapers (they are tinted flat colours),
    the countdown's tick on the Wyse, Marquee's two-line stage and Meadow's fly-out scrolling from the
    sofa, and the whole review set on the TV at 1× and 2×.
- **Needs device test:** all of it.

### Wave 4 back end: the installer and the signed updater (7 December 2026)

Specs: plan-amendments "Installer", "Updates from GitHub Releases", "Windows updater, signed", "Lightness
budget". The Settings screen for updates came with redesign step 2 (Settings → Updates).

- **Installer** (`installer/`): NSIS 3.13, portable, fetched by `installer\get-nsis.ps1` into `.tools\`
  (gitignored) and checked against a pinned SHA-256 (no install, no admin rights). Why NSIS: the owner's
  plan names it, it builds per-user installers with a silent mode and a tiny stub, and it was already
  written for the Tauri build. Rewritten for the Rust build: `tenfoot.exe` (Slint, fonts built in),
  `launcherd.exe`, `launcherctl.exe`, the setup scripts, icons, the app library, the bundled wallpapers and
  the font licences; no WebView2. Checks 64-bit Windows 10+ (stops) and Windows PowerShell (warns) with
  `MISSING:` lines (also in `%TEMP%\Tenfoot-install.log` for silent installs). `/S /UPDATE` for the
  updater (restarts Tenfoot at the end, also after a failure); keeps itself and the replaced version's
  installer in `versions\`; uninstall as before (shell mode and autolaunch off first, safety net) plus the
  updater's downloads, settings kept unless asked or `/PURGE`. `npm run dist -- -TenfootOnly [-Installer]
  [-Release]` builds and stages only Tenfoot (`build-dist.ps1` now builds the Slint `tenfoot-ui`, not Tauri).
  `installer\build.ps1` refuses a version other than launcherd's, `-Release` refuses the placeholder key,
  and it writes the update manifest `dist\tenfoot-update.json`. `-TestBuild` makes a variant with no
  registry, no shortcut and no other program stopped or started, for checks on a build PC.
  - Sizes (this PC, software renderer, no voice): the installer is 8.6 MB (unsigned); the program files
    are 28.6 MB (tenfoot.exe 17.5, launcherd 6.5, launcherctl 5.6). Installed it is 37.3 MB, because it
    keeps a copy of its own installer for rollback, and about 46 MB after the first update (two kept
    installers). That is over the 30 MB budget once the rollback copies count: **owner decision** (keep
    one installer only, shrink launcherctl, or count the program files alone).
  - Install/uninstall check on this PC: the `-TestBuild` installer, run silently into a temp folder:
    install (exit 0, 37 files), updates 0.1.0 -> 0.1.1 -> 0.1.2 with `/S /UPDATE` (the `versions` folder
    keeps the newest two), a rollback by running the kept 0.1.1 installer (version file back to 0.1.1),
    then `Uninstall Tenfoot.exe /S` (exit 0, folder gone). The Tenfoot registry keys and the Start-menu
    shortcut were absent before, during and after. The real (registry) build: **needs device test**.
- **Updater** (`crates/launcherd/src/update/`, `supervisor/update.rs`; contracts §3, §4, §8, §9):
  - Release files: `Tenfoot-Setup-<x.y.z>.exe`, `tenfoot-update.json` (`{schema: 1, version, file, size,
    sha256}`, `file` must be exactly the installer's name) and `tenfoot-update.json.minisig` (Ed25519,
    minisign's prehashed format; checked with `minisign-verify`, no other crypto). Read from
    `github.com/<repo>/releases/latest/download/`; the installer from `releases/download/v<x.y.z>/`.
  - The public key is `crates/launcherd/src/update/release-key.pub`: **a marked placeholder** until the
    owner puts the real one in (`docs/releasing.md`). With it, `canUpdate` is false and nothing is fetched;
    `TENFOOT_RELEASE=1` (`npm run dist -- -Release`) makes `build.rs` fail with a `MISSING:` line. No real
    key was made; tests make a throwaway key pair at run time (`minisign` crate, dev only).
  - The check is a background job (ureq, HTTPS only, Windows certificate store, byte limits on everything);
    the download goes through a `.part` file, kept only with the manifest's size and SHA-256, otherwise
    deleted. The installer is hashed again just before it runs. It runs only at home with no app open
    (`waiting` until then; an automatic install also needs 10 minutes without a button press), silently
    and detached, and the daemon leaves; the installer starts Tenfoot again. `TV_LAUNCHER_LAPTOP_TEST`
    refuses to run any installer, and so does a launcherd that is not in a `...\Tenfoot` folder.
  - Probation and rollback: `%LOCALAPPDATA%\tv-launcher\updates\state.json` remembers the install; the
    first `ready` from the new UI confirms it (and the download is deleted); the session's third failed UI
    start in a row (when it starts the safe theme) runs the kept previous installer, and the automatic check
    then skips that version. `update {rollback}` does the same by hand.
  - Automatic check: `config.json` `updates.automatic`, off by default, at most once a day, not in the
    first 5 minutes after a start; a failed check is only a status and waits for the next day.
  - Protocol: `update {action: status / check / install / rollback / settings{automatic}}` (replaces the
    bare `update`), `updateStatus {status}`, `CtlRequest::Update` with `CtlResponse.update`; `launcherctl
    update status | check | install | rollback | auto on|off | verify <folder> [--key]`; `launcherd --version`.
  - Tests (no network, nothing installed): `launcherd` unit tests in `src/update/tests.rs` (bad signature,
    other key, changed manifest, garbled signature, bad hash, wrong size both ways, interrupted download,
    offline, newer/older/same, skipped version, reused download, strict manifests, kept versions, the
    record; properties: version text and order, manifest round trip, any byte changed in a signed
    manifest or its signature is refused, no panics on any input), `src/update/http.rs` (a local
    127.0.0.1 server: whole body, a body that breaks off, over the limit, 404 vs no server, plain HTTP
    refused) and `tests/update.rs` on the run loop (check then install and leave; up to date; bad
    signature; bad hash; wrong size; interrupted then completed; no network without a notice; no install
    while an app is open, then at home; a swapped installer is not run; a refused installer keeps Tenfoot
    running; the daily check; the quiet time; confirmation; automatic rollback after 3 failed starts and
    nothing without an update; rollback by hand and its refusals; an installer that did not take;
    `launcherctl` answers and `update verify`; progress off the loop; a build without the key).
  - **Not done:** the Settings screen ("Check for updates", progress, "Go back to the previous version",
    the automatic switch): the messages are ready. A daemon that crashes itself after an update is not
    rolled back (only failed UI starts count). Retiring `launcher/src-tauri` and `launcher/ui` (later).
  - **Needs device test:** a real release end to end on the Wyse (check, download over Tiny10's TLS,
    install, restart, confirmation), the installer outliving the daemon in shell mode and from the
    autolaunch task (job objects), rollback after a deliberately broken UI, SmartScreen on an unsigned
    installer, the update's restart from the remote's point of view (how long the screen is gone).

### Installed PWAs in "Add an app" (9 December 2026)

- **Done:** "Add an app" recognises an installed web app's Start-menu shortcut (target
  `chrome_proxy.exe`, `msedge_proxy.exe`, `brave_proxy.exe` or the browser, with `--app-id=<id>` and
  optionally `--profile-directory=<p>`) and saves it as a web-app tile in the person's own browser profile
  (`profile: {userProfile}`, `installedAppId`; the real-app test's finding that `--app-id` was never set and
  always ran in Tenfoot's empty profile). The `.lnk` is read in pure Rust (`launcher_core::shortcut`, no
  COM); fixtures made by Windows' own shortcut writer, with the machine's data stripped, are in
  `crates/core/tests/data/shortcuts/`. The launch hands over to a running browser like a shortcut, Home
  closes only the app's window, and another browser never stands in. "Add an app" no longer hides apps whose
  names merely contain "website", "support" or "help" (Website Builder, SupportAssist): those words hide a
  shortcut only as its last word ("Example Help", "Help and Support"), and Store apps are never hidden.
- **Tested:** unit and property tests on the parser (fixtures, any bytes, damaged files), the tile, the
  arguments, the run loop with a running browser (hand-over, Home closes window 81 only, not the browser's
  own window) and with the browser missing.
- **Needs device test:** a real installed PWA (Chrome and Edge) launched from its tile, with the browser
  already open and closed: in front, full screen, Home closes only the app window. Not run live here: the
  owner forbids opening signed-in or work apps, and installing a test PWA needs clicks.

### Basic now playing (9 December 2026)

- **Done:** the daemon reads the system's current media session through `MediaSessions`
  (`windows/media.rs`: `GlobalSystemMediaTransportControlsSessionManager` through WinRT, the `windows`
  crate, no PowerShell): app, title, artist, album, playing or paused, which buttons the app allows, and
  the album art, written as one small JPEG (at most 256 pixels; a PNG until 9 December) in `<config>/cache/now-playing/`, a new
  file per track, the old one deleted. One worker thread (`launcherd::media`) owns it; the run loop only
  sends it commands, so the heartbeat never waits. It follows Windows' events (sessions, current session,
  media properties, playback info), reads once after a burst (150 ms), and sends `nowPlaying` only when
  what the card shows changed. Without events it looks every 5 s, only while home shows. While "Show
  what's playing" is off nothing runs: no events, no reads, no picture (the art is deleted).
- The UI: a now-playing card under the clock and date on the Living Room and One row homes (art or a note,
  title, artist, one line each with an ellipsis, and only the buttons the app allows: previous,
  play/pause, next; reached with the remote, Up from the rows), on the skin's surface with skin tokens
  only. The rows do not move. Lavender's banner shows the same, with its progress line since 11 December
  (below). The setting is "Show what's playing" in Settings, Home screen widgets, off by default
  (config.json `showNowPlaying`). There is no widgets step in the setup wizard, so it is only in Settings.
  The buttons send the frozen `media {action}`; protocol additions in `docs/contracts.md`.
- **Tested:** the worker's rules on the fake (off runs nothing, events, new track new picture, no change
  no message, stopped hides, off unwatches and deletes, buttons only while on, the poll only at home
  without events, bursts read once); the run loop (setting saved and passed on, buttons, resent after
  `ready`, home and app); the UI (switch, card, buttons, Home from the card, card going away with the
  focus on it, Lavender's banner); the shell contract test with the card at 1x, 1.5x, 2x and Lite
  (views `now-playing` and `now-playing-long`: a long title in Japanese, English and an emoji, an artist
  with Cyrillic).
- **Run on the build laptop** (`crates/launcherd/tests/real_media.rs`, by hand, Spotify started for it
  and closed after): the session read (Store app id, title, artist, album, paused, all four buttons
  allowed), the thumbnail read (204 KB, made into a 157 KB PNG), 14 events while watching, and
  play/pause accepted twice through the session; the state read 2 s after each still said paused, so
  whether the toggle reached playback is not confirmed. Not run here: the daemon and the UI together
  with a real session, and a browser video.
- **Needs device test:** whether play/pause, next and previous really change what plays; the Wyse with Tiny10 (the WinRT media classes may be missing: the card then never
  shows and the log says so), Spotify and a browser video there, the remote on the card's buttons, and the
  cost of the worker while music plays.
- **The song's position (11 December 2026):** the daemon also reads the session's timeline (start, end,
  position, last updated; WinRT's 100 ns units made milliseconds) and follows `TimelinePropertiesChanged`.
  `nowPlaying` gains `positionAt` (unix ms of the player's last update) beside `positionMs` and
  `durationMs`, all three only when the track has a length. Lavender's banner draws its progress line from
  them: counted on from `positionAt` while playing, never past the end, still while paused, hidden when
  the position is not known. Its timer (one tick a second, a token) exists only while the line shows and
  runs only while the song plays and the line is not full; coming back to Lavender catches up the time
  spent elsewhere. No design shows elapsed and total times, so none are drawn. **Tested:** the timeline
  conversion, the worker on the fake (new position sent, same position not, paused, past the end, none),
  the wire format (an old message without the fields still parses), and the UI with mock time (moves 3 s
  while playing, frozen while paused, stops full at the end, hidden when unknown). **Needs device test
  with Spotify and a browser:** whether each player gives a timeline and `LastUpdatedTime`, how often it
  raises the event, and whether the line keeps pace (`real_media` prints the position twice, 3 s apart).

### Testing additions (8 December 2026; plan-amendments "Testing additions")

Each one writes its results to a file, so the same scripts run on the Wyse. Details in
`docs/testing.md` and `docs/testing/`.

- **Mutation testing** (`scripts/mutants.ps1`, `docs/testing/mutants.md`): the core run (config,
  apps, rows, catalog, TVL1/TVL2 codes, button map, the settings-code gate) found 133 missed mutants
  of 622 (423 caught, 53 unviable, 13 timeouts). 21 new unit tests (and more cases in three) cover them; the rest have a
  one-line reason each (equivalent or unreachable). The focus-walk and gate runs were stopped by the
  session's memory guard after their baseline (5 of 146 tested, all caught): **still to run**, with
  `-Jobs 1` on a build PC with nothing else running.
- **Real-window test** (`scripts/real-window.ps1`, a test app in `launcher/slint/examples/`): the
  real release daemon (laptop-test mode) and window start an app from a tile, Home through
  `launcherctl inject` closes it, an app that ends by itself goes back to its tile: 11 of 11 checked
  steps pass. Who is in front could not be read (desktop locked, no foreground window): run again
  with the desktop in use. `tenfoot.exe` gained `--open <screen[:view]>`, `--tour <ms>` and
  `TENFOOT_TEST_STATE` (its screen, focus and visibility written to a file) for these scripts.
- **Accessibility tree** (`scripts/a11y-tree.ps1`): 49 views read through UI Automation, read only;
  every focusable item has a name, nothing to fix. The focused-element check needs the desktop in
  use; Narrator and NVDA on the Wyse remain the real test.
- **Soak with a memory log** (`tests/soak.rs`, `docs/testing/soak.md`): the first 50-minute run
  stopped at step 6 454 on a real bug, now fixed: Meadow, the focus deep in a long fly-out, the rows
  rewritten (the daemon reconnecting), and the focused app sat clipped below the fly-out's edge with
  no ring in view (it reported its place only on a change; now also when it is made; regression
  test `races.rs` `meadow_rows_rewritten_under_an_app_deep_in_its_fly_out`). The second run stopped
  at step 37 387 on another, also fixed: the menu shells' Settings entry, focused while rows were
  added, stopped being the entry on show, so Reactor's column scrolled away from it (regression test
  `races.rs` `reactor_settings_stays_on_show_when_rows_are_added`). Both came from the new
  worst-case data sets in the random steps (200 apps, long names). The third run stopped at step
  58 156 on a test bug: the random "mouse Home" step clicked the first thing labelled "Home", which
  on the Buttons screen is the Home action's row; it now clicks the mouse's Home button itself.
  The fourth ran the full 50 minutes: 126 282 steps, every rule held. Its private bytes' lows rose
  (42.7 MB after 10 minutes, 52.9 MB after 40) and it said `LEAK?`.
- **Memory creep found: not a leak (8 December, `docs/testing/soak.md`, "Where the growth was").**
  Each kind of step looped on its own returns the heap's bytes in use to within 64 bytes
  (`tests/memory.rs`, new, in the normal run; it fails on a deliberate 100-byte leak per rows
  rewrite). Every heap block tagged with its age over the soak's exact 120 000 steps: blocks more
  than 10 000 steps old stay at 0.1–1.6 MB, not rising (a 0.13 MB per 1 000 steps leak would have
  left 14 MB). What rose was the room Windows' process heap keeps committed for freed blocks: it
  grows towards the window's peak (19–40 MB in use, 44–60 MB committed) and private bytes follow
  it, with highs flat at 56–61 MB from minute 15 of a 45-minute soak. **Fix:**
  `platform::release_heap` (`HeapSetInformation(HeapOptimizeResources)`) gives that room back, and
  `trim_memory`, called when the window hides behind an app, now calls it (4.6–8.6 MB back each
  time in a test run; 51.6 → 42.3 MB at the end of the soak). The soak now logs the heap's bytes in
  use and committed, reads the heap in one state every 2 000 steps and says `PLATEAU in use` when
  only the committed room rises (this run: same-state lows 19.0, 18.9, 19.7, 21.7 MB by quarter).
  **Needs device test:** the overnight soak on the Wyse (release build) and private bytes in Task
  Manager before and after an app opens there.
- **Worst-case data** (`tests/worst_case.rs`): every view with every awkward name, no apps, 200 apps,
  no network, no daemon, the daemon crashing mid-launch. **Bug fixed:** OK on an app with the daemon
  gone left "Opening …" up for ever and blocked every button but Home; now a notice says why and the
  focus stays (regression test `races.rs` `ok_with_no_daemon_says_so`; the existing pipe-drop race
  now presses OK before the window hears of the drop, the race it is named for). **Names fixed
  (8 December):** tile names, Meadow's group titles and ChoiceRow options wrap to their lines and
  end in an ellipsis, and a word too long for any line breaks anywhere, only where a focusable item
  says the whole text (the clipped-text check now verifies that; details and the exact rule change
  in `docs/testing.md`, Known findings). ChoiceRow wraps its options into fewer columns instead of
  squeezing them; the Icons tile grid has equal columns. `worst_case` passes; its clipped-text part
  with every awkward name (`awkward_names_fit`, ~40 s) is in the normal run. **Needs device test:**
  the shortened names from the sofa (`shots/worst-case/`). No apps,
  the crash mid-launch and every view without a daemon keep one focused item; the setup wizard's
  loading view now offers "Leave setup for now", so that known finding is gone and its test
  exemptions are removed (the random checks and `races.rs` now require an item there).
- **Names in every script draw real letters (8 December; was "Some Chinese characters draw as
  nothing").** Root cause: the skin's fonts are Latin only, so other letters come from the system
  UI font or the one font Windows picks for the letter's script. Slint gives text no language, and
  for Han without a language DirectWrite picks a Japanese font (Yu Gothic UI on this laptop), which
  lacks simplified Chinese characters (爱 艺 际 电 视 剧 …): 13 of the worst-case Chinese name's 27
  drew as gaps and its monogram was empty. **Fix** (`src/fonts.rs` `add_script_fallbacks`, list in
  `platform::script_fonts`): each script keeps Windows' own pick first, then fonts that ship with
  Windows, those installed only: Han → Microsoft YaHei, JhengHei, SimSun, then Yu Gothic, Meiryo,
  MS Gothic, Malgun Gothic; kana → Yu Gothic …; Hangul → Malgun Gothic, Gulim; Thai → Leelawadee
  UI …; Arabic, Hebrew, Cyrillic, Greek, Armenian, Georgian → Segoe UI …; Devanagari, Bengali, Tamil
  → Nirmala UI …; Ethiopic → Ebrima. Each letter takes the first font that has it. Only family names
  are looked up at start (0.5 ms here); a font file is read when a letter first needs it, so Latin
  names load none. Nothing is bundled. Without any listed font for a language, `tenfoot.exe` prints
  `MISSING: a font for <language> …  How to fix: …` and goes on. Regression test `tests/scripts.rs`
  (normal run, ~25 s): every letter of a name in 14 scripts (simplified and traditional Chinese,
  Japanese, Korean, Thai, Arabic, Hebrew, Devanagari, Bengali, Tamil, Cyrillic, Greek, Vietnamese,
  Armenian) drawn alone in both skin fonts at 18 and 64 px with the software renderer must differ
  from the missing glyph; before the fix 52 failed (the 13 Chinese letters × 4). Cost
  (`scripts.rs fallback_cost`, headless, this laptop): setup 0.04 → 0.55 ms; working set after
  drawing every script 19.9 → 20.3 MB, private 3.4 → 3.5 MB; Latin-only text unchanged (17.0 MB).
  A Chinese name can mix two fonts on a system whose pick is Japanese (shared characters from Yu
  Gothic UI, simplified ones from YaHei). **Needs device test:** Tiny10 on the Wyse may lack some
  of these fonts: check `tenfoot.exe`'s console for `MISSING: a font for …`, and look at the
  worst-case names (Icons, Living Room awkward rows) there for gaps.
- **Needs device test:** the overnight soak, the real-window and accessibility-tree scripts on the
  Wyse with the desktop in use, and the focus-walk mutation run (on a build PC).

## Phase 1 (started 6 December 2026, alongside the Phase 0 trials)

- **Wave 1 (foundation) done:** contracts frozen in `docs/contracts.md`: app registry with icon,
  background and fullscreen fields; `SkinV1` with CSS-variable naming and theme-code types; config folder;
  browser command lines behind a trait; UI–daemon and `launcherctl` messages. The session state machine
  and the six watchdog rules are pure code with 37 tests on fake window lists (the test count was zero).
  Platform traits with fakes; Windows code split into one file per Wave 2 owner. The launcher UI scaffold
  (`launcher/ui`): core focus and input for remote, gamepad, mouse and touch; data hooks; the shell
  registry with placeholder Living Room and Big & Clear shells; the shell contract test in `npm run shots`.
- **Wave 2 (parallel features) next:** Living Room, Big & Clear, icons, launch and fullscreen,
  autolaunch and shell mode (with input), theme system, app shell and IPC, setup wizard and installer,
  spike 0.12.
- **Needs device test:** everything in Phase 1 so far. Nothing has run on the Wyse.
- **Fullscreen takeover, laptop baseline (6 December 2026, Windows 11 Pro, 1920x1200):**
  `cargo test -p launcherd --test real_fullscreen -- --ignored --nocapture --test-threads=1` passed for
  Notepad (3.0 s), Edge app window (1.7 s), Edge kiosk (1.8 s), Firefox kiosk (8.2 s, its first window
  closed and the second was found), VacuumTube 2.1.1 (1.6 s) and the splash-then-main test program for
  T23 (5.3 s). Every window covered the whole monitor and was in front; every process tree closed cleanly
  and the taskbar came back. Brave, Chrome, Tiny10 and the Wyse not tried: needs device test.
- **UI integration (after Wave 2), needs device test:** setup wizard on first start (until setup has
  finished), switching looks without a reload, Back inside settings sub-screens, Windows "Show
  animations: off" read as "No movement" through WebView2's `prefers-reduced-motion`, keys remapped in
  `input.json` skipped by the UI (WebView2's `keyCode` as the VK code; nothing sends the list yet), one
  shared font set (Atkinson Hyperlegible Next and Lexend, 127 KB). Laptop baseline: `npm run shots`
  checks settings and every setup step with the shell contract rules.
- **Trial build (6 December 2026), laptop baseline:** `npm run dist` now stages Tenfoot in
  `dist\tenfoot\` (13.7 MB), and `installer\build.ps1` builds `dist\Tenfoot-Setup-0.1.0.exe` (3.8 MB,
  unsigned). On this laptop, with `TV_LAUNCHER_LAPTOP_TEST=1` (the watchdog only minimizes or closes the
  windows of programs it started, and never hides the taskbar), `TV_LAUNCHER_WINDOWED=1` and a temporary
  config:
  - the daemon and the screens start together and reach home;
  - VacuumTube opens fullscreen, and Home closes it and brings the home screen back to the front;
  - a killed home screen is restarted;
  - killing the daemon also ends the screens;
  - silent install and uninstall leave nothing behind (program folder, uninstall entry, Start menu
    shortcut, `HKCU\Software\Tenfoot`); the installed copy starts and finds its bundled icons.

  Two fixes came out of this run:
  - When no window holds the front (an app just closed), the daemon taps an unassigned key so Windows
    lets it raise the home screen. Only then: tapped while another window was in front, the key went to
    a Windows Terminal that crashed.
  - Windows 11's `notepad.exe` is only a stub for the Store app, so the daemon correctly reports "closed
    before it opened". Tiny10 has the classic Notepad.

  Wording to fix: `launch` while the daemon is still booting says "Another app is still open or
  starting". Not tried here: the setup wizard from the installer's last page, shell mode, autolaunch, and
  the WebView2 install. All of it needs a device test on the Wyse.
- **First Wyse report (6 December 2026, trial 0.1.0):** in the setup wizard, "Skip this step" made the
  launcher window close and reopen several times, then stay closed. The cause is unknown: 0.1.0 wrote
  no logs, and the same skip works on the laptop. Trial 0.1.1 adds logs:
  - the daemon writes `%APPDATA%\tv-launcher\logs\launcherd.log` when started without a console;
  - the launcher window writes its crashes to `tenfoot.log`.

  `scripts/wyse/Collect-Tenfoot-Logs.cmd` gathers these logs, the setup progress and Windows' crash
  records. It reads only.
- **Wyse logs (trial 0.1.1, Windows 10 Enterprise LTSC 2021, HD 8330E driver 26.20 from 2019):** Windows
  recorded no crash. The window opened white, the daemon restarted it again and again because it "stopped
  responding" (no heartbeat), and this went on through setup and after it.
  - **Likely cause (to confirm):** WebView2 took its full-screen window for hidden (Chromium's occlusion
    check). It stopped drawing, and the page stopped its own heartbeat while hidden.
  - **Trial 0.1.2 fixes:**
    - the heartbeat follows the daemon's session, not the page's visibility;
    - WebView2 runs with the occlusion check and background throttling off;
    - after three failed starts, the safe theme also turns WebView2's GPU drawing off
      (`TENFOOT_NO_GPU=1` forces it);
    - the daemon log has times and the heartbeat's age.
  - The Visual C++ runtime is not installed on the Wyse: the crt-static build was needed.
- **Real cause, found over SSH on the Wyse (trial 0.1.3):**
  - **The cause:** the daemon, not the screen, was blocking. LTSC is an Enterprise edition, so it has Shell
    Launcher. Every time the screen connected, and on every `status`, the daemon ran
    `shell-launcher.ps1 -Action get`, and that PowerShell run took 6.6 s on the Wyse. The heartbeat
    limit is 6 s. The page itself stayed alive and drew fine (checked through WebView2 remote debugging).
    The laptop (Windows 11 Pro, no Shell Launcher) never ran that script.
  - **Fixes:**
    - the Shell Launcher value is asked for once and remembered; set and remove update it;
    - the `running` message no longer builds the whole status;
    - the run loop handles queued messages before the watchdog tick, so a slow daemon step can
      never count as a missed heartbeat.
  - **Result on the Wyse:** no restarts, `launcherctl status` answers in 0.2 s instead of timing out,
    and injected keys work.
  - **Still to do:** rebuild the installer with this daemon (only `launcherd.exe`/`launcherctl.exe` were
    copied onto the Wyse for the test).

## Done

- Phase 0 is built: eleven spikes, one-command run and cleanup files, the results template and the runbook,
  collected by `npm run dist` into a 4 MB `dist\` folder.
- `npm run check` (8 checks) and `npm run shots` (picture check) pass on the laptop.
- Spike 0.1 has the plan's grid and the wallpaper-and-rows layout, plus four themes (Calm, Console 2001,
  Desktop 2001, Sunset).
- Skills installed and `CLAUDE.md` written (rules, phase scope, skill order).
- Plans recorded for later phases in `plan-amendments.md`: background apps, more app types, remote help,
  and the full themes-and-shells brief (Living Room default shell, five later shells, theme codes and
  packs, now playing, first-run setup) with the Phase 1 design that makes it fit.
- Pushed to `https://github.com/derpasticous/tenfoot-launcher` (`origin`); the old local remote is `craft`.

## Left for the owner, in order

1. **Prepare the Wyse:** copy `dist\` to it. Install what the spikes report as missing, most likely the
   WebView2 Runtime, a browser (Brave or Chrome if Edge is gone), and the AMD graphics driver if Windows
   shows "Microsoft Basic Display Adapter".
3. **Run the spikes** (`run-spike.cmd 0.1` ... `0.11`, see `RUNBOOK.md`). Start with 0.10 `check` and 0.1:
   they show quickly whether Tiny10 has what the launcher needs.
   - 0.11 needs mpv in `spike-0.11\tools\mpv\` and test videos (make them with `npm run dist -- -TestMedia`
     on a laptop that has ffmpeg, or use your own files).
   - 0.8 is a desk study: fill in `spike-0.8\checklist.md`.
4. **Fill in `RESULTS-TEMPLATE.md`** and bring it back with the `results\` folder.
5. **Decide**, at the bottom of the results sheet: which Windows build to use, the default browser, whether
   Tauri/WebView2 holds up, the YouTube H.264 method, and whether to build or extend an existing launcher.

## Not yet tested, even on the laptop

- Spike 0.5 end to end (it takes over the screen, so it wasn't run on the owner's laptop; its app list was
  checked with `-DryRun`).
- Spike 0.7's safe-removal step (no USB stick was inserted), and the browser and video scripts
  (0.2, 0.3, 0.4, 0.9, 0.11), which need a person to watch and answer.
- Spike 0.10's shell switch (`shell-on`), which needs a sign-out.

## Housekeeping

- Review the skill `create-verification-skill`: the installer's security scan gave it a medium-risk
  warning (one issue) before it is used in Phase 1.
- Impeccable sends anonymous usage data by default; `npx impeccable telemetry off` stops it.

## After Phase 0 (not started; see `plan-amendments.md`)

- **Phase 1:** `/impeccable init`; the shell and skin system with the "Living Room" shell (one row, floating
  dock, real app icons, big clock, 5-day weather, wallpapers with automatic accent) and a second shell
  ("Big & Clear" recommended); one-screen setup and theme picker; website, program, Store app and shortcut
  tiles; the daemon with the watchdog, input, settings and `launcherctl`.
- **Phase 2:** ad blocking per app, shell replacement, USB file browser and mpv, signed updates, the colour
  editor, `TVL1-` theme codes and theme packs, the Reactor and Meadow shells, the start-up animation, the
  administrator code, remote help.
- **Phase 3:** keep-in-background apps with per-app settings and a resource limit, now playing through the
  system media session (off by default), the Aero Glass and Cinema shells, CEC, the on-screen keyboard in
  web apps, game libraries, Firefox, network media.
- The owner approved spike 0.12 and confirmed Big & Clear (Phase 1 handoff).
