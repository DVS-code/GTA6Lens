# SPDX-License-Identifier: GPL-3.0-or-later
import subprocess
import sys
import time
import unittest

from gta6lens import procjob


@unittest.skipUnless(sys.platform == "win32", "Windows only")
class FullSpeedTests(unittest.TestCase):
    def test_this_app_gets_exact_timers(self):
        self.assertTrue(procjob.full_speed())
        waits = []
        for _ in range(40):
            t = time.perf_counter()
            time.sleep(0.003)
            waits.append(time.perf_counter() - t)
        self.assertLess(sorted(waits)[len(waits) // 2], 0.009)       # not the 15.6 ms steps

    def test_a_child_too(self):
        child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(20)"], creationflags=0x08000000)
        try:
            self.assertTrue(procjob.full_speed(child))
        finally:
            child.kill()
            child.wait()


if __name__ == "__main__":
    unittest.main()
