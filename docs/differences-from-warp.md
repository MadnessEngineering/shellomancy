# How Shellomancy differs from Warp

Shellomancy forks [warpdotdev/warp](https://github.com/warpdotdev/warp) at `d57d9760` and builds Warp's `oss` channel. Each difference below names the commit that implements it and how it has been checked. "Tests" means `cargo test` / `cargo check` ran and passed for that commit; nothing here has been checked in a running app yet (see [known-issues.md](known-issues.md)).

Code changes carry a `Shellomancy:` comment, so `rg "Shellomancy:"` lists them.

## Identity

| Difference | Commit | Checked by |
|---|---|---|
| Bundle id `cc.madnessinteractive.shellomancy`, app name `Shellomancy.app`, URL scheme `shellomancy://`, log `~/Library/Logs/shellomancy.log` | `6bea79bd` | path tests, `cargo check` |
| Settings in `~/.mad/shellomancy`; the terminal-only (TUI) build in `~/.mad/shellomancy-cli`, never the GUI's directory | `6bea79bd` | path tests (incl. a TUI-separation test) |
| Does not use Warp's App Group container (`2BBY89MBSN.dev.warp`), so its database never lands in stock Warp's container | `6bea79bd` | unit test |
| Control-API discovery in `~/.mad/local-control` (Warp uses `~/.warp/local-control` for every channel) | `6bea79bd` | tests |
| SSH remote server installs to `~/.mad/shellomancy/remote-server` on remote hosts (upstream reused Warp Dev's `~/.warp-dev`) | `bc3f61d5` | remote_server tests |
| TUI app id `cc.madnessinteractive.shellomancy-tui` | `65831e03` | `cargo check` |
| The app crate is `shellomancy`, as both the Cargo package and its library (`cargo test -p shellomancy`, `use shellomancy::…`); upstream calls it `warp`. Logs from the app now carry `shellomancy::…` targets, so a `RUST_LOG` filter written as `warp=…` needs the new name | — | `cargo check` of the app (with tests), `warp_tui` (lib; its tests hit a pre-existing warpui break) and `integration`; app unit tests |
| The binaries keep upstream's names (`warp-oss`, `warp`, `stable`, …): the `.app` bundle, `make dev` / `make instances` process matching and `script/run` all go by them | — | — |

## Branding

| Difference | Commit | Checked by |
|---|---|---|
| Nautilus app icon (`app/channels/oss/icon/shellomancy.svg`) | `95818bd7` | rendered PNG reviewed |
| In-app Warp marks, 12-frame loading animation, login and About logos, debug-build Dock icon, and the logo glyph in the bundled Roboto fonts redrawn as the nautilus; file names stay `warp*` so code is unchanged | `556b2df0` | rendered review, `cargo check`, byte-identical regeneration |
| Dock icon picker offers Default, Abyss, Bone, Ember, Mono, Toxic instead of Warp's 16 icons | `556b2df0` | `cargo check` |
| About page: "A fork of Warp. Copyright 2026 Denver Technologies, Inc.", the AGPL-3.0 notice, and a link to this repository | `2c4600d6` | `cargo check` |

Regenerate the brand assets with [`script/shellomancy_brand`](../script/shellomancy_brand/README.md).

## Offline

| Difference | Commit | Checked by |
|---|---|---|
| Server and Oz URLs point at a closed loopback port (`127.0.0.1:9`), so nothing reaches Warp's servers; login, Warp AI, Drive and session sharing are unavailable | `65831e03` | unit tests |
| Updates from our GitHub releases instead of Warp's: manual check, automatic checks off by default, DMG checked against its published SHA-256, installed only if signed like the running app | 2026-11-19 | unit tests; no release published yet |
| Forced off: changelog, agent onboarding, account-first onboarding, Warp's launch pop-ups, Warp-hosted SSH remote server | `65831e03` | unit tests |
| Forced off: crash reporting and handoff checkpoints (turned on by release bundles) | `e47e390b` | unit tests |
| Telemetry is never sent (no destination, and an early return in the send path) | `65831e03` | `cargo check` |
| The loopback install-detection server that `*.warp.dev` pages query is not started | `6a4cb483` | `cargo check` |
| Warp's cloud settings sync stays hidden; Madness settings sync (`app/src/madness_sync`) syncs the theme and voice through your Madness account instead, off by default | settings sync commit | unit tests |

Details: [privacy-and-offline.md](privacy-and-offline.md).

## Not an agent platform

| Difference | Commit | Checked by |
|---|---|---|
| 28 flags for Warp's Oz cloud-agent platform forced off: cloud mode and cloud conversations/environments/runners, ambient and scheduled agents, agent management, Oz platform skills/handoff/identity, local↔cloud handoff, agent shared sessions, Warp-hosted Factory MCP, remote codebase indexing, Drive objects as context | `881c2f4c` | unit test (also asserts the CLI-agent flags stay on) |
| Settings hides Billing, Referrals, Shared blocks, Teams, Warp Drive, Warp Agent, Agent profiles, Knowledge, Cloud environments, Cloud agent API keys | `064e2a09` | settings tests |
| No "Install Oz CLI" palette entries; the Oz CLI is renamed `shellomancy-oz` | `881c2f4c`, `ce9f2a54` | `cargo check` |
| Kept: support for Claude Code, Codex and other CLI agents running in the terminal | — | unit test |
| Warp's local agent forced off: Agent Mode, Agent View (and its block context and conversation list), agent workflows, tips and toolbar, AI context menus, AI rules and suggested rules, agent computer use, named agents, the AI resume button. The AI menu is dropped, menu items whose bindings depend on these flags are skipped, and `tab.create --type agent` is refused | `crates/warp_core/src/channel/config.rs`, `app/src/app_menus.rs` | unit + handler tests; launched and probed live |

## Claude Code instead of Warp's agent

| Difference | Commit | Checked by |
|---|---|---|
| The input box's AI toggle (the `A` side of `>_ A`) and Warp's "agent mode" action open Claude Code in a pane to the right, in the current session's directory, instead of switching the input to Warp's agent. The input bar hides the `@` context, file attachment, voice and model-picker buttons, which only fed Warp's agent | `app/src/terminal/input.rs`, `app/src/terminal/view.rs`, `app/src/terminal/universal_developer_input.rs`, `app/src/workspace/view.rs` | unit test (input stays in shell mode); compiled into the running app |
| Claude Code gets a theme that follows Shellomancy's: `themes/shellomancy.json` in `~/.claude`, `$CLAUDE_CONFIG_DIR` and every config folder a running Claude session reports, rewritten on each theme change (Claude reloads it live). Pick **Shellomancy** in Claude's `/theme` once, or for one session `claude --settings '{"theme":"custom:shellomancy"}'`. It builds on Claude's `dark-ansi` / `light-ansi`, so its text colors are each window's own palette; your prompt's band, diff lines, selection and the input border are blended from the app theme's background and accent. A `make dev` copy writes `shellomancy-<profile>.json` instead. Setting `appearance.claude_code_theme` (on by default), with command palette entries | `app/src/claude_theme.rs` | unit tests; live in a dev copy: written at startup, rewritten on switching to Dracula (dark-ansi, pink band) and Gruvbox Light (light-ansi), and rendered by Claude Code 2.1.284 run with `--settings` |
| The agent-panel toggle (tab-bar button, `ctrl-space`, `surface.ai_assistant.toggle`) opens [MadQTT](https://github.com/MadnessEngineering/MadQTT), the live Claude Code session dashboard, in a pane on the right. Toggling again focuses it, or closes it (for good, so MadQTT exits) when it already has focus. Runs the `madqtt` command (a shell alias or `PATH` entry) | `app/src/pane_group/mod.rs`, `app/src/workspace/view.rs` | unit test; verified live (pane opens, MadQTT runs and connects, closing ends it) |
| Claude sessions that were running when Shellomancy closed (a quit for an update, a crash, a reboot) can come back when it restarts: the conversation, not work that was mid-flight. The session ledger (`session_ledger.json` beside the session database) records which pane runs which local Claude session. On launch a toast offers them back: **Resume** runs `claude --resume <id>` in each restored pane (or a new tab where the session started, if its pane didn't come back) and brings the first into view; its × declines. A session started through a launcher of your own, such as an alias that picks the account and permission mode, resumes through it (`emclau --resume <id>`); otherwise the command carries the `CLAUDE_CONFIG_DIR` and permission mode the plugin reported. Only sessions whose transcript is on disk are offered. Setting `madness.resurrect_sessions`: `ask` (default), `always`, `never` | `app/src/session_ledger/` | unit tests; live in an isolated dev copy: graceful quit, SIGTERM kill, Always and Ask relaunches, and a real `emclau` session resumed with its account, permission mode and conversation. × declining is unit-tested only |

## Tabs and windows

| Difference | Commit | Checked by |
|---|---|---|
| A tab's right-click menu has **Move to window →**: the quake window (opened around the tab when it isn't open), the other windows, or a new window. **⌥F3** sends the active tab to the quake window, and from there back to the window used last. The tab's view tree moves whole, the way a tab drag does, so its processes keep running | `app/src/workspace/view/move_to_window.rs` | unit tests; not yet run in the app |
| The tab and tab-group color picker has 26 colors, not Warp's 6: the theme's six, their bright variants, and 14 fixed hues the theme doesn't change. `/set-tab-color`, `shellomancy tab color set`, `tab create --color`, and tab and launch configs also take any `#rrggbb`. Colors saved by older builds still load | `app/src/tab_color.rs` | unit tests (incl. loading old saved colors) |
| Vertical tabs glow with their Claude session's status (reported by the bundled Claude plugin): amber, blinking, while one waits on you; magenta while one works; green or red when a turn ends in a tab you aren't looking at, until you look. A tab group's header shows its most urgent member, so a collapsed group still says when a session needs you. Settings key `appearance.tabs.agent_status_glow` (on by default); the command palette has enable/disable entries | `app/src/workspace/agent_glow.rs` | unit tests; not yet seen in a running app |
| Tabs can sort by Claude activity (vertical tabs settings popup → **Sort by Claude activity**; off by default). A tab whose session acts joins the front, behind the tabs already there, and keeps its place until it has been idle 30 minutes; then it drops behind the front, where tabs sort by when they last acted. Tabs that never ran a session stay at the end. Pinned tabs (the tab menu's **Pin tab**, from Warp) stay on top, and groups move as one block. The tab list itself is reordered, so ⌘1–9 follow it. Sorting waits while a tab menu, a rename, a drag or a multi-selection is open, or the pointer is over the tabs. Settings key `appearance.tabs.sort_by_claude_activity` | `app/src/workspace/tab_recency.rs` | unit tests; not yet seen in a running app |
| **Unmaximize panes in all tabs (unzoom)** (command palette; keyless, bind it in Settings → Keyboard shortcuts) restores every maximized pane and maximized right panel in the window's tabs, so no tab is left hiding its terminals | `app/src/workspace/view.rs` (`unmaximize_all_tabs`) | unit test (pane restore); not yet run in the app |

## Scripting (local control)

| Difference | Commit | Checked by |
|---|---|---|
| The control CLI is named `shellomancy` (Warp: `warpctrl`); help shows the name you invoked, so aliases work | `ce9f2a54` | `warp_cli` tests |
| Local control is on by default, including a new mode that allows running commands; Settings → Scripting can lower it | `8127378c` | settings tests |
| `tab create` takes `--command`, `--cwd`, `--title`, `--color`, `--no-focus`; the command runs once the tab's shell is ready, through the same path tab configs use | `8127378c` | handler tests |
| `tab.move_to_window` (CLI `tab move-to-window`, Python `move_tab_to_window`) moves a tab into the quake window, another window, or a new one | `app/src/local_control/handlers/app_state.rs` | parameter and CLI tests |
| `input.send` (CLI `input send [TEXT]`) submits a prompt, or presses Enter, in a tab's Claude (or other CLI agent) session, refusing while it waits on you; `tab list` / `pane list` report `agent_status`, and `tab wait` polls it, so `tab wait --tab-title api && input send --tab-title web` runs one session after another ([shellomancy-cli.md](shellomancy-cli.md#sending-to-a-claude-tab-and-waiting-on-one)). `--tab-title` now works for `tab list` / `tab inspect` / `pane list` and these, matching in any window (Warp refused title selectors there) | `app/src/local_control/handlers/agent_input.rs` | unit tests; live in a dev copy with a stand-in agent and real Claude Code |
| `completions --install` writes a loader into the zsh / bash / fish completion directory that asks the CLI for its script on first use, so it never goes stale ([shellomancy-cli.md](shellomancy-cli.md#tab-completion)) | `crates/warp_cli/src/local_control/completions.rs` | `warp_cli` tests; zsh loader checked in a real zsh |
| A stdlib Python client for hooks; `--window` / `--window-index` name a window when the app is in the background | `7d73c120` | tests against a fake app |
| An MQTT bridge: state and tab events out, `attach` / `focus` commands in ([mqtt-bridge.md](mqtt-bridge.md)) | `script/shellomancy_mqtt` | unit tests + end-to-end test with a real mosquitto broker and a fake app |
| Release bundle script keeps your `--features` and ships the `shellomancy` wrapper | `152d83a9`, `ce9f2a54` | `bash -n` only |

Details: [shellomancy-cli.md](shellomancy-cli.md).

## Build scripts

| Difference | Commit | Checked by |
|---|---|---|
| `./script/run` always builds the `oss` channel, includes `warp_control_cli`, and doesn't run Warp's remote agent-skills installer unless asked | `6bea79bd` | `bash -n` |
| `./script/bundle --channel oss` uses the Shellomancy identity | `152d83a9` | `bash -n` |
