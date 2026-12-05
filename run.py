# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Launch the GTA6Lens desktop app.

    py -3.12 run.py               # the app
    py -3.12 run.py --self-test   # check this PC, write GTA6Lens-selftest.txt
"""
import sys

if __name__ == "__main__":
    if "--self-test" in sys.argv:
        from gta6lens.selftest import main
        main()
    else:
        from gta6lens.desktop import run
        run()
