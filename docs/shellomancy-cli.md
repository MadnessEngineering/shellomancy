# The `shellomancy` control CLI

`shellomancy` controls a running Shellomancy app from scripts: list and focus windows, open and rename tabs, split panes, switch themes, open surfaces, and (Shellomancy's addition) open a tab that runs a command. It is Warp's local-control CLI (`warpctrl`) under Shellomancy's name.

> **Verified live on 2026-10-31:** against a running Shellomancy, the Python client found the instance and `tab-create --command` opened a titled, colored tab whose shell ran the command; the `shellomancy` wrapper's `--help` (shows `shellomancy`), `tab list` and `tab create --no-focus` (kept the active tab) worked. Local control was on by default on first launch. Other actions haven't been tried.

The full upstream design is in [`specs/warp-control-cli/`](../specs/warp-control-cli/): `PRODUCT.md` (behavior and the action catalog), `SECURITY.md` (the threat model), `TECH.md` (implementation). Each starts with a note on where Shellomancy differs.

## Getting the command

The app bundle carries a wrapper at `Shellomancy.app/Contents/Resources/bin/shellomancy`. Put it on your `PATH` with **Settings → Scripting → Install** (symlinks `/usr/local/bin/shellomancy`, asking for an admin password), or call the wrapper directly. The wrapper runs the app binary in control mode; it doesn't open a window.

`shellomancy --help` and `shellomancy <group> --help` list everything. Help text uses the name you invoked, so an alias such as `madsh` reads naturally.

### Tab completion

```sh
shellomancy completions --install          # your current shell; or name one: zsh, bash, fish
```

This writes a small loader where the shell looks for completions: for zsh, Homebrew's `share/zsh/site-functions` or `/usr/local/share/zsh/site-functions` (both already on zsh's `fpath`), else `~/.zfunc`, which needs `fpath=(~/.zfunc $fpath)` before `compinit`; for bash, `~/.local/share/bash-completion/completions` (bash-completion 2); for fish, `~/.config/fish/completions`. `--dir` picks another directory. The loader asks the CLI for its completions the first time you press Tab in each shell (about half a second), so commands added by an update complete without installing again, and a missing CLI completes nothing. `shellomancy completions [SHELL]` without `--install` still prints the script.

zsh reads completion functions only where `compinit` runs. Shellomancy sets `TERM_PROGRAM=WarpTerminal`, so a `~/.zshrc` that skips `compinit` for Warp skips it here too. Shellomancy's Tab asks your shell for completions when its bundled specs have none, which is the case for `shellomancy` itself.

> Verified 2026-12-03: `--install` for zsh, bash and fish from a dev build, and the zsh loader completing `tab wa` → `tab wait` and `input se` → `input send` in a real `zsh -f -i` with `compinit`. Not yet checked in Shellomancy's own input editor.

## Opening a tab that runs a command

```sh
shellomancy tab create --command "claude attach 1f8b2155" \
  --cwd ~/lab/madness_interactive --title "agent" --color cyan
```

| Flag | Meaning |
|---|---|
| `--command CMD` | Run `CMD` once the new tab's shell has started. It goes through the same pending-command path as tab configs and launch configs; nothing is typed into the terminal. |
| `--cwd DIR` | Start in `DIR`; relative paths resolve against your current directory. Without it, the tab starts where a normal new tab would. |
| `--title TEXT` | Tab title |
| `--color NAME` | Tab color: an ANSI name (`red`, `cyan`, …), its bright variant (`bright_red`), a fixed hue (`ember`, `gold`, `lime`, `mint`, `teal`, `sky`, `indigo`, `violet`, `orchid`, `rose`, `crimson`, `copper`, `moss`, `slate`) or `#rrggbb`. `tab color set` takes the same names |
| `--no-focus` | Open the tab in the background. By default the app comes to the front and the new tab is active. |
| `--type terminal` | The only tab type these flags accept |

The app rejects the request, without creating a tab, if the command is empty, longer than 4096 bytes, or contains a newline or control character; if `--cwd` isn't an existing directory; if the title is blank; or if the color name is unknown. The response includes the new tab's id and `"command_queued": true`. "Queued" means the command is waiting for the shell, not that it has finished.

`shellomancy window create` does not accept these flags.

## Moving a tab to another window

```sh
shellomancy tab move-to-window --quake                         # the active tab, into the quake window
shellomancy tab move-to-window --window-index 0 --tab-index 2 --to-window-index 1
shellomancy tab move-to-window --new-window
```

