#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.9"
# dependencies = ["paho-mqtt>=2"]
# ///
"""Bridge a running Shellomancy app to the workshop's MQTT broker.

Publishes (same broker and device naming as the claude-prime hooks):

    status/<device>/shellomancy/state   retained; running instances and their tabs
    status/<device>/shellomancy/event   tab_opened / tab_closed / instance_started / instance_stopped
    status/<device>/shellomancy/reply   one reply per command: {request_id, ok, data | error}

Accepts commands (JSON payloads):

    command/<device>/shellomancy/attach  {"session_id": "1f8b2155...", "title"?, "cwd"?, "color"?, "focus"?, "request_id"?}
        opens a tab running `claude attach <id8>`
    command/<device>/shellomancy/focus   {"tab_id": "...", "instance_id"?, "request_id"?}
    command/<device>/shellomancy/todo    {"todo_id": "<uuid>", "project": "inventorium", "relative_path"?, "ts", "sig", "title"?, "color"?, "focus"?, "request_id"?}
        opens a tab running Claude on an Omnispindle todo, with the todo id as
        the session id: `claude --resume <id>` if that session exists, else
        `claude --session-id <id> '<fixed prompt naming the id>'`. Signed:
        sig = HMAC-SHA256(key, todo_message(...)), ts within TODO_SIG_WINDOW
        seconds, each sig used once. Off unless a key is configured.

Never accepts a command string: `attach` builds `claude attach <id8>` itself
from a hex session id, and `todo` builds its command from a validated UUID, so
anyone who can publish to the broker can at most attach to or start a Claude
session, or focus a tab. Todo text never travels in a payload; Claude reads the
todo itself (the claude-prime session_start hook, and the prompt names the id).

Environment: MADNESS_MQTT_HOST / MADNESS_MQTT_PORT, else ~/.mad/mqtt.env (shared
by the Madness tools), else localhost:1883 (the eaws broker is on 4140),
DeNa (device name, default macbook), SHELLOMANCY_MQTT_POLL (seconds, default 5),
SEAT_OF_MADNESS (the lab root `todo` resolves folders under, default
~/lab/madness_interactive), SHELLOMANCY_TODO_CONFIG_DIR, else CLAUDE_CONFIG_DIR
(the Claude config a `todo` tab runs with, passed as CLAUDE_CONFIG_DIR=… since
the tab's shell doesn't inherit the bridge's; neither set: plain `claude`, i.e.
~/.claude; existing sessions are looked for there and in ~/.claude), SHELLOMANCY_TODO_KEY or
~/.mad/shellomancy/todo_bridge.key (the shared `todo` signing key, at least
32 characters; without one `todo` replies not_configured).

Run: script/shellomancy_mqtt/shellomancy_mqtt.py   (uv fetches paho-mqtt)
"""

import hashlib
import hmac
import json
import os
import re
import shlex
import sys
import time
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Tuple

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "shellomancy_client"))
import shellomancy_client  # noqa: E402

SESSION_ID_RE = re.compile(r"[0-9a-f]{8}(?:[0-9a-f-]{0,28})")
TODO_ID_RE = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
PROJECT_RE = re.compile(r"[a-z0-9][a-z0-9._-]{0,63}")
TAB_COLORS = {"red", "green", "yellow", "blue", "magenta", "cyan", "white", "black"}
MAX_TITLE = 80
MAX_REQUEST_ID = 64
TODO_SIG_WINDOW = 300
MIN_TODO_KEY = 32
TODO_KEY_FILE = os.path.expanduser("~/.mad/shellomancy/todo_bridge.key")


class CommandError(Exception):
    def __init__(self, code: str, message: str):
        super().__init__(message)
        self.code = code
        self.message = message


def topics(device: str) -> Dict[str, str]:
    base = f"status/{device}/shellomancy"
    return {
        "state": f"{base}/state",
        "event": f"{base}/event",
        "reply": f"{base}/reply",
        "commands": f"command/{device}/shellomancy/+",
    }


def _clean_text(value: Any, field: str, limit: int) -> str:
    if not isinstance(value, str) or not value.strip():
        raise CommandError("invalid_params", f"{field} must be a non-empty string")
    if len(value) > limit or any(ch in value for ch in "\r\n") or any(ord(ch) < 32 for ch in value):
        raise CommandError("invalid_params", f"{field} is too long or has control characters")
    return value.strip()


