"""A deployment is a parameter: the docker context and the compose files
every docker and compose call of `askl_perf.py` goes through, and the
client's HTTP timeout that follows the server's.  Stubs for docker; no
server, no remote host.

    cd perf && python3 -m unittest
"""

import argparse
import os
import subprocess
import types
import unittest
from unittest import mock

import askl_perf as ap


class Runner:
    """`subprocess.run` as docker would answer it: `compose ps -q askld`, the
    three `inspect` templates, `image inspect`, and `compose exec -T db
    psql`.  Every command line is kept."""

    def __init__(self):
        self.calls = []

    def __call__(self, cmd, **kwargs):
        self.calls.append(list(cmd))
        rest = self.after_context(cmd)
        if rest[0] == "compose":
            sub = self.after_files(rest)
            if sub[:3] == ["ps", "-q", "askld"]:
                out = "cid1\n"
            elif sub[:4] == ["exec", "-T", "db", "psql"]:
                out = "449|dc80\n"
            else:
                raise AssertionError(cmd)
        elif rest[:2] == ["image", "inspect"]:
            out = '["askld:p3"]'
        elif rest[0] == "inspect":
            fmt = rest[2]
            if ".Config.Env" in fmt:
                out = "ASKL_QUERY_TIMEOUT=30\n" if '"ASKL_QUERY_TIMEOUT"' in fmt else ""
            elif ".Args" in fmt:
                out = "--host\n"
            else:
                out = "sha256:img\taskld:p3\t2026-12-01T10:00:00.123456789Z"
        else:
            raise AssertionError(cmd)
        return subprocess.CompletedProcess(cmd, 0, stdout=out.encode(), stderr=b"")

    @staticmethod
    def after_context(cmd):
        assert cmd[0] == "docker", cmd
        return cmd[3:] if cmd[1] == "--context" else cmd[1:]

    @staticmethod
    def after_files(rest):
        i = 1
        while rest[i] == "-f":
            i += 2
        return rest[i:]


class Deployment(unittest.TestCase):
    def setUp(self):
        self.saved = (ap.subprocess.run, ap.deployment(), ap.HTTP_TIMEOUT_S)
        self.runner = Runner()
        ap.subprocess.run = self.runner

    def tearDown(self):
        ap.subprocess.run = self.saved[0]
        ap.set_deployment(**self.saved[1])
        ap.HTTP_TIMEOUT_S = self.saved[2]

    def test_the_default_is_the_local_daemon_and_the_dev_pair(self):
        ap.set_deployment(None, list(ap.DEFAULT_COMPOSE_FILES))
        ap.compose(".", "ps", "-q", "askld")
        self.assertEqual(self.runner.calls[-1],
                         ["docker", "compose", "-f", "compose.yaml", "-f", "compose.dev.yaml",
                          "ps", "-q", "askld"])

    def test_compose_goes_through_the_context_with_its_files(self):
        ap.set_deployment("codevyr", ["compose.yaml"])
        ap.compose(".", "ps", "-q", "askld")
        self.assertEqual(self.runner.calls[-1],
                         ["docker", "--context", "codevyr", "compose", "-f", "compose.yaml",
                          "ps", "-q", "askld"])

    def test_every_docker_call_of_a_record_goes_through_the_context(self):
        ap.set_deployment("codevyr", ["compose.yaml"])
        args = types.SimpleNamespace(server="https://example.invalid", compose_dir=".",
                                     project="linux")
        with mock.patch.object(ap, "http", lambda *a, **k: (200, b"0.5.0", 0.0)):
            ident = ap.server_identity(args)
        projects = [{"project_name": "linux", "id": 7}]
        with mock.patch.object(ap, "get_json",
                               lambda s, p: projects if p.endswith("projects") else {}):
            index = ap.index_identity(args)
        self.assertTrue(self.runner.calls)
        for cmd in self.runner.calls:
            self.assertEqual(cmd[:3], ["docker", "--context", "codevyr"], cmd)
            if cmd[3] == "compose":
                self.assertEqual(cmd[4:6], ["-f", "compose.yaml"], cmd)
                self.assertNotIn("compose.dev.yaml", cmd)
        self.assertEqual(ident["settings"]["ASKL_QUERY_TIMEOUT"], "30")
        self.assertEqual(ident["container_started"], "2026-12-01T10:00:00.123456789Z")
        self.assertEqual(ident["image_tags"], ["askld:p3"])
        self.assertEqual(ident["deployment"],
                         {"docker_context": "codevyr", "compose_files": ["compose.yaml"],
                          "compose_dir": "."})
        self.assertEqual(index["root_layer_hash"], "dc80")
        # The container is asked for once, not once per reader.
        ps = [c for c in self.runner.calls if "ps" in c]
        self.assertEqual(len(ps), 1, ps)

    def test_a_context_or_file_that_could_be_an_option_is_refused(self):
        for bad in ("-H", "--host=tcp://x", "a b", ""):
            with self.assertRaises(ValueError, msg=bad):
                ap.set_deployment(bad, ["compose.yaml"])
        for bad in (["-p"], ["--file=x"], []):
            with self.assertRaises(ValueError, msg=bad):
                ap.set_deployment(None, bad)

    def test_the_flags_and_the_environment(self):
        with mock.patch.dict(os.environ, {"ASKL_PERF_DOCKER_CONTEXT": "codevyr",
                                          "ASKL_PERF_COMPOSE_FILES": "compose.yaml"}):
            parser = argparse.ArgumentParser()
            ap.add_common_args(parser)
            args = parser.parse_args([])
        self.assertEqual(args.docker_context, "codevyr")
        self.assertEqual(args.compose_files, "compose.yaml")
        with mock.patch.dict(os.environ, {}, clear=True):
            parser = argparse.ArgumentParser()
            ap.add_common_args(parser)
            args = parser.parse_args(["--docker-context", "default",
                                      "--compose-files", "compose.yaml,compose.dev.yaml"])
            ap.use_common_args(args)
            self.assertEqual(ap.deployment(), {"docker_context": "default",
                                               "compose_files": ["compose.yaml",
                                                                 "compose.dev.yaml"]})
            args = parser.parse_args([])
            ap.use_common_args(args)
            self.assertEqual(ap.deployment()["docker_context"], None)


