"""An unsigned kit without play files (peanuts/docs/BUILD-KITS.md, "An unsigned kit without play files").

The generator's table check (gen_runtime_profile.py validate-tables) runs here on copies of a real profile's tables, one passing and ones the build would
stop on. The source checks say that the kit question checks the tables before the yes counts, with a time limit and a Cancel; that the packer makes the
runtime data right after placing the kit and only when its kit or form changed; that a pack keeps it with a record row the logs name; and that a stale form
costs the code step, never the shaders."""
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
GEN = REPO / 'dm/peanuts/profile/gen_runtime_profile.py'
BUILD = REPO / 'android/app/src/main/java/dev/peanuts/build'
UI = REPO / 'android/app/src/main/java/dev/peanuts/ui'
PACKER = REPO / 'android/app/src/ondevice/java/dev/nxnative/android/PackService.java'
GAME = '010003F003A34000'   # a tables-only profile (no patches.py) with a shader map and pairs


def src(p):
    return Path(p).read_text(encoding='utf-8')


def method(text, head):
    i = text.index(head)
    depth = 0
    for j in range(text.index('{', i), len(text)):
        depth += {'{': 1, '}': -1}.get(text[j], 0)
        if depth == 0:
            return text[i:j + 1]
    raise ValueError(head)


class ValidateTables(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.game = self.tmp / GAME
        shutil.copytree(REPO / 'dm/games' / GAME, self.game)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def check(self):
        return subprocess.run([sys.executable, str(GEN), 'validate-tables', str(self.game)], capture_output=True, text=True, cwd=REPO)

    def edit_first_row(self, name, column, value):
        p = self.game / name
        lines = p.read_text(encoding='utf-8').split('\n')
        for i, line in enumerate(lines):
            if line and not line.startswith(('#', 'package\t')):
                cols = line.split('\t')
                cols[column] = value
                lines[i] = '\t'.join(cols)
                break
        p.write_text('\n'.join(lines), encoding='utf-8')

    def test_the_profile_as_it_is_passes(self):
        r = self.check()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_a_shader_map_out_of_order_is_refused_with_its_line(self):
        self.edit_first_row('shader_map.tsv', 1, '7')
        r = self.check()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn('shader_map.tsv:', r.stderr)
        self.assertIn('expected record index 0', r.stderr)

    def test_a_pair_that_is_not_two_keys_is_refused(self):
        p = self.game / 'shader_pairs.tsv'
        p.write_text(p.read_text(encoding='utf-8') + 'zz\n', encoding='utf-8')
        r = self.check()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn('shader_pairs.tsv:', r.stderr)

    def test_without_shader_pairs_it_is_refused(self):
        (self.game / 'shader_pairs.tsv').unlink()
        r = self.check()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn('shader_pairs.tsv is required', r.stderr)


class Wiring(unittest.TestCase):
    def test_the_question_checks_the_tables_before_the_yes(self):
        ask = method(src(UI / 'KitImportUi.java'), 'private static void ask(')
        self.assertLess(ask.index('KitCheck.run(app, u.sha256, u.titleId, cancel)'), ask.index('Kits.acceptUnsigned(app, u.sha256)'))
        self.assertIn('if (err != null) Kits.declineUnsigned(app, u.sha256);', ask, 'a refused or stopped check leaves nothing behind')
        self.assertIn('.setNegativeButton("Cancel", (x, y) -> cancel.cancel()).setOnCancelListener(x -> cancel.cancel())', ask, 'Cancel and B stop the check')

    def test_the_check_has_a_time_limit_on_both_sides(self):
        check = src(BUILD / 'KitCheck.java')
        run = method(check, 'public static String run(')
        self.assertIn('if (left <= 0) { stop(packer.get()); return TIMED_OUT; }', run)
        self.assertIn('if (cancel != null && cancel.asked) { stop(packer.get()); return CANCELLED; }', run)
        self.assertNotIn('result.get()', run, 'never a wait without a limit')
        packer = src(PACKER)
        self.assertIn('case dev.peanuts.build.KitCheck.MSG_STOP:', packer)
        body = method(packer, 'private void kitCheck(Message m)')
        self.assertIn('KitCheck.TIMEOUT_MS + 10_000', body, 'the packer stops a check its launcher no longer waits for')
        self.assertIn('if (worker != null || shortTool != null) { dev.peanuts.build.KitCheck.done(to, dev.peanuts.build.KitCheck.BUSY); return; }', body)
        self.assertIn('"validate-tables"', body)

    def test_only_a_kit_waiting_for_the_question_is_read(self):
        kit_file = method(src(BUILD / 'KitCheck.java'), 'public static File kitFile(')
        self.assertIn('Kits.dir(c).getCanonicalFile().equals(f.getParentFile())', kit_file)
        self.assertIn('Kits.PENDING + "[0-9a-f]{64}\\\\.zip"', kit_file)

    def test_the_packer_makes_the_runtime_data_after_placing_the_kit(self):
        packer = src(PACKER)
        place = packer.index('dev.peanuts.build.Kits.place(this, PackNative.repo(), j.titleId());')
        self.assertLess(place, packer.index('if (dev.peanuts.build.Kits.remote() && !kitRuntime(j)) return;'))
        body = method(packer, 'private boolean kitRuntime(Job j)')
        self.assertIn('if (dev.peanuts.build.KitRuntime.current(this, id) != null)', body, 'made once per kit and form')
        self.assertIn('new String[] {"profile", id, out.getPath()}', body)
        self.assertIn('j.fail(PrepareText.toolStopped(', body)

    def test_made_once_per_kit_and_form_not_per_app_install(self):
        runtime = src(BUILD / 'KitRuntime.java')
        current = method(runtime, 'public static File current(')
        self.assertIn('sha256(Kits.unsigned(c, titleId)).equals(rows.get("kit"))', current)
        self.assertIn('hostForm(c, f)', current)
        self.assertNotIn('lastUpdateTime', runtime)
        self.assertNotIn('lastUpdateTime', method(src(BUILD / 'GenericProfile.java'), 'private static File[] kitPlay('))

    def test_the_pack_keeps_it_and_the_logs_name_it(self):
        kits = src(BUILD / 'Kits.java')
        keep = method(kits, 'public static void keep(')
        self.assertIn('File made = KitRuntime.current(c, titleId);', keep)
        self.assertIn('KitRuntime.ROW + "\\t" + madeHere', keep)
        self.assertIn('+ runtimeNote(pack)', method(kits, 'public static String runNote('))
        self.assertIn('runtimeNote(pack)', method(kits, 'public static String shareLine('))
        self.assertIn('KitRuntime.needed(c, titleId)', method(kits, 'public static File fetch('))
        self.assertIn('KitRuntime.forget(c, id);', method(kits, 'public static int removeUnsigned('))

    def test_a_stale_form_costs_the_code_step_and_keeps_the_shaders(self):
        prepare = src(BUILD / 'Prepare.java')
        self.assertIn('boolean runtime = KitRuntime.stale(c, packDir);', prepare)
        self.assertIn('|| kitCode || runtime, sh = shaders != null || stale || needsShaderRepair(packDir, id) || kitShaders;', prepare)
        self.assertIn('&& !KitRuntime.stale(c, packDir);', method(prepare, 'private boolean current('))
        plays = method(src(BUILD / 'GenericProfile.java'), 'private static boolean plays(')
        self.assertIn('if (KitRuntime.stale(c, packDir)) throw new IOException(KitRuntime.STALE);', plays)


if __name__ == '__main__':
    unittest.main()