def _folder_key(name: str) -> str:
    """Project names are lowercase; folders aren't (Inventorium, madnessDesktop, EventGhost-Rust)."""
    return re.sub(r"[-_.]", "", name.lower())


def resolve_project_dir(project: str, relative_path: Optional[str], root: Path) -> Tuple[Path, str]:
    """Where a todo's tab opens, and which rule picked it.

    1. the project's relative_path from Omnispindle, if it names a folder inside root
    2. a folder under root, root/projects/* or root/projects/*/* named like the project
    3. root itself
    """
    root = root.resolve()
    if relative_path is not None:
        candidate = (root / relative_path).resolve()
        if candidate != root and root not in candidate.parents:
            raise CommandError("invalid_params", "relative_path must stay inside the lab root")
        if candidate.is_dir():
            return candidate, "relative_path"
    key = _folder_key(project)
    for pattern in ("*", "projects/*", "projects/*/*"):
        for folder in sorted(root.glob(pattern)):
            if folder.is_dir() and _folder_key(folder.name) == key:
                return folder, "folder_match"
    return root, "fallback"


def find_claude_session(session_id: str, config_dirs: List[Path]) -> Optional[Path]:
    """The transcript of an existing Claude session with this id, if there is one."""
    for config_dir in config_dirs:
        for transcript in sorted((config_dir / "projects").glob(f"*/{session_id}.jsonl")):
            return transcript
    return None


def session_cwd(transcript: Path, max_lines: int = 200) -> Optional[str]:
    """The cwd a session ran in, from the first transcript record that has one."""
    try:
        with open(transcript) as handle:
            for _, line in zip(range(max_lines), handle):
                try:
                    cwd = json.loads(line).get("cwd")
                except (ValueError, AttributeError):
                    continue
                if isinstance(cwd, str) and os.path.isabs(cwd):
                    return cwd
    except OSError:
        pass
    return None


def todo_message(todo_id: str, project: str, relative_path: Optional[str], ts: int) -> bytes:
    """What a `todo` publisher signs; the bridge rebuilds it from the payload."""
    return f"shellomancy-todo\n{todo_id}\n{project}\n{relative_path or ''}\n{ts}".encode()


def sign_todo(key: str, todo_id: str, project: str, relative_path: Optional[str], ts: int) -> str:
    return hmac.new(key.encode(), todo_message(todo_id, project, relative_path, ts), hashlib.sha256).hexdigest()


def load_todo_key(environ=os.environ, path: str = TODO_KEY_FILE) -> Optional[str]:
    key = environ.get("SHELLOMANCY_TODO_KEY")
    if not key:
        try:
            with open(path) as handle:
                key = handle.read().strip()
        except OSError:
            return None
    return key if len(key) >= MIN_TODO_KEY else None


def default_mad_root(environ=os.environ) -> Path:
    return Path(environ.get("SEAT_OF_MADNESS") or os.path.expanduser("~/lab/madness_interactive"))


def default_todo_config_dir(environ=os.environ) -> Optional[Path]:
    """The Claude config a `todo` tab runs with; None runs plain `claude` (~/.claude)."""
    value = environ.get("SHELLOMANCY_TODO_CONFIG_DIR") or environ.get("CLAUDE_CONFIG_DIR")
    return Path(os.path.expanduser(value)) if value else None


def claude_dirs_for(config_dir: Optional[Path]) -> List[Path]:
    """Where to look for an existing session: the tab's config dir, then ~/.claude."""
    home = Path(os.path.expanduser("~/.claude"))
    return [config_dir, home] if config_dir and config_dir != home else [home]


def claude_launch(config_dir: Optional[Path]) -> str:
    return f"CLAUDE_CONFIG_DIR={shlex.quote(str(config_dir))} claude" if config_dir else "claude"


_FROM_ENV = object()