class ClientTimeout(unittest.TestCase):
    def test_follows_the_servers_timeout(self):
        self.assertEqual(ap.query_timeout_s({"ASKL_QUERY_TIMEOUT": "30",
                                             "command_flags": []}), 30)
        self.assertGreater(ap.client_timeout_s({"ASKL_QUERY_TIMEOUT": "30",
                                                "command_flags": []}), 30)
        self.assertLess(ap.client_timeout_s({"ASKL_QUERY_TIMEOUT": "30",
                                             "command_flags": []}), ap.DEFAULT_HTTP_TIMEOUT_S)

    def test_unset_is_the_servers_default_unless_a_flag_overrides(self):
        self.assertEqual(ap.query_timeout_s({"ASKL_QUERY_TIMEOUT": "unset",
                                             "command_flags": ["--host"]}),
                         ap.SERVER_DEFAULT_QUERY_TIMEOUT_S)
        self.assertIsNone(ap.query_timeout_s({"ASKL_QUERY_TIMEOUT": "unset",
                                              "command_flags": ["--query-timeout"]}))

    def test_unknown_keeps_the_constant(self):
        self.assertIsNone(ap.query_timeout_s({"ASKL_QUERY_TIMEOUT": "unknown",
                                              "command_flags": "unknown"}))
        self.assertIsNone(ap.query_timeout_s(None))
        self.assertEqual(ap.client_timeout_s({"ASKL_QUERY_TIMEOUT": "unknown"}),
                         ap.DEFAULT_HTTP_TIMEOUT_S)

    def test_http_uses_the_timeout_set(self):
        saved = ap.HTTP_TIMEOUT_S
        seen = {}

        class Resp:
            status, headers = 200, {}

            def read(self):
                return b"{}"

            def __enter__(self):
                return self

            def __exit__(self, *a):
                return False

        def urlopen(req, timeout):
            seen["timeout"] = timeout
            return Resp()

        try:
            ap.set_http_timeout(42)
            with mock.patch.object(ap.urllib.request, "urlopen", urlopen):
                ap.post_query("http://x", "q")
        finally:
            ap.HTTP_TIMEOUT_S = saved
        self.assertEqual(seen["timeout"], 42)


if __name__ == "__main__":
    unittest.main()
