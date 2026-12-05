# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Self-test, server and live-view checks (carried over from HorizonLens 1.2.0).

Run from the project root:  py -3.12 -m unittest discover -s tests -v
"""
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from gta6lens import selftest



class SelfTestTests(unittest.TestCase):
    def test_firewall_check_survives_no_output(self):
        with mock.patch.object(selftest.subprocess, "run", return_value=mock.Mock(stdout=None)):
            ok, detail = selftest._firewall()
        self.assertFalse(ok)
        self.assertIn("could not read", detail)

    def test_public_network_is_flagged(self):
        out = b"Wi-Fi|Public|Internet\r\nvEthernet|Public|NoTraffic\r\n"
        with mock.patch.object(selftest.subprocess, "run", return_value=mock.Mock(stdout=out)):
            ok, detail = selftest._network_profile()
        self.assertFalse(ok)
        self.assertIn("Set Wi-Fi to Private", detail)
        out = b"Wi-Fi|Private|Internet\r\n"
        with mock.patch.object(selftest.subprocess, "run", return_value=mock.Mock(stdout=out)):
            self.assertTrue(selftest._network_profile()[0])


class ServerTests(unittest.TestCase):
    def test_camera_module_state(self):
        from gta6lens import server
        srv = server.HorizonServer(None, ("127.0.0.1", 8989))
        self.assertEqual(srv.module_state(), "off")
        srv.link = object()
        self.assertEqual(srv.module_state(), "no response")
        import time
        srv._status = (time.monotonic(), {"camera_calls": 1})
        self.assertEqual(srv.module_state(), "ok")

    def test_restart_live_view_request(self):
        import asyncio
        from gta6lens import server
        srv = server.HorizonServer(None, ("127.0.0.1", 8989))
        calls = []
        srv.restart_hook = lambda: calls.append(1)

        class Req:
            async def json(self):
                return {"restart": True}
        r = asyncio.run(srv.handle_viewport(Req()))
        self.assertEqual(r.status, 200)
        self.assertEqual(calls, [1])

    def test_stream_restart_drops_the_capture(self):
        from gta6lens import streaming
        sc = streaming.StreamController()
        stopped = []
        sc._stop_capture = lambda: stopped.append(1)
        sc._running_size = (1920, 1080)
        sc.last_error = "old"
        sc.restart_live()
        self.assertEqual(stopped, [1])
        self.assertIsNone(sc._running_size)
        self.assertIsNone(sc.last_error)


class CertificateTests(unittest.TestCase):
    def test_falls_back_when_the_folder_cant_be_written(self):
        import tempfile
        from gta6lens import tls
        real = tls._ensure_cert_in
        tried = []

        def flaky(d):
            tried.append(d)
            if len(tried) == 1:
                raise PermissionError("blocked by security software")
            return real(d)
        with tempfile.TemporaryDirectory() as tmp,                 mock.patch.object(tls, "_ensure_cert_in", flaky),                 mock.patch.object(tls.tempfile if hasattr(tls, "tempfile") else __import__("tempfile"),
                                  "gettempdir", return_value=tmp):
            cert, key = tls.ensure_cert()
            self.assertTrue(cert.is_file() and key.is_file())
            self.assertEqual(len(tried), 2)
            self.assertEqual(tls.cert_dir(), Path(tmp) / "GTA6Lens-tls")
            self.assertTrue(tls.cert_fingerprint())
        tls._DIR = None

    def test_a_damaged_certificate_is_replaced(self):
        import tempfile
        from gta6lens import tls
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            (d / "cert.pem").write_text("garbage"); (d / "key.pem").write_text("garbage")
            with mock.patch.object(tls.config, "lan_ipv4s", return_value=["192.168.1.5"]):
                cert, key = tls._ensure_cert_in(d)
            self.assertIn("BEGIN CERTIFICATE", cert.read_text())


if __name__ == "__main__":
    unittest.main()