class Bridge:
    """MQTT-agnostic core: turns commands into client calls and polls state."""

    def __init__(
        self,
        device: str,
        publish: Callable[[str, Dict[str, Any], bool], None],
        client=shellomancy_client,
        clock: Callable[[], float] = time.time,
        mad_root: Optional[Path] = None,
        claude_config_dir: Any = _FROM_ENV,
        todo_key: Optional[str] = None,
    ):
        self.device = device
        self.topics = topics(device)
        self.publish = publish
        self.client = client
        self.clock = clock
        self.mad_root = mad_root or default_mad_root()
        self.claude_config_dir = default_todo_config_dir() if claude_config_dir is _FROM_ENV else claude_config_dir
        self.todo_key = todo_key
        self._used_sigs: Dict[str, float] = {}
        self._last_state: Optional[Dict[str, Any]] = None

    # -- commands -----------------------------------------------------------

    def handle_command(self, topic: str, raw: bytes) -> Dict[str, Any]:
        """Run one command and publish (and return) its reply."""
        request_id = None
        try:
            try:
                payload = json.loads(raw or b"{}")
            except ValueError:
                raise CommandError("invalid_request", "payload is not JSON")
            if not isinstance(payload, dict):
                raise CommandError("invalid_request", "payload must be a JSON object")
            if "request_id" in payload:
                request_id = _clean_text(payload["request_id"], "request_id", MAX_REQUEST_ID)
            kind = topic.rsplit("/", 1)[-1]
            if kind == "attach":
                data = self._attach(payload)
            elif kind == "focus":
                data = self._focus(payload)
            elif kind == "todo":
                data = self._todo(payload)
            else:
                raise CommandError("unsupported_action", f"unknown command {kind!r}")
            reply = {"request_id": request_id, "command": kind, "ok": True, "data": data}
        except CommandError as err:
            reply = {"request_id": request_id, "ok": False, "error": {"code": err.code, "message": err.message}}
        except shellomancy_client.ShellomancyError as err:
            reply = {"request_id": request_id, "ok": False, "error": {"code": err.code, "message": err.message}}
        self.publish(self.topics["reply"], reply, False)
        return reply

    def _attach(self, payload: Dict[str, Any]) -> Dict[str, Any]:
        session_id = payload.get("session_id")
        if not isinstance(session_id, str) or not SESSION_ID_RE.fullmatch(session_id):
            raise CommandError("invalid_params", "session_id must be a lowercase hex Claude session id")
        id8 = session_id[:8]
        title = _clean_text(payload["title"], "title", MAX_TITLE) if "title" in payload else f"⑂ {id8}"
        color = payload.get("color")
        if color is not None and color not in TAB_COLORS:
            raise CommandError("invalid_params", f"color must be one of {sorted(TAB_COLORS)}")
        cwd = payload.get("cwd")
        if cwd is not None and (not isinstance(cwd, str) or not os.path.isabs(cwd)):
            raise CommandError("invalid_params", "cwd must be an absolute path")
        focus = payload.get("focus", True)
        if not isinstance(focus, bool):
            raise CommandError("invalid_params", "focus must be true or false")
        return self._open_tab(command=f"claude attach {id8}", cwd=cwd, title=title, color=color, focus=focus)

    def _open_tab(self, **kwargs) -> Dict[str, Any]:
        """open_tab, into a window of our choosing when the app has no active one.

        A command from MQTT usually arrives while Shellomancy is in the background, and then
        tab.create refuses with ambiguous_target. Use the first ordinary (non-quake) window,
        else the first window of any kind.
        """
        try:
            return self.client.open_tab(**kwargs)
        except shellomancy_client.ShellomancyError as err:
            if err.code != "ambiguous_target":
                raise
            windows = self.client.send("window.list", {}).get("windows", [])
            ordered = sorted(windows, key=lambda w: (bool(w.get("is_quake")), w.get("index", 0)))
            if not ordered:
                raise
            return self.client.open_tab(window_id=str(ordered[0]["window_id"]), **kwargs)

    def _todo(self, payload: Dict[str, Any]) -> Dict[str, Any]:
        todo_id = payload.get("todo_id")
        if not isinstance(todo_id, str) or not TODO_ID_RE.fullmatch(todo_id):
            raise CommandError("invalid_params", "todo_id must be a lowercase UUID")
        project = payload.get("project")
        if not isinstance(project, str) or not PROJECT_RE.fullmatch(project):
            raise CommandError("invalid_params", "project must be a lowercase project name")
        relative_path = payload.get("relative_path")
        if relative_path in ("", None):
            relative_path = None
        else:
            relative_path = _clean_text(relative_path, "relative_path", 256)
            if os.path.isabs(relative_path):
                raise CommandError("invalid_params", "relative_path must be relative to the lab root")
        color = payload.get("color")
        if color is not None and color not in TAB_COLORS:
            raise CommandError("invalid_params", f"color must be one of {sorted(TAB_COLORS)}")
        focus = payload.get("focus", True)
        if not isinstance(focus, bool):
            raise CommandError("invalid_params", "focus must be true or false")
        title = _clean_text(payload["title"], "title", MAX_TITLE) if "title" in payload else None
        # Last, so a payload refused for a bad field doesn't use up its signature.
        self._check_todo_sig(payload, todo_id, project, relative_path)

        id8 = todo_id[:8]
        cwd, cwd_source = resolve_project_dir(project, relative_path, self.mad_root)
        transcript = find_claude_session(todo_id, claude_dirs_for(self.claude_config_dir))
        if transcript is not None:
            # Resume where the session started and with the config it was saved under
            # (<config>/projects/<slug>/<id>.jsonl), or --resume won't find it.
            earlier = session_cwd(transcript)
            if earlier and os.path.isdir(earlier):
                cwd, cwd_source = Path(earlier), "session"
            command = f"{claude_launch(transcript.parents[2])} --resume {todo_id}"
        else:
            prompt = f"Work Omnispindle todo {todo_id}: read it with get_todo, then plan before editing."
            command = f"{claude_launch(self.claude_config_dir)} --session-id {todo_id} '{prompt}'"
        if cwd_source == "fallback":
            # project matched PROJECT_RE, so it is safe inside single quotes.
            command = f"echo '⌂ no folder found for project {project}; set its relative_path in Inventorium' && {command}"
        title = title or f"{'⌂ ' if cwd_source == 'fallback' else ''}{project} · {id8}"

        data = self._open_tab(command=command, cwd=str(cwd), title=title, color=color, focus=focus)
        return dict(data, todo_id=todo_id, cwd=str(cwd), cwd_source=cwd_source, resumed=transcript is not None)

    def _check_todo_sig(self, payload: Dict[str, Any], todo_id: str, project: str, relative_path: Optional[str]) -> None:
        """The broker takes anonymous clients, so `todo` trusts only signed payloads."""
        if not self.todo_key:
            raise CommandError("not_configured", "no todo signing key; set SHELLOMANCY_TODO_KEY or ~/.mad/shellomancy/todo_bridge.key")
        ts, sig = payload.get("ts"), payload.get("sig")
        if not isinstance(ts, int) or isinstance(ts, bool) or not isinstance(sig, str):
            raise CommandError("unauthorized", "todo needs an integer ts and a sig")
        now = self.clock()
        if abs(now - ts) > TODO_SIG_WINDOW:
            raise CommandError("unauthorized", "ts is outside the signing window")
        expected = sign_todo(self.todo_key, todo_id, project, relative_path, ts)
        if not hmac.compare_digest(expected, sig):
            raise CommandError("unauthorized", "bad signature")
        self._used_sigs = {used: at for used, at in self._used_sigs.items() if now - at <= 2 * TODO_SIG_WINDOW}
        if sig in self._used_sigs:
            raise CommandError("unauthorized", "signature already used")
        self._used_sigs[sig] = now

    def _focus(self, payload: Dict[str, Any]) -> Dict[str, Any]:
        tab_id = _clean_text(payload.get("tab_id"), "tab_id", MAX_REQUEST_ID)
        instance = None
        if "instance_id" in payload:
            instance = self.client.select_instance(_clean_text(payload["instance_id"], "instance_id", MAX_REQUEST_ID))
        target = {"tab": {"type": "id", "id": tab_id}}
        data = self.client.send("tab.activate", {"mode": "target"}, target=target, instance=instance)
        self.client.send("app.focus", {}, instance=instance)
        return data

    # -- state --------------------------------------------------------------

    def snapshot(self) -> Dict[str, Any]:
        instances = []
        for record in self.client.list_instances():
            entry = {
                "instance_id": record["instance_id"],
                "pid": record["pid"],
                "app_version": record.get("app_version"),
                "started_at": record.get("started_at"),
                "tabs": [],
            }
            try:
                entry["tabs"] = self.client.send("tab.list", {}, instance=record).get("tabs", [])
            except shellomancy_client.ShellomancyError as err:
                entry["error"] = err.code
            instances.append(entry)
        return {"device": self.device, "instances": instances}

    def poll(self) -> Tuple[Dict[str, Any], List[Dict[str, Any]]]:
        """Publish state if it changed, plus events for what changed."""
        state = self.snapshot()
        events = diff_events(self._last_state, state)
        if state != self._last_state:
            self.publish(self.topics["state"], dict(state, updated_at=self.clock()), True)
            for event in events:
                self.publish(self.topics["event"], dict(event, at=self.clock()), False)
            self._last_state = state
        return state, events


