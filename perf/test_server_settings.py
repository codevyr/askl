"""The server settings a run records, and `answers.py compare` refusing two
runs taken under different ones.  Stubs for docker; no server.

    cd perf && python3 -m unittest
"""

import contextlib
import io
import json
import shutil
import subprocess
import tempfile
import types
import unittest
from pathlib import Path

import answers
import askl_perf as ap

# What the askld container's environment might hold: the settings, and a
# token that must never leave docker.
CONTAINER_ENV = [
    "ASKL_SQL_CACHE_BYTES=0",
    "ASKL_QUERY_TIMEOUT=120",
    "ASKL_TOKEN=secret-token-value",
    "ASKL_DATABASE_URL=postgres://postgres:hunter2@db:5432/askl",
    "PATH=/usr/bin",
]
CONTAINER_ARGS = ["serve", "--database-url", "postgres://postgres:hunter2@db:5432/askl",
                  "--host", "0.0.0.0", "--port", "8080"]


class FakeDocker:
    """`docker compose ps -q askld` and `docker inspect --format F <id>`.
    The inspect stub plays the template: it hands out an environment
    variable only when the format names it, so a format that dumps the
    environment (`json .Config.Env`) is caught by the secret showing up."""

    def __init__(self, container="abc123", env=CONTAINER_ENV, args=CONTAINER_ARGS):
        self.container, self.env, self.args = container, env, args
        self.formats = []

    def compose(self, compose_dir, *args, stdin=None, timeout=0):
        assert args[:3] == ("ps", "-q", "askld"), args
        return (self.container + "\n").encode() if self.container else b""

    def run(self, cmd, **kwargs):
        assert cmd[:3] == ["docker", "inspect", "--format"], cmd
        fmt = cmd[3]
        self.formats.append(fmt)
        if ".Config.Env" in fmt and "json" in fmt:
            out = json.dumps(self.env)
        elif ".Config.Env" in fmt:
            out = "".join(e + "\n" for e in self.env if f'"{e.split("=", 1)[0]}"' in fmt)
        elif ".Args" in fmt:
            out = "".join(a.split("=", 1)[0] + "\n" for a in self.args if a.startswith("--"))
        else:
            out = ""
        return subprocess.CompletedProcess(cmd, 0, stdout=out.encode())


class ServerSettings(unittest.TestCase):
    def setUp(self):
        self.saved = (ap.compose, ap.subprocess.run)

    def tearDown(self):
        ap.compose, ap.subprocess.run = self.saved

    def settings(self, docker):
        ap.compose, ap.subprocess.run = docker.compose, docker.run
        return ap.server_settings(".")

    def test_every_named_setting_is_read_and_a_missing_one_is_unset(self):
        got = self.settings(FakeDocker())
        for name in ("ASKL_SQL_CACHE_BYTES", "ASKL_SQL_TRACE_LOG", "ASKL_QUERY_TIMEOUT"):
            self.assertIn(name, got)
        self.assertEqual(got["ASKL_SQL_CACHE_BYTES"], "0")
        self.assertEqual(got["ASKL_QUERY_TIMEOUT"], "120")
        self.assertEqual(got["ASKL_SQL_TRACE_LOG"], "unset")

    def test_nothing_but_the_named_settings_leaves_docker(self):
        docker = FakeDocker()
        got = self.settings(docker)
        text = json.dumps(got)
        self.assertNotIn("secret-token-value", text)
        self.assertNotIn("hunter2", text)
        self.assertNotIn("ASKL_TOKEN", text)
        self.assertEqual(set(got), set(ap.SETTINGS) | {"command_flags"})
        # The command line's flags are named, never their values.
        self.assertEqual(got["command_flags"], ["--database-url", "--host", "--port"])

    def test_no_container_to_ask_is_unknown(self):
        got = self.settings(FakeDocker(container=""))
        self.assertTrue(got)
        self.assertEqual(set(got.values()), {"unknown"})

    def test_the_server_identity_carries_the_settings(self):
        docker = FakeDocker()
        ap.compose, ap.subprocess.run = docker.compose, docker.run
        saved_http = ap.http
        ap.http = lambda server, method, path, body=None: (200, b"0.5.0", 0.0)
        try:
            got = ap.server_identity(types.SimpleNamespace(server="http://x", compose_dir="."))
        except Exception:  # noqa: BLE001 - image inspection is not stubbed
            got = None
        finally:
            ap.http = saved_http
        settings = (got or {}).get("settings")
        self.assertIsNotNone(settings, got)
        self.assertEqual(settings["ASKL_SQL_CACHE_BYTES"], "0")


