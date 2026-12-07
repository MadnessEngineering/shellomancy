"""Tests for the Shellomancy MQTT bridge core (no broker, no app).

Run: python3 -m unittest discover -s script/shellomancy_mqtt -v
"""

import importlib.util
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

import shellomancy_mqtt as bridge_mod
from shellomancy_client import ShellomancyError


class FakeClient:
    """Stands in for shellomancy_client; records calls."""

    def __init__(self):
        self.calls = []
        self.instances = [{"instance_id": "inst_a", "pid": 1, "started_at": "t0", "app_version": None}]
        self.tabs = {"inst_a": [{"tab_id": "t1", "index": 0, "is_active": True}]}
        self.fail_with = None
        self.fail_once = None
        self.windows = []

    def list_instances(self):
        return list(self.instances)

    def select_instance(self, instance_id=None):
        for record in self.instances:
            if instance_id in (None, record["instance_id"]):
                return record
        raise ShellomancyError("no_instance", "none")

    def open_tab(self, **kwargs):
        self.calls.append(("open_tab", kwargs))
        if self.fail_with:
            raise ShellomancyError(self.fail_with, "refused")
        if self.fail_once:
            code, self.fail_once = self.fail_once, None
            raise ShellomancyError(code, "refused")
        return {"created": True, "command_queued": True}

    def send(self, action, params=None, target=None, instance=None):
        self.calls.append(("send", action, params, target, instance))
        if action == "tab.list":
            return {"tabs": self.tabs.get(instance["instance_id"], [])}
        if action == "window.list":
            return {"windows": list(self.windows)}
        return {"ok": True}