def diff_events(old: Optional[Dict[str, Any]], new: Dict[str, Any]) -> List[Dict[str, Any]]:
    def index(state):
        return {
            inst["instance_id"]: {tab["tab_id"]: tab for tab in inst.get("tabs", [])}
            for inst in (state or {}).get("instances", [])
        }

    if old is None:
        return []
    before, after = index(old), index(new)
    events: List[Dict[str, Any]] = []
    for instance_id in after.keys() - before.keys():
        events.append({"event": "instance_started", "instance_id": instance_id})
    for instance_id in before.keys() - after.keys():
        events.append({"event": "instance_stopped", "instance_id": instance_id})
    for instance_id in after.keys() & before.keys():
        for tab_id in after[instance_id].keys() - before[instance_id].keys():
            events.append({"event": "tab_opened", "instance_id": instance_id, "tab": after[instance_id][tab_id]})
        for tab_id in before[instance_id].keys() - after[instance_id].keys():
            events.append({"event": "tab_closed", "instance_id": instance_id, "tab_id": tab_id})
    return events


MAD_MQTT_ENV = os.path.expanduser("~/.mad/mqtt.env")


def mad_mqtt_env(path: str = MAD_MQTT_ENV) -> dict:
    """KEY=VALUE lines from ~/.mad/mqtt.env; empty if it's missing."""
    values = {}
    try:
        with open(path) as handle:
            for line in handle:
                line = line.strip()
                if line and not line.startswith("#") and "=" in line:
                    key, value = line.split("=", 1)
                    values[key.strip()] = value.strip().strip("'\"")
    except OSError:
        pass
    return values