PLAIN = {s: "unset" for s in ("ASKL_SQL_TRACE_LOG",)}
PLAIN.update({"ASKL_SQL_CACHE_BYTES": "0", "ASKL_QUERY_TIMEOUT": "120"})


def write_run(root: Path, label: str, settings) -> None:
    run_dir = root / label
    (run_dir / "answers").mkdir(parents=True)
    server = {"server": "http://x", "container_image_id": "sha256:" + label}
    if settings is not None:
        server["settings"] = settings
    answer = {"nodes": [], "edges": []}
    (run_dir / "answers" / "hot-00.json").write_text(json.dumps(answer))
    meta = {"label": label, "started": "2026-12-01T00:00:00Z", "server": server,
            "index": {"project_id": 1, "root_layer_hash": "aa"},
            "queries": [{"set": "hot", "n": 0, "name": "hot-00", "query": '"x"', "status": 200,
                         "times_s": [0.1, 0.1, 0.1], "warm_s": 0.1,
                         "hashes": [answers.answer_hash(answer)] * 3, "stable": True}]}
    (run_dir / "run.json").write_text(json.dumps(meta))


class CompareRefusesOtherSettings(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def compare(self, a, b, **flags):
        args = types.SimpleNamespace(runs_dir=str(self.tmp), a=a, b=b, verbose=False,
                                     ignore_settings=False, ignore_index=False,
                                     cold_threshold=5.0, **flags)
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = answers.cmd_compare(args)
        return code, out.getvalue() + err.getvalue()

    def test_same_settings_compare(self):
        write_run(self.tmp, "a", PLAIN)
        write_run(self.tmp, "b", dict(PLAIN))
        code, text = self.compare("a", "b")
        self.assertEqual(code, 0, text)
        self.assertIn("1 identical", text)

    def test_a_differing_setting_is_refused_and_named_with_both_values(self):
        write_run(self.tmp, "plain", PLAIN)
        write_run(self.tmp, "cached", dict(PLAIN, ASKL_SQL_CACHE_BYTES="268435456",
                                           ASKL_SQL_TRACE_LOG="1"))
        code, text = self.compare("plain", "cached")
        self.assertEqual(code, 2, text)
        self.assertIn("ASKL_SQL_CACHE_BYTES", text)
        self.assertIn("268435456", text)
        self.assertIn("ASKL_SQL_TRACE_LOG", text)
        self.assertNotIn("identical", text)

    def test_a_run_without_settings_is_refused(self):
        write_run(self.tmp, "old", None)
        write_run(self.tmp, "new", PLAIN)
        code, text = self.compare("old", "new")
        self.assertEqual(code, 2, text)
        self.assertIn("old", text)
        self.assertIn("does not record", text)

    def test_unknown_settings_are_refused(self):
        write_run(self.tmp, "remote-a", {k: "unknown" for k in PLAIN})
        write_run(self.tmp, "remote-b", {k: "unknown" for k in PLAIN})
        code, text = self.compare("remote-a", "remote-b")
        self.assertEqual(code, 2, text)
        self.assertIn("unknown", text)

    def test_the_flag_goes_on_and_still_says_what_differs(self):
        write_run(self.tmp, "plain", PLAIN)
        write_run(self.tmp, "cached", dict(PLAIN, ASKL_SQL_CACHE_BYTES="268435456"))
        args = types.SimpleNamespace(runs_dir=str(self.tmp), a="plain", b="cached",
                                     verbose=False, ignore_settings=True,
                                     ignore_index=False, cold_threshold=5.0)
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = answers.cmd_compare(args)
        self.assertEqual(code, 0, out.getvalue())
        self.assertIn("ASKL_SQL_CACHE_BYTES", out.getvalue())
        self.assertIn("1 identical", out.getvalue())


if __name__ == "__main__":
    unittest.main()
