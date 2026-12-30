# SPDX-License-Identifier: GPL-3.0-only
"""The switches set live (rt-config live_switches) against the C they were ported from (crates/rt-config/tests/old_c)."""

import os
import unittest

if __package__:
    from .native_tools import ROOT, host_hal_lib, run_native
else:
    from native_tools import ROOT, host_hal_lib, run_native


@unittest.skipIf(os.name == "nt", "each run has a process of its own (fork)")
class TestLiveSwitchesOldC(unittest.TestCase):
    def test_same_lines_and_values_as_the_old_c(self) -> None:
        # compare_live_switches.c by its full path: run_native looks in tests/native
        run_native(str(ROOT / "crates/rt-config/tests/old_c/compare_live_switches.c"), "-O2", host_hal_lib(), "-lpthread", "-ldl", "-lm")


if __name__ == "__main__":
    unittest.main()
