# MQTT bridge

[`script/shellomancy_mqtt/shellomancy_mqtt.py`](../script/shellomancy_mqtt/shellomancy_mqtt.py) connects a running Shellomancy to the workshop's MQTT broker. It publishes what Shellomancy has open and accepts a small, fixed set of commands. It is a separate process that talks to the app through the [control API](shellomancy-cli.md), so the app itself has no MQTT code.

> **Verified live on 2026-10-31** against a running Shellomancy and the workshop broker on eaws: the retained state listed the instance and its tabs, and a `focus` command over MQTT switched the active tab and replied `ok`. `attach` has been tested end to end only with a fake app (it would open a tab running `claude attach` on a real session). `todo` (added 2026-12-07) ran live the same day: the backend on eaws published a signed command, the bridge opened a tab in a background Shellomancy (no active window, so the first ordinary window), and Claude in it read the todo and answered. Resuming an existing session has unit tests only.

## Running it

```sh
script/shellomancy_mqtt/shellomancy_mqtt.py
```

It's a `uv` script, so `uv` fetches `paho-mqtt` on first run. It uses the same settings as the claude-prime hooks:

| Variable | Default | Meaning |
|---|---|---|
| `MADNESS_MQTT_HOST` | `localhost` | broker host; falls back to `~/.mad/mqtt.env` |
| `MADNESS_MQTT_PORT` | `1883` | broker port (eaws: `4140`); falls back to `~/.mad/mqtt.env` |
| `DeNa` | `macbook` | device name in topics |
| `SHELLOMANCY_MQTT_POLL` | `5` | seconds between state polls |
| `SHELLOMANCY_TODO_KEY` | none; falls back to `~/.mad/shellomancy/todo_bridge.key` | shared key for signing `todo` commands, at least 32 characters. Without one, `todo` is off. |
| `SEAT_OF_MADNESS` | `~/lab/madness_interactive` | lab root `todo` resolves project folders under |
| `SHELLOMANCY_TODO_CONFIG_DIR`, else `CLAUDE_CONFIG_DIR` | none | the Claude config a `todo` tab runs with, passed on the command line as `CLAUDE_CONFIG_DIR=…` because the tab's shell doesn't inherit the bridge's. Neither set: plain `claude` (`~/.claude`). Existing sessions are looked for there, then in `~/.claude`, and resume with the config they were saved under. |

If the broker is down, the bridge keeps retrying. If Shellomancy isn't running, the state just lists no instances.

## Topics

| Topic | Direction | Payload |
|---|---|---|
| `status/<device>/shellomancy/state` | out, retained | `{device, updated_at, instances: [{instance_id, pid, app_version, started_at, tabs: [{tab_id, window_id, window_index, index, is_active, color, glow}]}]}` (`glow`: `working`, `needs_you`, `done`, `failed` or null, from the tab's Claude session). Published only when something changed. Set to `{"bridge": "offline"}` if the bridge drops off the broker. |
| `status/<device>/shellomancy/event` | out | `{event, instance_id, tab or tab_id, at}` where `event` is `tab_opened`, `tab_closed`, `instance_started` or `instance_stopped` |
| `command/<device>/shellomancy/attach` | in | `{session_id, title?, cwd?, color?, focus?, request_id?}` |
| `command/<device>/shellomancy/focus` | in | `{tab_id, instance_id?, request_id?}` |
| `command/<device>/shellomancy/todo` | in | `{todo_id, project, relative_path?, ts, sig, title?, color?, focus?, request_id?}` |
| `status/<device>/shellomancy/reply` | out | `{request_id, command, ok, data}` or `{request_id, ok: false, error: {code, message}}` |

Example:

```sh
mosquitto_pub -t command/macbook/shellomancy/attach \
  -m '{"session_id": "1f8b2155-...", "color": "cyan", "request_id": "r1"}'
mosquitto_sub -t status/macbook/shellomancy/reply -C 1
```

## Commands

- **attach** opens a tab running `claude attach <first 8 characters of session_id>`. The bridge builds that command itself. `session_id` must be lowercase hex (a Claude session id or its 8-character prefix). Any other field naming a command is ignored. `title` defaults to `⑂ <id8>`. `color` is one of the eight ANSI names (`red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `white`, `black`); the app also takes `bright_<name>`, fixed hues and `#rrggbb`, but the bridge doesn't pass those yet. `cwd` must be absolute. `focus` defaults to true.
- **focus** activates a tab by id (from the state topic) and brings the app to the front.
- **todo** opens a tab running Claude on an Omnispindle todo, using the todo's id as the Claude session id, so sharing the same todo again comes back to the same conversation:
  - If a session with that id exists under the tab's config dir or `~/.claude`, it runs `claude --resume <todo_id>` (with that config dir) in the directory that session started in.
  - Otherwise it runs `claude --session-id <todo_id> 'Work Omnispindle todo <todo_id>: read it with get_todo, then plan before editing.'`. The claude-prime `session_start` hook treats a UUID session id as a todo launch and adds the todo's context.
  - The directory for a new session is the first of: the project's `relative_path` (from Omnispindle, relative to `$SEAT_OF_MADNESS`, if that folder exists), a folder named like the project in the lab root, `projects/*` or `projects/*/*` (ignoring case, `-`, `_` and `.`), or the lab root itself. When it falls back to the lab root, the tab title starts with `⌂` and the tab prints which project had no folder. Setting the project's `relative_path` in Inventorium fixes that.
  - `todo_id` must be a lowercase UUID and `project` a lowercase name (`[a-z0-9._-]`). `relative_path` may not leave the lab root, including through a symlink. The todo's text is never part of the payload.
  - The payload must be signed: `sig` is the hex HMAC-SHA256, under the shared key, of `"shellomancy-todo\n<todo_id>\n<project>\n<relative_path or empty>\n<ts>"`, where `ts` is Unix seconds within 300 seconds of the bridge's clock. Each signature works once. `sign_todo()` in the bridge builds it. Refusals reply `unauthorized`, and with no key configured the reply is `not_configured`.

Anything else gets an `unsupported_action` reply.

## Security

Anyone who can publish to the broker can use `attach` and `focus`. The bridge never accepts a command string, so the worst they can do is open a tab attached to an existing Claude session on this machine, or switch tabs. `todo` starts a new Claude session, which is more than that, so it also needs a signature from a holder of the shared key. The eaws broker accepted anonymous clients when this was checked on 2026-12-07. Shellomancy still applies its own checks (the scripting mode, field validation). If your broker is reachable beyond machines you trust, put authentication on it or don't run the bridge.

## Not built yet

- Tab titles and working directories in the state. `tab.list` doesn't return them; `tab.inspect` per tab could.
- Event push. The control API has no event stream, so changes are found by polling.
- A launchd agent to run the bridge at login.
- A launcher choice for `todo` (for example `emclau` for work projects). It always runs `claude`, and looks for sessions only in one config dir.
