# SPDX-License-Identifier: GPL-3.0-only
"""The frame capture (rt-vk-backend diag/capture and texture/whole.rs) against the C it was (crates/rt-vk-backend/tests/old_c)."""

import filecmp
import re
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

if __package__:
    from .native_tools import HOST_CC, ROOT, c_host_lib, host_hal_lib
else:
    from native_tools import HOST_CC, ROOT, c_host_lib, host_hal_lib

OLD_C = ROOT / "crates/rt-vk-backend/tests/old_c"
DESKTOP = ROOT / "crates/desktop-host"
CONFIGURATIONS = 100
INCLUDES = [
    DESKTOP / "include",
    *([DESKTOP / "include-macos"] if sys.platform == "darwin" else []),
    *(ROOT / p for p in (
        "third_party/vulkan-headers/include", "engine/include", "engine/gfx/vk_android", "engine/gfx/nvn",
        "engine/gfx/nvn/include", "engine/host", "engine/host/tests/memory_profile")),
]


class TestCaptureOldC(unittest.TestCase):
    def test_same_files_and_lines_as_the_old_c(self) -> None:
        # the old C brings the hooks that the library has with the feature
        libs = {"old": host_hal_lib(), "new": c_host_lib("rt-host", "rt-vk-backend/c-host")}

        def leave(tmp: Path, side: str) -> Path:
            exe, out = tmp / f"{side}.exe", tmp / side
            out.mkdir()
            # the headers are the phone's, by way of desktop-host's; without contraction the pictures' colours round alike
            subprocess.run([
                HOST_CC, "-std=gnu11", "-O1", "-funsigned-char", "-ffp-contract=off", "-D__ANDROID__=1", "-D_GNU_SOURCE",
                "-DPN_HAS_RT_CONFIG=1", '-DDM_GAME_ID="x"', *(["-DOLD"] if side == "old" else []), "-include", "stdbool.h",
                "-include", DESKTOP / "include/desktop_compat.h", *(a for i in INCLUDES for a in ("-I", i)),
                OLD_C / "compare_capture.c", libs[side], "-lpthread", "-ldl", "-lm", "-o", exe,
            ], check=True)
            subprocess.run([exe, str(CONFIGURATIONS)], cwd=out, check=True)
            return out

        with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor() as pool:
            old, new = pool.map(lambda c: leave(Path(tmp), c), libs)
            files = [sorted(p.relative_to(side) for p in side.rglob("*") if p.is_file()) for side in (old, new)]
            self.assertEqual(*files)
            self.assertGreater(sum(p.name == "cap" for p in files[0]), CONFIGURATIONS / 2)
            for p in files[0]:
                if p.name == "log":
                    # a copy the GPU did not finish: the old line named the submission's VkResult and the wait of 30 s
                    said = [re.sub(r"(capture / replay copy: ).*", r"\1", (side / p).read_text()) for side in (old, new)]
                    self.assertEqual(*said, p)
            rest = [p for p in files[0] if p.name != "log"]
            same, _, _ = filecmp.cmpfiles(old, new, rest, shallow=False)
            self.assertEqual(sorted(same), rest)


if __name__ == "__main__":
    unittest.main()
