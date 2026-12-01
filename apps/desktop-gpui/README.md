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

Linux builds need ALSA's development package for notification sounds and voice input (`libasound2-dev` on
Debian and Ubuntu, `alsa-lib-devel` on Fedora), as Zed's do. The app version comes from
`apps/desktop/package.json`.

| Variable                       | Default                | Purpose                                                                                         |
| ------------------------------ | ---------------------- | ----------------------------------------------------------------------------------------------- |
| `T3CODE_HOME`                  | `~/.t3`                | T3 home, as for Electron. Use a copy for development.                                           |
| `T3CODE_NODE`                  | `node`                 | Node binary that runs the server.                                                               |
| `T3CODE_SERVER_ENTRY`          | `../server/src/bin.ts` | Server entry, e.g. a built `bin.mjs`.                                                           |
| `T3CODE_PORT`                  | first free from 3773   | Server port.                                                                                    |
| `T3CODE_GPUI_PREFS_DIR`        | OS config dir          | Where client preferences and saved environments (`environments.json`, this user only) are kept. |
| `T3CODE_CLERK_PUBLISHABLE_KEY` | unset                  | Build time: shows the T3 Connect sign-in entry, as the web's Clerk key does.                    |

## Ported

- **Server and environments:** launches the bundled server with the bootstrap secret, stops it
  gracefully on quit and on panic, restarts it when it exits, and reconnects with the runtime's
  jittered backoff. Saved remote environments run beside it (or instead of it, with Local
  environment off): pairing by host and code or a pairing link, routes nearest first, sessions
  per route, a blocked state for refused credentials, and each environment's own config and
  shell, with commands routed to the environment that holds their thread or project.
- **Sidebar:** Pinned / Active rows, Working / Snoozed / Settled shelves with paging, row
  statuses, receding titles, hover pin / snooze / settle and the settle sweep, the context menu,
  multi-select (mod- and shift-click) with the bulk menu, drag and drop (reorder pinned and
  active threads, move between shelves, drag threads into the composer, drop files on a row),
  project folders mode, thread jump hints, the undo notice, hover cards, server-backed search,
  each row's machine, project grouping across machines, customizable card layouts and the
  host-pressure warning.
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
  `/` commands, `$` skills and `@` file, thread and model menus with inline chips, attachments,
  replies, placeholders for every state, declining approvals with feedback, suggested next
  prompts, `/usage-limits`, the prompt stash, prompt history, the banner stack, "Run on" with
  Auto balance, and new threads launched from drafts.
- **Panels:** the thread details card (environment, open in editor, project scripts, branch with
  its pull requests and issues, git actions, changes, repositories, servers, automations,
  lineage with workflow rows and side chats, agent tasks, usage limits, context window, machine
  load; choosing and
  reordering what it shows) and the terminal drawer on the server PTYs.
- **Right panel:** tabs saved per thread (dragged to reorder, closed ones reopened), Files and
  file tabs (an editor that saves as it types, read-only and large files, and previews of
  images, PDFs, fonts, notebooks and ZIP, TAR and gzip archives, with their passwords), Diff
  (branch changes against any ref, uncommitted changes, commits and turns, large changes read
  file by file), terminals, side chats, the thread's pull request and linked items, Browser tabs
  in the platform web view (the device toolbar, screenshots, annotating a page into the composer,
  the floating preview over the chat and the separate preview window), and Device setup; the file
  picker and project content search.
- **Pages:** Pull requests and Issues with their detail panels (summary, timeline, code, checks,
  merge and the other actions; editing titles, descriptions and comments; reviews with inline
  line comments, Viewed marks and commit scopes; the review guide; Ask, Explain and Fix handing
  work to a thread; issue labels, assignees and audiences), Usage, the Welcome page with
  first-run setup, and Workflows (with Labs → Workflows on).
- **App:** the command palette, every Settings pane (Diagnostics, network access with LAN and
  Tailscale endpoints and shareable pairing links, source control and issue tracker accounts, a
  page per project, open source licenses), the server's keybindings (custom bindings, `when`
  clauses, recording them, every shortcut label), light and dark themes, the theme editor,
  fonts, the Appearance options (interface size as a page zoom, contrast, chat width and the
  rest), the toast stack, and thread notifications (sounds, in-app toasts, system notifications
  in the background, the macOS dock badge).

## Not yet ported

- **Input:** Apple Speech (on-device dictation on macOS), `#` pull request and machine mentions,
  playing video and audio in place (they open outside the app).
- **Environments:** T3 Connect sign-in and relay routes, SSH environments, linked environments
  (peer links), learned routes, and searching remote environments' threads.
- **Pull requests:** comments on a range of lines, ticking task lists in a description, the
  acting-environment picker.
- **Browser and devices:** annotation, screenshots, recording, the floating and separate preview
  windows, the device toolbar, device video.
- **Settings:** the scheduled task editor, device sources, SnapShots, the project icon picker,
  pull request routing; custom theme CSS is saved but not rendered, and switching the update
  track only saves it (the native app has no updater yet).
- **Files:** Word, Excel, PowerPoint, OpenDocument, RTF, EPUB and SQLite previews, WOFF2 fonts,
  rendered Markdown, Mermaid, HTML and CSV views of a file, notebook HTML outputs, searching
  inside a PDF, line comments on a file; the Diff panel's tool-call diffs and its pickers for a
  thread's tracked repositories.
- **Everything else:** keyboard navigation inside the sidebar list, the notification badge on
  Linux and Windows, auto-update and installers, and translations.

## Performance

Same machine, same Replay thread, both rendered in software (lavapipe for GPUI, Chromium's
software path for the Electron dev build), so read these as relative numbers. The server is
the same Node process for both and is excluded. Measured with every port in this tree merged.
The Electron dev build keeps a detached DevTools window open, which its totals include; its app
renderer alone is in parentheses.

|                                          | Native (release)    | Electron (7 UI processes) |
| ---------------------------------------- | ------------------- | ------------------------- |
| Proportional memory (PSS)                | 175 MB              | 1.33 GB (renderer 323 MB) |
| Anonymous memory                         | 53 MB               | 1.23 GB (renderer 309 MB) |
| CPU for one streamed Replay turn         | 1.5 s               | 7.2 s                     |
| Idle CPU (30 s, window open on a thread) | 0.07%               | 1.80%                     |
| Window open after launch                 | 0.2 s (0.7 s cold)  | —                         |
| Quit (window gone / process exited)      | ~0.1–0.3 s / ~0.3 s | waits for the server      |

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