class BridgeTest(unittest.TestCase):
    def setUp(self):
        self.published = []
        self.client = FakeClient()
        self.bridge = bridge_mod.Bridge(
            "macbook",
            lambda topic, payload, retain: self.published.append((topic, payload, retain)),
            client=self.client,
            clock=lambda: 1000.0,
        )

    def command(self, name, payload):
        return self.bridge.handle_command(
            f"command/macbook/shellomancy/{name}", json.dumps(payload).encode()
        )

    def test_attach_builds_the_command_from_a_validated_id(self):
        reply = self.command("attach", {"session_id": "1f8b2155-aaaa-bbbb-cccc-000000000000", "request_id": "r1", "color": "cyan"})

        self.assertTrue(reply["ok"], reply)
        self.assertEqual(reply["request_id"], "r1")
        kind, kwargs = self.client.calls[0]
        self.assertEqual(kind, "open_tab")
        self.assertEqual(kwargs["command"], "claude attach 1f8b2155")
        self.assertEqual(kwargs["title"], "⑂ 1f8b2155")
        self.assertEqual(kwargs["color"], "cyan")
        self.assertTrue(kwargs["focus"])
        self.assertEqual(self.published, [("status/macbook/shellomancy/reply", reply, False)])

    def test_attach_rejects_anything_that_is_not_a_hex_session_id(self):
        for bad in ["1f8b2155; rm -rf ~", "$(whoami)", "1F8B2155", "abc", "", 12345678, None]:
            reply = self.command("attach", {"session_id": bad})
            self.assertFalse(reply["ok"], bad)
            self.assertEqual(reply["error"]["code"], "invalid_params")
        self.assertEqual(self.client.calls, [])

    def test_attach_never_takes_a_command_field(self):
        reply = self.command("attach", {"session_id": "1f8b2155", "command": "rm -rf ~"})
        self.assertTrue(reply["ok"])
        self.assertEqual(self.client.calls[0][1]["command"], "claude attach 1f8b2155")

    def test_attach_validates_optional_fields(self):
        for payload in [
            {"title": "two\nlines"},
            {"title": "x" * 200},
            {"color": "chartreuse"},
            {"cwd": "relative/dir"},
            {"focus": "yes"},
        ]:
            reply = self.command("attach", dict(payload, session_id="1f8b2155"))
            self.assertEqual(reply["error"]["code"], "invalid_params", payload)
        self.assertEqual(self.client.calls, [])

    def test_with_no_active_window_the_tab_goes_to_the_first_ordinary_window(self):
        self.client.fail_once = "ambiguous_target"
        self.client.windows = [
            {"window_id": "0", "index": 0, "is_quake": True},
            {"window_id": "2", "index": 2, "is_quake": False},
            {"window_id": "1", "index": 1, "is_quake": False},
        ]
        reply = self.command("attach", {"session_id": "1f8b2155"})

        self.assertTrue(reply["ok"], reply)
        opens = [call[1] for call in self.client.calls if call[0] == "open_tab"]
        self.assertEqual(len(opens), 2)
        self.assertNotIn("window_id", opens[0])
        self.assertEqual(opens[1]["window_id"], "1")
        self.assertEqual(opens[1]["command"], "claude attach 1f8b2155")

    def test_no_windows_at_all_relays_the_refusal(self):
        self.client.fail_once = "ambiguous_target"
        reply = self.command("attach", {"session_id": "1f8b2155"})
        self.assertEqual(reply["error"]["code"], "ambiguous_target")

    def test_app_errors_are_relayed(self):
        self.client.fail_with = "insufficient_permissions"
        reply = self.command("attach", {"session_id": "1f8b2155"})
        self.assertEqual(reply["error"]["code"], "insufficient_permissions")

    def test_bad_payloads_and_unknown_commands(self):
        reply = self.bridge.handle_command("command/macbook/shellomancy/attach", b"not json")
        self.assertEqual(reply["error"]["code"], "invalid_request")
        reply = self.command("exec", {"command": "ls"})
        self.assertEqual(reply["error"]["code"], "unsupported_action")

    def test_focus_activates_the_tab_then_raises_the_app(self):
        reply = self.command("focus", {"tab_id": "t1"})
        self.assertTrue(reply["ok"], reply)
        self.assertEqual(
            self.client.calls[0][1:4],
            ("tab.activate", {"mode": "target"}, {"tab": {"type": "id", "id": "t1"}}),
        )
        self.assertEqual(self.client.calls[1][1], "app.focus")

    def test_poll_publishes_retained_state_only_when_it_changes(self):
        self.bridge.poll()
        self.bridge.poll()
        states = [p for p in self.published if p[0] == "status/macbook/shellomancy/state"]
        self.assertEqual(len(states), 1)
        topic, payload, retain = states[0]
        self.assertTrue(retain)
        self.assertEqual(payload["instances"][0]["tabs"], [{"tab_id": "t1", "index": 0, "is_active": True}])
        self.assertEqual(payload["updated_at"], 1000.0)

    def test_poll_emits_tab_and_instance_events(self):
        self.bridge.poll()
        self.client.tabs["inst_a"] = [{"tab_id": "t2", "index": 0, "is_active": True}]
        self.client.instances.append({"instance_id": "inst_b", "pid": 2, "started_at": "t1", "app_version": None})
        _, events = self.bridge.poll()

        kinds = sorted((e["event"], e.get("tab_id") or e.get("tab", {}).get("tab_id") or e["instance_id"]) for e in events)
        self.assertEqual(
            kinds,
            [("instance_started", "inst_b"), ("tab_closed", "t1"), ("tab_opened", "t2")],
        )
        published_events = [p for p in self.published if p[0] == "status/macbook/shellomancy/event"]
        self.assertEqual(len(published_events), 3)
        self.assertTrue(all(not retain for _, _, retain in published_events))

    def test_first_poll_emits_no_events(self):
        _, events = self.bridge.poll()
        self.assertEqual(events, [])


HERE = Path(__file__).resolve().parent
MOSQUITTO = shutil.which("mosquitto") or "/opt/homebrew/sbin/mosquitto"


TODO_ID = "3aa08a0c-1234-4abc-8def-0123456789ab"
TODO_KEY = "k" * 40
NOW = 1_800_000_000