Exactly one destination: `--quake` (opens the quake window around the tab when it isn't open), `--new-window`, `--to-window ID`, or `--to-window-index N` (`window list` order). The usual `--window…` / `--tab…` selectors pick the tab; by default it's the active tab of the active window. The tab moves whole, so whatever runs in its panes keeps running; moving a window's last tab closes that window. The response's `window_id` is where the tab landed. The app refuses (`invalid_params`) a move into the tab's own window, a new window for a window's only tab, and any move while a tab is being dragged.

This is `tab.move_to_window`, Shellomancy's addition to the catalog; the app's tab right-click menu (**Move to window**) and **⌥F3** (active tab to the quake window and back) do the same thing.

The moved tab becomes the active tab of the window it lands in. Unlike `input send` and `tab wait`, a `--tab-title` here is only looked up in the source window: while the app is in the background there is no active window, so name one (`--window-index 0 --tab-title spark-a`) or the app refuses with `ambiguous_target`.

> **Run live on 2026-12-03** in the installed app: two Claude Code tabs moved from the quake window to a regular one with `--window-index 0 --tab-title … --to-window 1`. They kept their tab ids, colors and `agent_status`, and their Claude sessions kept running (checked by eye in the tabs, not in the transcripts). `--new-window`, `--quake` and the refusals are covered by unit tests only.

## Sending to a Claude tab, and waiting on one

Chain one Claude session after another, so the second starts when the first finishes instead of when you remember to come back:

```sh
# in a spare tab: when "api" finishes, press Enter on the prompt already typed in "web"
shellomancy tab wait --tab-title api && shellomancy input send --tab-title web

# or hand "web" its prompt then
shellomancy tab wait --tab-title api && shellomancy input send --tab-title web "now wire the frontend to it"

# after an hour, whatever else is going on
sleep 3600 && shellomancy input send --tab-title web
```

`input send [TEXT]` submits to the CLI agent (Claude Code, or another agent the app recognizes) in the target tab. With `TEXT` it types the prompt and presses Enter, the same way the app's agent input box does (for Claude: the text, then Enter 50 ms later). `-` reads the prompt from stdin, minus its trailing newline. Without `TEXT` it presses Enter on whatever is already in the agent's input box. A tab selector finds the tab's agent pane (the focused one if the tab has several); `--pane` picks one. Tab ids and titles are found in any window, so it works while the app is in the background. It needs the **Enabled, including running commands** mode. The app refuses:

- `target_state_conflict` while the agent waits on you, since a permission prompt or question takes Enter as picking the highlighted answer, usually "yes". `--force` sends anyway.
- `missing_target` when no agent session runs in the target.
- `invalid_params` for a blank prompt, one over 16 KiB, or one with a carriage return or a control character other than newline and tab.

`tab wait` polls the tab every `--interval` (5s) and returns once it has held the `--until` state for `--settle` (60s). Settling covers a turn that pauses and picks itself back up, and the moment right after a send, before the agent has reported the new turn: a wait started straight after `input send` first sees the old `done`.

| `--until` | Returns when |
|---|---|
| `done` (default) | every agent in the tab ended its turn cleanly. A failed or cancelled turn keeps it waiting, since the work isn't finished |
| `idle` | no agent in the tab is working: done, failed, cancelled, or waiting on you |

An agent that exits counts as both. A tab title is looked up in every window, once; after that the tab is pinned by id after the first lookup, so reordering it or moving it to another window doesn't lose it; closing it ends the wait with an error. `--timeout 2h` gives up, with an error, after that much wall-clock time, so time asleep counts. It fails at once if the tab has no agent session. It prints status changes to stderr as it goes.

Both read `agent_status`, which `tab list` and `pane list` report: `working`, `needs_you`, `done`, `failed`, `cancelled`, or null when no agent runs there. A tab reports its busiest agent's status (`working` over `needs_you` over `failed` over `cancelled` over `done`), so it reads `done` only once every agent in it has. Unlike `glow`, `done` stays `done` after you look at the tab. A freshly started Claude reads `working` until its first turn ends.

A prompt sent while the agent is still starting waits in the terminal until it reads its input, then goes in whole.

> **Verified live on 2026-12-03** in a `make dev` copy. Against a stand-in agent that runs the plugin's hooks and logs its input: the prompt arrived as one write, newline intact, with Enter 53 ms later; a bare send was one `\r`; sends to a session waiting on a permission were refused with nothing written, and `--force` got through; `tab wait … && input send …` chained two tabs (an 8 s turn plus 3 s settle, 12 s in all); `--timeout`, a tab with no agent, an unknown title and a duplicated title all failed as described. Against real Claude Code 2.1.284 (Haiku): a two-line prompt landed as a single prompt (checked in its transcript) and the tab read `done` afterwards while its glow was off, the tab being in view.

## Scripting modes

**Settings → Scripting → warpctrl CLI** has three modes. The value lives in the macOS Keychain, not in `settings.toml`, and only the app's Settings UI can change it.

| Mode | Effect |
|---|---|
| Disabled | No control API at all; the CLI reports `no_instance` |
| Enabled | Every action except running commands; `tab create --command` fails with `insufficient_permissions` |
| Enabled, including running commands | Everything. **Shellomancy's default.** |

Warp ships local control disabled. Shellomancy turns it on with commands so hooks work with no setup. The control API only accepts the same OS user (owner-only discovery directory and broker socket with a kernel peer-UID check, per-action short-lived tokens, loopback HTTP only), and a process running as you can already run commands. The new risk is that any such process can now also open visible terminal tabs. If you don't want that, choose **Enabled**.

## Other actions

The catalog is Warp's 84 actions plus Shellomancy's `theme.window.set`, `theme.window.clear`, `tab.move_to_window` and `input.send`; of Warp's, only `tab.create` changed (its new parameters). `tab.list` also reports each tab's `color` (`red`, `bright_red`, `#f97316`, or null), `glow`, its Claude session's status glow (`working`, `needs_you`, `done`, `failed`, or null), and `agent_status` (above); `pane.list` reports each pane's `agent_status`. Groups: `instance`, `app`, `capability`, `window`, `tab`, `pane`, `session`, `input`, `theme`, `appearance`, `setting`, `keybinding`, `action`, `surface`, `file`. `shellomancy action list` prints them from the running app. Some surfaces open Warp features that are off or hidden in Shellomancy (Warp Drive, agent management); expect those to do nothing useful.

`input insert` and `input replace` only stage text in the shell's input line; they never press Enter. `input send` is the one that submits, and only to an agent.

## From Python (hooks)

Each CLI call starts the whole app binary in control mode. Hooks should use the stdlib client instead: one socket round trip, Python 3.9+, no dependencies.

```python
import sys
sys.path.insert(0, "/path/to/shellomancy/script/shellomancy_client")
from shellomancy_client import QUAKE, move_tab_to_window, open_tab, send, ShellomancyError

open_tab(command="claude attach 1f8b2155", title="agent", color="cyan", focus=False)
open_tab(command="claude --resume 1f8b2155", window_index=1)   # into a named window
move_tab_to_window(QUAKE)                                       # the active tab, into quake
send("theme.set", {"theme_name": "Dracula"})    # any catalog action
send("input.send", {"text": "carry on"}, target={"tab": {"type": "title", "title": "web"}})
```

Or from a shell: `python3 script/shellomancy_client/shellomancy_client.py tab-create --command "…" --title agent`, or `… tab-move-to-window --quake`.

Without a window selector, actions use the active window. When Shellomancy is in the background no window is active and `tab-create` fails with `ambiguous_target`; pass `--window-index N` (or `window_index=N`) from `window.list`.

Errors raise `ShellomancyError` with the protocol's error code (`no_instance`, `insufficient_permissions`, `invalid_params`, …). With more than one running instance, the client uses the most recently started one unless you pass an `instance`.

The workshop's Claude Code fork hook uses this client to open background forks as Shellomancy tabs, falling back to a Warp window when Shellomancy isn't running.

## How it connects

1. **Discovery.** Each running app writes `<instance_id>.json` in `~/.mad/local-control` (or `$WARP_LOCAL_CONTROL_DISCOVERY_DIR`, or `$XDG_RUNTIME_DIR/mad/local-control`). The directory is `0700` and records are `0600`. A record names a loopback port and a broker socket. It never contains a credential.
2. **Credential.** The client connects to `<instance_id>.broker.sock` in the same directory and asks for a token for one action. The app checks the caller's user id and returns a bearer token valid for five minutes, for that action only.
3. **Request.** `POST http://127.0.0.1:<port>/v1/control` with `Authorization: Bearer <token>`, no `Origin` header, and a JSON envelope `{protocol_version, request_id, target, action: {kind, params}}`. The response is `{response: {status: "ok", data}}` or `{status: "error", error: {code, message}}`.

The wire details are in `specs/warp-control-cli/TECH.md`; [`shellomancy_client.py`](../script/shellomancy_client/shellomancy_client.py) is a short (about 400 lines) reference implementation.

A Finder-launched app doesn't inherit your shell's environment variables, so a discovery-directory override set in your shell won't reach it.
