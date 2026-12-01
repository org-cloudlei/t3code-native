# T3 Code desktop (GPUI)

A native Rust/[GPUI](https://gpui-kit.com) desktop client. Like the Electron app it starts the
bundled server, signs in with the desktop bootstrap secret, and speaks the same Effect RPC
protocol, so the server, web and mobile clients are unchanged.

```sh
cargo run --release            # starts apps/server from source with `node`
cargo run -- --smoke           # headless: connect, print sidebar section counts, exit
cargo run -- --headless 120    # keep the server up without a window, for CLI-driven tests
cargo test
cargo build --features linux-webview   # Linux: the Browser page, with libwebkit2gtk-4.1-dev
```

Builds embed the web's Mermaid renderer from `apps/web/node_modules/pele`, so install the
workspace's packages (`vp i`) first.

Linux builds need ALSA's development package for notification sounds and voice input
(`libasound2-dev` on Debian and Ubuntu, `alsa-lib-devel` on Fedora), as Zed's do. Office previews
(BetterOffice) and SQLite previews compile C sources, as tree-sitter already does. The app
version comes from `apps/desktop/package.json`.

Video (playback, the Device panel's stream, browser recordings) uses the platform's own media
frameworks: AVFoundation and VideoToolbox on macOS, Media Foundation on Windows, and on Linux
GStreamer, opened at run time, so building needs nothing and the app runs without it. Playing
needs GStreamer's base and good plugins and an H.264 decoder (`gstreamer1.0-libav`), recording an
H.264 encoder such as `x264enc` (else VP8 in WebM). WebRTC-only device hosts (Expo Simulators)
stream through webrtc-rs, a receive-only peer over the ring and tokio already built, into the same
decoders.

From Linux, `cargo check --target x86_64-pc-windows-gnu` and `--target aarch64-apple-darwin`
type-check the other platforms with zig as the C compiler (`CC_<target>`, `AR_<target>`). A
check-only build also needs a stand-in `x86_64-w64-mingw32-windres` (GPUI embeds a Windows
manifest) and an empty `stitched_shaders.metal` in gpui-pre-apple's `OUT_DIR`.

| Variable                       | Default                | Purpose                                                                                         |
| ------------------------------ | ---------------------- | ----------------------------------------------------------------------------------------------- |
| `T3CODE_HOME`                  | `~/.t3`                | T3 home, as for Electron. Use a copy for development.                                           |
| `T3CODE_NODE`                  | `node`                 | Node binary that runs the server; a packaged build runs the Node it ships.                      |
| `T3CODE_SERVER_ENTRY`          | `../server/src/bin.ts` | Server entry, e.g. a built `bin.mjs`; a packaged build runs the server it ships.                |
| `T3CODE_PORT`                  | first free from 3773   | Server port.                                                                                    |
| `T3CODE_GPUI_PREFS_DIR`        | OS config dir          | Where client preferences and saved environments (`environments.json`, this user only) are kept. |
| `T3CODE_CLERK_PUBLISHABLE_KEY` | unset                  | Build time: shows the T3 Connect sign-in entry, as the web's Clerk key does.                    |

## Ported

- **Server and environments:** launches the bundled server with the bootstrap secret, stops it
  gracefully on quit and on panic, restarts it when it exits, and reconnects with the runtime's
  jittered backoff. Saved remote environments run beside it (or instead of it, with Local
  environment off): pairing by host and code or a pairing link, routes nearest first, sessions
  per route, a blocked state for refused credentials, and each environment's own config and
  shell, with commands routed to the environment that holds their thread or project. T3 Connect
  (sign-in, relay routes, signed socket tickets, device approvals), SSH environments (the remote
  server launched over a tunnel, with password prompts), linked environments, learned routes
  with health checks, and thread search across every connected environment.
- **Sidebar:** Pinned / Active rows, Working / Snoozed / Settled shelves with paging, row
  statuses, receding titles, hover pin / snooze / settle and the settle sweep, the context menu,
  multi-select (mod- and shift-click) with the bulk menu, drag and drop (reorder pinned and
  active threads, move between shelves, drag threads into the composer, drop files on a row),
  project folders mode, thread jump hints, the undo notice, hover cards, server-backed search,
  each row's machine, project grouping across machines, customizable card layouts, keyboard
  navigation and the host-pressure warning.
- **Thread view:** the web's timeline rules (turn folds, grouped work, live tool rows, Working-for
  timer, Thinking), markdown with syntax highlighting, images, `<details>`, file, thread and web
  links, Mermaid diagrams (the web's renderer, pele, run in QuickJS and drawn by resvg), the image
  viewer, citing a selected passage, approvals, questions, the proposed plan card, the agent's
  secret, link, move and feedback request cards, MCP sign-in, lifecycle dividers, subagent rows,
  worktree setup, the timeline's end (Stop and Force stop, background work, the goal, queued
  messages with Send now and Edit), sent messages with their pictures, chips and reply cards,
  "Edit from here", find in thread, math (the web's renderer, Words, as WebAssembly in wasmi),
  and the provider, error and environment banners. A thread opens on the web's bounded window:
  the latest turns, "Load earlier turns" above them (older rows arrive without moving the ones
  in view), and folded work loading when its fold opens. A workflow coordinator's thread opens
  with its workflow, and a provider-native subagent's thread shows its read-only bar.
- **Composer:** drafts per thread, send / steer / queue / stop, the full model picker, permissions,
  `/` commands, `$` skills, `@` file, thread, model and machine menus and `#` pull requests with
  inline chips, voice dictation (batch and live transcription, the setup wizard), attachments,
  replies, placeholders for every state, declining approvals with feedback, suggested next
  prompts, `/usage-limits`, the prompt stash, prompt history, the banner stack, "Run on" with
  Auto balance, and new threads launched from drafts.
- **Panels:** the thread details card (environment, open in editor, project scripts, branch with
  its pull requests and issues, git actions, changes, repositories, servers, automations,
  lineage with workflow rows and side chats, agent tasks, usage limits, context window, machine
  load; choosing and
  reordering what it shows) and the terminal drawer on the server PTYs.
- **Right panel:** tabs saved per thread (dragged to reorder, closed ones reopened), Files and
  file tabs (an editor that saves as it types, line comments, read-only and large files, rendered
  Markdown, Mermaid, CSV and HTML views, and previews of images, PDFs with search, fonts,
  notebooks, Word, Excel, PowerPoint, OpenDocument, RTF, EPUB, SQLite, audio and ZIP, TAR and
  gzip archives, with their passwords), Diff (branch changes against any ref, uncommitted
  changes, commits, turns and single tool calls, per tracked repository, large changes read file
  by file), terminals, side chats, the thread's pull request and linked items, Browser tabs
  in the platform web view (failed-load pages, the device toolbar with its keyboard-resizable
  rails, screenshots, annotating a page into the composer with the style editor, source locations
  and scrolling, the floating preview of a page or device beside a narrowed chat, and the separate
  preview window), and Device setup and device tabs (the stream with its controls rail and host
  settings, the tools panel, accessibility frames, Android fold controls, floating the device over
  the chat, and WebRTC-only hosts); the file picker and project content search.
- **Pages:** Pull requests and Issues with their detail panels (summary, timeline, code, checks,
  merge and the other actions; editing titles, descriptions, task lists and comments; reviews
  with line and line-range comments, Viewed marks and commit scopes; the acting environment; the review guide; Ask, Explain and Fix handing
  work to a thread; issue labels, assignees and audiences), Usage, the Welcome page with
  first-run setup, and Workflows (with Labs → Workflows on).
- **App:** the command palette, every Settings pane (Diagnostics, network access with LAN and
  Tailscale endpoints and shareable pairing links, source control and issue tracker accounts, a
  page per project with its icon, scheduled tasks and their editor, device sources, Voice, open
  source licenses), the server's keybindings (custom bindings, `when`
  clauses, recording them, every shortcut label), light and dark themes, the theme editor,
  fonts, the Appearance options (interface size as a page zoom, contrast, chat width and the
  rest), custom theme CSS (the custom properties it sets), the web's 11 languages (its own gt
  catalogs, looked up by gt's message hashes, with CLDR plurals; dates, times, lists and language
  names as Electron's `Intl` writes them, from `scripts/sync-intl.mjs`), the toast stack, and thread
  notifications (sounds, in-app toasts, system notifications in the background, the dock,
  launcher or taskbar badge).

## Not yet ported

- **Environments:** Clerk's own Account and Security profile pages (they need Clerk's web SDK).
- **Browser and devices:** the device panel's 3D phone view, with the iPhone Duo's fold and stand
  controls and the iPad's Magic Keyboard that only it shows (it needs a 3D renderer GPUI doesn't
  offer), and agents driving this app's own browser tabs (Electron relays its pages to the
  server over CDP; agents here use the environment's browser).