class TodoCommandTest(unittest.TestCase):
    """`todo`: open Claude on an Omnispindle todo, the todo id as the session id."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.root = (self.tmp / "lab").resolve()
        for folder in ["Anathesmelt", "projects/common/Inventorium", "projects/rust/EventGhost-Rust", "projects/common/odd_name"]:
            (self.root / folder).mkdir(parents=True)
        (self.tmp / "outside").mkdir()
        self.claude_dir = self.tmp / "claude"
        self.published = []
        self.client = FakeClient()
        self.bridge = bridge_mod.Bridge(
            "macbook",
            lambda topic, payload, retain: self.published.append((topic, payload, retain)),
            client=self.client,
            clock=lambda: NOW,
            mad_root=self.root,
            claude_config_dir=None,
            todo_key=TODO_KEY,
        )

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def command(self, payload, sign=True):
        if sign and isinstance(payload.get("todo_id"), str) and isinstance(payload.get("project"), str):
            payload = dict(payload, ts=NOW)
            relative_path = payload.get("relative_path") or None
            payload["sig"] = bridge_mod.sign_todo(TODO_KEY, payload["todo_id"], payload["project"], relative_path, NOW)
        return self.bridge.handle_command("command/macbook/shellomancy/todo", json.dumps(payload).encode())

    def test_unsigned_stale_forged_or_replayed_payloads_are_refused(self):
        base = {"todo_id": TODO_ID, "project": "inventorium"}
        good_sig = bridge_mod.sign_todo(TODO_KEY, TODO_ID, "inventorium", None, NOW)
        for payload in [
            base,
            dict(base, ts=NOW, sig="0" * 64),
            dict(base, ts=NOW, sig=bridge_mod.sign_todo("x" * 40, TODO_ID, "inventorium", None, NOW)),
            dict(base, ts=NOW - 301, sig=bridge_mod.sign_todo(TODO_KEY, TODO_ID, "inventorium", None, NOW - 301)),
            dict(base, ts=str(NOW), sig=good_sig),
            # a signature doesn't carry over to a different project or path
            dict(base, project="anathesmelt", ts=NOW, sig=good_sig),
            dict(base, relative_path="Anathesmelt", ts=NOW, sig=good_sig),
        ]:
            reply = self.command(payload, sign=False)
            self.assertEqual(reply["error"]["code"], "unauthorized", payload)
        self.assertEqual(self.client.calls, [])

        signed = dict(base, ts=NOW, sig=good_sig)
        self.assertTrue(self.command(signed, sign=False)["ok"])
        self.assertEqual(self.command(signed, sign=False)["error"]["code"], "unauthorized")
        self.assertEqual(len(self.client.calls), 1)

    def test_without_a_key_the_command_is_off(self):
        self.bridge.todo_key = None
        reply = self.command({"todo_id": TODO_ID, "project": "inventorium"})
        self.assertEqual(reply["error"]["code"], "not_configured")
        self.assertEqual(self.client.calls, [])

    def test_key_lookup_needs_a_long_enough_key(self):
        path = self.tmp / "todo_bridge.key"
        self.assertIsNone(bridge_mod.load_todo_key({}, str(path)))
        path.write_text("short\n")
        self.assertIsNone(bridge_mod.load_todo_key({}, str(path)))
        path.write_text(TODO_KEY + "\n")
        self.assertEqual(bridge_mod.load_todo_key({}, str(path)), TODO_KEY)
        self.assertEqual(bridge_mod.load_todo_key({"SHELLOMANCY_TODO_KEY": "e" * 32}, str(path)), "e" * 32)

    def opened(self):
        kind, kwargs = self.client.calls[-1]
        self.assertEqual(kind, "open_tab")
        return kwargs

    def test_new_session_uses_the_todo_id_and_a_fixed_prompt(self):
        reply = self.command({"todo_id": TODO_ID, "project": "inventorium", "request_id": "r1"})

        self.assertTrue(reply["ok"], reply)
        tab = self.opened()
        self.assertEqual(
            tab["command"],
            f"claude --session-id {TODO_ID} 'Work Omnispindle todo {TODO_ID}: read it with get_todo, then plan before editing.'",
        )
        self.assertEqual(tab["cwd"], str(self.root / "projects/common/Inventorium"))
        self.assertEqual(tab["title"], "inventorium · 3aa08a0c")
        self.assertEqual(reply["data"]["cwd_source"], "folder_match")
        self.assertFalse(reply["data"]["resumed"])

    def test_folder_match_ignores_case_and_separators_and_checks_the_lab_root(self):
        for project, expected in [
            ("eventghost-rust", "projects/rust/EventGhost-Rust"),
            ("oddname", "projects/common/odd_name"),
            ("anathesmelt", "Anathesmelt"),
        ]:
            reply = self.command({"todo_id": TODO_ID, "project": project})
            self.assertEqual(reply["data"]["cwd"], str(self.root / expected), project)

    def test_relative_path_wins_when_it_names_a_folder(self):
        reply = self.command({"todo_id": TODO_ID, "project": "inventorium", "relative_path": "projects/rust/EventGhost-Rust"})
        self.assertEqual(reply["data"]["cwd"], str(self.root / "projects/rust/EventGhost-Rust"))
        self.assertEqual(reply["data"]["cwd_source"], "relative_path")

    def test_a_stale_relative_path_falls_through_to_the_folder_match(self):
        reply = self.command({"todo_id": TODO_ID, "project": "inventorium", "relative_path": "projects/inventorium"})
        self.assertEqual(reply["data"]["cwd_source"], "folder_match")

    def test_no_match_opens_at_the_lab_root_and_says_so(self):
        reply = self.command({"todo_id": TODO_ID, "project": "nowhere"})

        tab = self.opened()
        self.assertEqual(tab["cwd"], str(self.root))
        self.assertEqual(tab["title"], "⌂ nowhere · 3aa08a0c")
        self.assertTrue(tab["command"].startswith("echo '⌂ no folder found for project nowhere; set its relative_path in Inventorium' && claude --session-id "))
        self.assertEqual(reply["data"]["cwd_source"], "fallback")

    def test_relative_path_cannot_leave_the_lab_root(self):
        os.symlink(self.tmp / "outside", self.root / "projects/escape")
        for bad in ["../outside", "projects/../../outside", "/etc", "projects/escape", "a\nb"]:
            reply = self.command({"todo_id": TODO_ID, "project": "inventorium", "relative_path": bad})
            self.assertEqual(reply["error"]["code"], "invalid_params", bad)
        self.assertEqual(self.client.calls, [])

    def test_a_config_dir_is_passed_to_the_tab(self):
        self.bridge.claude_config_dir = self.tmp / "work config"
        self.command({"todo_id": TODO_ID, "project": "inventorium"})
        self.assertTrue(self.opened()["command"].startswith(f"CLAUDE_CONFIG_DIR='{self.tmp}/work config' claude --session-id {TODO_ID} "))

    def test_config_dir_lookup_order(self):
        home = Path(os.path.expanduser("~/.claude"))
        self.assertIsNone(bridge_mod.default_todo_config_dir({}))
        self.assertEqual(bridge_mod.default_todo_config_dir({"CLAUDE_CONFIG_DIR": "/a"}), Path("/a"))
        self.assertEqual(bridge_mod.default_todo_config_dir({"CLAUDE_CONFIG_DIR": "/a", "SHELLOMANCY_TODO_CONFIG_DIR": "/b"}), Path("/b"))
        self.assertEqual(bridge_mod.claude_dirs_for(None), [home])
        self.assertEqual(bridge_mod.claude_dirs_for(Path("/a")), [Path("/a"), home])
        self.assertEqual(bridge_mod.claude_dirs_for(home), [home])

    def test_existing_session_resumes_where_it_started(self):
        self.bridge.claude_config_dir = self.claude_dir
        started_in = self.root / "projects/common/odd_name"
        transcript = self.claude_dir / "projects" / "-some-slug" / f"{TODO_ID}.jsonl"
        transcript.parent.mkdir(parents=True)
        transcript.write_text(
            json.dumps({"type": "custom-title", "sessionId": TODO_ID}) + "\n"
            + "not json\n"
            + json.dumps({"type": "user", "cwd": str(started_in), "sessionId": TODO_ID}) + "\n"
        )

        reply = self.command({"todo_id": TODO_ID, "project": "inventorium"})

        tab = self.opened()
        self.assertEqual(tab["command"], f"CLAUDE_CONFIG_DIR={self.claude_dir} claude --resume {TODO_ID}")
        self.assertEqual(tab["cwd"], str(started_in))
        self.assertEqual(reply["data"]["cwd_source"], "session")
        self.assertTrue(reply["data"]["resumed"])

    def test_rejects_bad_ids_projects_and_command_fields(self):
        for payload in [
            {"todo_id": "3aa08a0c", "project": "inventorium"},
            {"todo_id": TODO_ID.upper(), "project": "inventorium"},
            {"todo_id": TODO_ID + "; rm -rf ~", "project": "inventorium"},
            {"todo_id": TODO_ID, "project": "Inventorium"},
            {"todo_id": TODO_ID, "project": "x'; rm -rf ~; '"},
            {"todo_id": TODO_ID},
            {"todo_id": TODO_ID, "project": "inventorium", "color": "chartreuse"},
            {"todo_id": TODO_ID, "project": "inventorium", "focus": "yes"},
            {"todo_id": TODO_ID, "project": "inventorium", "title": "two\nlines"},
        ]:
            reply = self.command(payload)
            self.assertEqual(reply["error"]["code"], "invalid_params", payload)
        self.assertEqual(self.client.calls, [])

        reply = self.command({"todo_id": TODO_ID, "project": "inventorium", "command": "rm -rf ~", "cwd": "/etc"})
        self.assertTrue(reply["ok"], reply)
        self.assertTrue(self.opened()["command"].startswith(f"claude --session-id {TODO_ID} "))
        self.assertEqual(self.opened()["cwd"], str(self.root / "projects/common/Inventorium"))


def _has_paho():
    return importlib.util.find_spec("paho") is not None


@unittest.skipUnless(
    os.path.exists(MOSQUITTO) and shutil.which("mosquitto_pub") and _has_paho(),
    "needs a mosquitto broker binary, mosquitto clients and paho-mqtt",
)
class EndToEndTest(unittest.TestCase):
    """Real broker + real bridge process + fake Shellomancy app."""

    def setUp(self):
        sys.path.insert(0, str(HERE.parent / "shellomancy_client"))
        spec = importlib.util.spec_from_file_location(
            "client_tests", HERE.parent / "shellomancy_client" / "test_shellomancy_client.py"
        )
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        self.tmp = tempfile.TemporaryDirectory(prefix="smq")
        self.app = module.FakeApp(Path(self.tmp.name))
        self.app.write_record()

        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            self.port = probe.getsockname()[1]
        self.broker = subprocess.Popen(
            [MOSQUITTO, "-p", str(self.port)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
        )
        time.sleep(0.5)
        env = dict(
            os.environ,
            MADNESS_MQTT_HOST="127.0.0.1",
            MADNESS_MQTT_PORT=str(self.port),
            DeNa="e2e",
            SHELLOMANCY_MQTT_POLL="0.5",
            WARP_LOCAL_CONTROL_DISCOVERY_DIR=self.tmp.name,
        )
        self.bridge = subprocess.Popen(
            [sys.executable, str(HERE / "shellomancy_mqtt.py")],
            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        time.sleep(1.5)

    def tearDown(self):
        self.bridge.terminate()
        self.bridge.wait(5)
        self.broker.terminate()
        self.broker.wait(5)
        self.app.close()
        self.tmp.cleanup()

    def _sub(self, topic, count=1, timeout=5):
        return subprocess.Popen(
            ["mosquitto_sub", "-h", "127.0.0.1", "-p", str(self.port), "-t", topic,
             "-C", str(count), "-W", str(timeout)],
            stdout=subprocess.PIPE, text=True,
        )

    def test_attach_command_round_trip_and_retained_state(self):
        reply_sub = self._sub("status/e2e/shellomancy/reply")
        time.sleep(0.5)
        subprocess.run(
            ["mosquitto_pub", "-h", "127.0.0.1", "-p", str(self.port),
             "-t", "command/e2e/shellomancy/attach",
             "-m", json.dumps({"session_id": "1f8b2155", "request_id": "e2e-1"})],
            check=True,
        )
        reply = json.loads(reply_sub.communicate(timeout=10)[0])
        self.assertTrue(reply["ok"], reply)
        self.assertEqual(reply["request_id"], "e2e-1")
        sent = self.app.http_requests[-1][2]["action"]
        self.assertEqual(sent["kind"], "tab.create")
        self.assertEqual(sent["params"]["command"], "claude attach 1f8b2155")

        state = json.loads(self._sub("status/e2e/shellomancy/state").communicate(timeout=10)[0])
        self.assertEqual(state["device"], "e2e")
        self.assertEqual(state["instances"][0]["instance_id"], "inst_test")


class BrokerLookupTest(unittest.TestCase):
    """The environment, then ~/.mad/mqtt.env, then localhost:1883."""

    def test_lookup_order(self):
        shared = {"MADNESS_MQTT_HOST": "broker.example", "MADNESS_MQTT_PORT": "4140"}
        self.assertEqual(bridge_mod.broker(environ={}, shared={}), ("localhost", 1883))
        self.assertEqual(bridge_mod.broker(environ={}, shared=shared), ("broker.example", 4140))
        self.assertEqual(
            bridge_mod.broker(environ={"MADNESS_MQTT_HOST": "env.example"}, shared=shared),
            ("env.example", 4140),
        )

    def test_reads_key_values(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "mqtt.env"
            path.write_text("# comment\nMADNESS_MQTT_HOST='b.example'\nMADNESS_MQTT_PORT=4140\n")
            self.assertEqual(
                bridge_mod.mad_mqtt_env(str(path)),
                {"MADNESS_MQTT_HOST": "b.example", "MADNESS_MQTT_PORT": "4140"},
            )
            self.assertEqual(bridge_mod.mad_mqtt_env(str(Path(tmp) / "missing")), {})


if __name__ == "__main__":
    unittest.main()

