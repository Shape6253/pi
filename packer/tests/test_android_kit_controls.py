# SPDX-License-Identifier: GPL-3.0-only
"""Declarative kit controls pure-Java model (KitControlsModel) on the JVM."""
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SRC = REPO / 'app/src/main/java/dev/peanuts/controls/KitControlsModel.java'
TEST = REPO / 'app/src/jvmtest/java/dev/peanuts/controls/KitControlsJvmTest.java'
RENDERER = REPO / 'app/src/main/java/dev/peanuts/controls/KitControlsRenderer.java'
GAME_SETTINGS = REPO / 'app/src/main/java/dev/peanuts/app/GameSettings.java'
SIDE_PANEL = REPO / 'app/src/main/java/dev/peanuts/app/SidePanel.java'


@unittest.skipUnless(shutil.which('javac') and shutil.which('java'), 'no JDK')
class KitControlsJvm(unittest.TestCase):
    def test_model(self):
        with tempfile.TemporaryDirectory() as d:
            classes = Path(d) / 'classes'
            r = subprocess.run(
                ['javac', '-Xlint:all,-try', '-Werror', '-d', str(classes), str(SRC), str(TEST)],
                capture_output=True,
                text=True,
                encoding='utf-8',
            )
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            r = subprocess.run(
                ['java', '-cp', str(classes), 'dev.peanuts.controls.KitControlsJvmTest'],
                capture_output=True,
                text=True,
                encoding='utf-8',
            )
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertTrue(r.stdout.startswith('ok '), r.stdout)

    def test_renderer_wiring_and_hygiene(self):
        renderer = RENDERER.read_text(encoding='utf-8')
        gs = GAME_SETTINGS.read_text(encoding='utf-8')
        sp = SIDE_PANEL.read_text(encoding='utf-8')
        for name, text in [('KitControlsRenderer.java', renderer), ('GameSettings.java', gs), ('SidePanel.java', sp)]:
            self.assertNotIn('\r', text, f'CRLF in {name}')
            self.assertNotIn('Class.forName', text, f'reflection in {name}')
            self.assertNotIn('core' + '-v2', text, f'forbidden branch name in {name}')
        # Shared renderer covers all control kinds, preset Custom, env lock, and reset.
        for token in ('Kind.TOGGLE', 'Kind.SLIDER', 'Kind.CHOICE', 'Kind.PRESET',
                      'PRESET_CUSTOM', 'ENV_LOCKED_REASON', 'RESET_ACTION_LABEL',
                      'Pop.choose', 'liveFpsLine', 'resetFocused', 'trustLabel',
                      'ROW_ID_BASE = 0x650000', 'syncAll', 'LiveState', 'controlValueLabel',
                      'setOnDismissListener', 'LinkedHashSet', 'visible.isEmpty()'):
            self.assertIn(token, renderer)
        self.assertNotIn('0x550000', renderer)
        self.assertNotIn('1_000_000.0', renderer)
        # GameSettings mounts only when controls exist and keeps trust badge + reset.
        self.assertIn('KitControlsRenderer.hasControls(id)', gs)
        self.assertIn('KitControlsRenderer.mountGameSettings', gs)
        # SidePanel wires mountInGame after gameOptions, persists liveState, refreshes at 2 Hz, and resets on X.
        self.assertIn('KitControlsRenderer.mountInGame', sp)
        self.assertIn('kitLive', sp)
        self.assertIn('kitHandle.refresh(', sp)
        self.assertIn('kitHandle.resetFocused(', sp)


if __name__ == '__main__':
    unittest.main()