- **Files:** links and text selection in Word documents (the native BetterOffice engine exposes no
  layout), resizing Excel rows and columns and frozen panes, video inside EPUB books, and EPUB
  floats and positioned boxes.
- **Updates:** the sidebar's update pill (its status icons, release notes and update-everything
  run); updates run from Settings → About. The managed update policy.

## Packaging and updates

`packaging/build.mjs` builds the Electron app's installers for this client (AppImage and .deb,
dmg and zip, NSIS) with its names, ids and update manifests; `src/update` reads the same feeds
as electron-updater. See [packaging/README.md](packaging/README.md).

## Performance

Same machine, same Replay thread, both rendered in software (lavapipe for GPUI, Chromium's
software path for the Electron dev build), so read these as relative numbers. The server is
the same Node process for both and is excluded. Measured with every port in this tree merged
(video, SnapShots, Office previews and the 11 languages included). The Electron dev build keeps
a detached DevTools window open, which its totals include.

|                                          | Native (release)    | Electron (7 UI processes) |
| ---------------------------------------- | ------------------- | ------------------------- |
| Proportional memory (PSS)                | 196 MB              | 1.43 GB                   |
| Anonymous memory                         | 55 MB               | 1.19 GB                   |
| CPU for one streamed Replay turn         | 2.0–2.5 s           | 5.2–5.7 s                 |
| Idle CPU (30 s, window open on a thread) | 0.00–0.03%          | 1.67%                     |
| Window open after launch                 | 0.08 s              | —                         |
| Quit (window gone / process exited)      | ~0.1–0.2 s / ~0.2 s | waits for the server      |
| Release binary (stripped)                | 205 MB              | —                         |

A long thread opens on the bounded window the web asks for, so neither the wire nor the client
holds its whole history. For a 200-turn thread (2,800 timeline rows, built by the server's own
stream code; client memory counted by a test allocator in a debug build):

|                              | Whole thread (before)               | Bounded window                                      |
| ---------------------------- | ----------------------------------- | --------------------------------------------------- |
| Snapshot on the wire         | 4.14 MB                             | 200 KB (10 turns; 313 KB without the compact forms) |
| Held after opening           | 12.5 MB (65 MB peak while applying) | 1.6 MB (2.6 MB peak)                                |
| Decode, apply and build rows | 234 ms                              | 12 ms                                               |

Each "Load earlier turns" page is about 183 KB for the next 20 turns.

The first frame waits on the GPU driver compiling GPUI's pipelines: under software Vulkan here
that is about 2.9 s; on a hardware driver it is a fraction of that.

Views re-render only when their own data changes (GPUI cached views); the timeline, diff, file
tree, file view and command palette are virtualized; streamed text re-measures only the growing
row; and the caret stops blinking after five idle seconds. The vendored GPUI (`vendor/`) only
schedules frames on X11 while something asks for one, so an idle window does not wake the main
thread; Wayland and macOS 14+ were already demand-driven.