def broker(environ=os.environ, shared=None) -> tuple:
    """The environment, then ~/.mad/mqtt.env, then localhost:1883."""
    shared = mad_mqtt_env() if shared is None else shared
    host = environ.get("MADNESS_MQTT_HOST") or shared.get("MADNESS_MQTT_HOST") or "localhost"
    port = int(environ.get("MADNESS_MQTT_PORT") or shared.get("MADNESS_MQTT_PORT") or 1883)
    return host, port


def main() -> int:
    import paho.mqtt.client as mqtt

    host, port = broker()
    device = os.environ.get("DeNa", "macbook")
    interval = float(os.environ.get("SHELLOMANCY_MQTT_POLL", "5"))

    mq = mqtt.Client(mqtt.CallbackAPIVersion.VERSION2, client_id=f"shellomancy-bridge-{device}")

    def publish(topic, payload, retain):
        mq.publish(topic, json.dumps(payload), qos=1, retain=retain)

    todo_key = load_todo_key()
    bridge = Bridge(device, publish, todo_key=todo_key)
    if not todo_key:
        print("shellomancy-mqtt: no todo signing key, the todo command is off", file=sys.stderr)

    def on_connect(client, userdata, flags, reason_code, properties):
        client.subscribe(bridge.topics["commands"], qos=1)
        print(f"shellomancy-mqtt: connected to {host}:{port} as {device}", file=sys.stderr)

    def on_message(client, userdata, message):
        reply = bridge.handle_command(message.topic, message.payload)
        status = "ok" if reply["ok"] else reply["error"]["code"]
        print(f"shellomancy-mqtt: {message.topic} -> {status}", file=sys.stderr)

    mq.on_connect = on_connect
    mq.on_message = on_message
    mq.will_set(bridge.topics["state"], json.dumps({"device": device, "instances": [], "bridge": "offline"}), qos=1, retain=True)
    # connect_async + loop_start keeps retrying, so a broker that is down at
    # startup (or restarts later) doesn't kill the bridge.
    mq.reconnect_delay_set(min_delay=1, max_delay=60)
    mq.connect_async(host, port, keepalive=30)
    mq.loop_start()
    try:
        while True:
            try:
                bridge.poll()
            except Exception as err:  # keep the bridge alive across app restarts
                print(f"shellomancy-mqtt: poll failed: {err}", file=sys.stderr)
            time.sleep(interval)
    except KeyboardInterrupt:
        return 0
    finally:
        mq.loop_stop()
        mq.disconnect()


if __name__ == "__main__":
    sys.exit(main())
