"""An unsigned kit without play files (peanuts-docs/development/BUILD-KITS.md, "An unsigned kit without play files").

The generator's table check (gen_runtime_profile.py validate-tables) runs here on copies of a real profile's tables, one passing and ones the build
would stop on, and on the tables of every profile in the repository, which must pass. Unpacking a kit for the check and the form of the runtime data
run on the JVM (app/src/jvmtest/java/dev/peanuts/build/KitRuntimeJvmTest.java, skipped without a JDK). The source checks say that the kit
question checks the tables before the yes counts, with a time limit and a Cancel; that the packer makes the runtime data right after placing the kit
and only when its kit or form changed; that a pack keeps it with a record row the logs name; and that a stale form costs the code step, never the
shaders."""
import concurrent.futures
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_kits import STUBS

REPO = Path(__file__).resolve().parents[1]
GEN = REPO / 'engine/peanuts/profile/gen_runtime_profile.py'
BUILD = REPO / 'app/src/main/java/dev/peanuts/build'
UI = REPO / 'app/src/main/java/dev/peanuts/ui'
PACKER = REPO / 'app/src/ondevice/java/dev/peanuts/app/PackService.java'
JVM = REPO / 'app/src/jvmtest/java/dev/peanuts/build/KitRuntimeJvmTest.java'
GAME = '010003F003A34000'   # a tables-only profile (no patches.py) with a shader map and pairs
KEY = '0123456789abcdef'
NO_PAIRS = '0100217023F6C000'   # Well Dweller (not a release game): its profile lacks the shader_pairs.tsv the library build opens, so refusing it is right

# What KitCheck.java needs of Android besides test_kits.py's stand-ins: only its unpacking runs here, so the messages to the packer do nothing
ANDROID = {
    'android/content/ComponentName.java': 'package android.content; public class ComponentName {}',
    'android/content/Intent.java': 'package android.content; public class Intent { public Intent(Context c, Class<?> k) {} }',
    'android/content/ServiceConnection.java': '''package android.content;
public interface ServiceConnection {
    void onServiceConnected(ComponentName n, android.os.IBinder b);
    void onServiceDisconnected(ComponentName n);
    default void onBindingDied(ComponentName n) {}
    default void onNullBinding(ComponentName n) {}
}''',
    'android/os/Bundle.java': '''package android.os;
public class Bundle {
    public void putString(String k, String v) {}
    public String getString(String k, String d) { return d; }
}''',
    'android/os/Looper.java': 'package android.os; public class Looper { public static Looper getMainLooper() { return null; } }',
    'android/os/IBinder.java': 'package android.os; public interface IBinder {}',
    'android/os/RemoteException.java': 'package android.os; public class RemoteException extends Exception {}',
    'android/os/SystemClock.java': 'package android.os; public class SystemClock { public static long elapsedRealtime() { return 0; } }',
    'android/os/Handler.java': '''package android.os;
public class Handler {
    public interface Callback { boolean handleMessage(Message m); }
    public Handler(Looper l, Callback c) {}
}''',
    'android/os/Message.java': '''package android.os;
public class Message {
    public int what;
    public Messenger replyTo;
    public static Message obtain(Handler h, int what) { return new Message(); }
    public void setData(Bundle b) {}
    public Bundle getData() { return new Bundle(); }
}''',
    'android/os/Messenger.java': '''package android.os;
public class Messenger {
    public Messenger(Handler h) {}
    public Messenger(IBinder b) {}
    public void send(Message m) throws RemoteException {}
}''',
    'android/util/Log.java': 'package android.util; public class Log { public static int w(String t, String m) { return 0; } }',
    'dev/peanuts/app/PackService.java': 'package dev.peanuts.app; public class PackService {}',
}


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
        profile = REPO / 'games' / GAME
        shutil.copytree(profile, self.game)
        # An unpacked kit includes the tables kept separately in a checkout.
        sys.path.insert(0, str(REPO / 'games'))
        try:
            import game
            for name in ('shader_map.tsv', 'shader_pairs.tsv'):
                shutil.copyfile(game.table_path(profile, name), self.game / name)
        finally:
            sys.path.pop(0)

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

    def refused(self, why):
        r = self.check()
        self.assertNotEqual(r.returncode, 0, why)
        self.assertIn(why, r.stderr)
        self.assertNotIn('Traceback', r.stderr, 'a sentence for the player')

    def test_without_a_table_the_build_opens_it_is_refused(self):
        for name in ('shader_pairs.tsv', 'shader_map.tsv'):
            with self.subTest(name):
                (self.game / name).unlink()
                self.refused(f'{name} is required')

    def test_a_stage_that_is_not_the_packages_is_refused(self):
        stage = next(line.split('\t')[2] for line in src(self.game / 'shader_map.tsv').split('\n') if line and not line.startswith(('#', 'package\t')))
        self.edit_first_row('shader_map.tsv', 2, 'pixel' if stage == 'vertex' else 'vertex')
        self.refused('shader package and stage do not match')

    def test_another_source_group_is_refused_but_for_a_capture(self):
        # The phone compares the split's map with the kit's, group names included; shaders captured at run time are not in the split of the game files
        (self.game / 'shader_map.tsv').write_text(f'vs_wrong.bin\t0\tvertex\t{KEY}\t/a.bin#BNSH@0x0\n', encoding='utf-8')
        self.refused('shader_map.tsv:1: shader package does not match the source group')
        (self.game / 'shader_map.tsv').write_text(f'vs_wrong.bin\t0\tvertex\t{KEY}\t/glslc_capture/a.glslc#GLSLC@0x0\n', encoding='utf-8')
        r = self.check()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_a_map_row_without_a_shader_key_is_refused(self):
        self.edit_first_row('shader_map.tsv', 3, 'zz')
        self.refused('expected a 16-digit shader key')

    def test_a_map_the_phone_would_not_take_is_refused(self):
        p = self.game / 'shader_map.tsv'
        own = p.read_bytes()
        p.write_bytes(own.replace(b'\n', b'\r\n'))
        self.refused('shader_map.tsv has Windows line ends')
        p.write_bytes(b'package\tindex\tstage\tdm_ctl_sha16\tsource\n')
        self.refused('shader_map.tsv has no shaders')
        (self.game / 'gl_capture.tsv').write_bytes(b'')   # a game that draws with OpenGL has none
        r = self.check()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_a_guest_vulkan_game_needs_no_shader_tables(self):
        for name in ('shader_map.tsv', 'shader_pairs.tsv'):
            (self.game / name).unlink()
        tsv = self.game / 'game.tsv'
        own = src(tsv)
        for row in ('guest_vulkan\t' + '0' * 32, 'guest_spirv\t' + '0' * 32 + '\t0\t4\t' + '0' * 64):
            with self.subTest(row.split('\t')[0]):
                tsv.write_text(own + '\n' + row + '\n', encoding='utf-8')
                r = self.check()
                self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_shader_facts_the_translator_cannot_take_are_refused(self):
        p = self.game / 'shader_facts.tsv'
        for fact, why in (('{"local": [8, 8]}', "invalid shader fact 'local'"), ('{"shared": -1}', "invalid shader fact 'shared'"),
                          ('{"attr": {"32": "float4"}}', "invalid shader fact 'attr'"), ('{"unknown": 1}', "invalid shader fact 'unknown'"),
                          ('[]', 'expected a shader key and a JSON object'), ('{', 'shader_facts.tsv:1: ')):
            with self.subTest(fact):
                p.write_text(f'{KEY}\t{fact}\n', encoding='utf-8')
                self.refused(why)
        p.write_text(f'{KEY}\t{{"local": [8, 8, 1], "shared": 16, "attr": {{"31": "float4"}}}}\n', encoding='utf-8')
        self.assertEqual(self.check().returncode, 0)

    def test_an_optional_shader_that_is_not_a_key_is_refused(self):
        p = self.game / 'shader_optional.tsv'
        p.write_text(f'# comment\n{KEY}\twhy\nzz\twhy\n', encoding='utf-8')
        self.refused('shader_optional.tsv:3: expected a 16-digit shader key')
        p.write_text(f'# comment\n{KEY}\twhy\n', encoding='utf-8')
        self.assertEqual(self.check().returncode, 0)

    def test_every_profile_of_the_repository_passes(self):
        # An unsigned kit made from any of them (kits.py build --unsigned --only) must pass "Use this kit"
        games = sorted(p.parent for p in (REPO / 'games').glob('[0-9A-F]*/game.tsv'))
        self.assertGreater(len(games), 200)
        games = [g for g in games if g.name != NO_PAIRS or (g / 'shader_pairs.tsv').is_file()]

        def run(g):
            r = subprocess.run([sys.executable, str(GEN), 'validate-tables', str(g)], capture_output=True, text=True, cwd=REPO)
            return f'{g.name}: {r.stderr.strip()[-300:]}' if r.returncode else None
        with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
            self.assertEqual([e for e in pool.map(run, games) if e], [])


@unittest.skipUnless(shutil.which('javac') and shutil.which('java'), 'no JDK')
class KitRuntimeJvm(unittest.TestCase):
    def test_unpacking_and_the_form(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            stubs = {**STUBS, **ANDROID}
            # the app carries one game's profile.bin, whose form the host reads (KitRuntime.hostForm); the test sets its bytes
            stubs['dev/peanuts/app/BuildConfig.java'] = STUBS['dev/peanuts/app/BuildConfig.java'].replace('NX_PROFILES = ""', 'NX_PROFILES = "0100000011D90000\\tGame"')
            context = STUBS['android/content/Context.java']
            stubs['android/content/Context.java'] = context.replace('public File files;', '''public static byte[] host;
    public static final int BIND_AUTO_CREATE = 1;
    public boolean bindService(Intent i, ServiceConnection s, int f) { return false; }
    public void unbindService(ServiceConnection s) {}
    public File files;''').replace('throw new FileNotFoundException(path);', '''if (path.equals("profiles/0100000011D90000.profile.bin") && host != null) return new ByteArrayInputStream(host);
        throw new FileNotFoundException(path);''')
            for name, code in stubs.items():
                (d / 'src' / name).parent.mkdir(parents=True, exist_ok=True)
                (d / 'src' / name).write_text(code)
            files = [d / 'src' / n for n in stubs] + [BUILD / n for n in ('Kits.java', 'KitCheck.java', 'KitRuntime.java', 'ModKits.java', 'KitNotes.java', 'BuildListener.java',
                                                                         'BuildLogBundle.java', 'BuildLog.java', 'ProfilePairs.java')]
            files += [BUILD.parent / 'mods' / n for n in ('ModPort.java', 'PortInstall.java', 'ModStore.java', 'Bflan.java', 'Bflyt.java', 'Bntx.java', 'Msbt.java', 'Sarc.java')]
            c = subprocess.run(['javac', '-encoding', 'UTF-8', '-d', str(d / 'classes')] + [str(s) for s in files + [JVM]], capture_output=True, text=True)
            self.assertEqual(c.returncode, 0, c.stderr)
            r = subprocess.run(['java', '-cp', str(d / 'classes'), 'dev.peanuts.build.KitRuntimeJvmTest', str(d / 'work')], capture_output=True, text=True, timeout=120, cwd=d)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.strip(), 'ok')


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
        self.assertLess(place, packer.index('if (dev.peanuts.build.Kits.remote() && !kitRuntime(j, placed)) return;'))
        body = method(packer, 'private boolean kitRuntimeOf(Job j, String kit)')
        self.assertIn('if (dev.peanuts.build.KitRuntime.current(this, id) != null)', body, 'made once per kit and form')
        self.assertIn('new String[] {"profile", id, out.getPath()}', body)
        self.assertIn('j.fail(PrepareText.toolStopped(', body)

    def test_a_pause_is_no_failure(self):
        body = method(src(PACKER), 'private boolean kitRuntimeOf(Job j, String kit)')
        self.assertLess(body.index('if (!waitWhileAuto(j)) {'), body.index('engine.run('))
        self.assertIn('} while (code == PackEngine.INTERRUPTED);', body)
        self.assertLess(body.index('PackEngine.INTERRUPTED'), body.index('j.fail('))

    def test_a_kit_used_while_the_data_is_made_gets_its_own(self):
        packer = src(PACKER)
        self.assertLess(packer.index('placed = dev.peanuts.build.KitRuntime.kit(this, j.titleId());'),
                        packer.index('dev.peanuts.build.Kits.place(this, PackNative.repo(), j.titleId());'), 'read before its tables are placed')
        body = method(packer, 'private boolean kitRuntime(Job j, String placed)')
        self.assertIn('if (!kit.equals(placed)) dev.peanuts.build.Kits.place(this, PackNative.repo(), id);', body)
        self.assertIn('if (kit.equals(dev.peanuts.build.KitRuntime.kit(this, id))) return true;', body)

    def test_build_all_asks_again_after_another_kit(self):
        self.assertIn('packFits.clear();', method(src(UI / 'Library.java'), 'static void kitsChanged()'))

    def test_a_stop_while_the_kit_is_unpacked_counts(self):
        packer = src(PACKER)
        self.assertIn('int code = kitCheckStopped ? PackEngine.INTERRUPTED : engine.run(', method(packer, 'private void kitCheck(Message m)'))
        self.assertIn('if (kitChecking) { kitCheckStopped = true; engine.interrupt(); }', packer)

    def test_a_screen_that_went_away_dismisses_nothing(self):
        ask = method(src(UI / 'KitImportUi.java'), 'private static void ask(')
        self.assertLess(ask.index('a.isDestroyed()'), ask.index('checking.dismiss()'))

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
        self.assertIn('File made = uns && !got.containsKey(PROFILE) ? KitRuntime.current(c, titleId) : null;', keep)
        self.assertIn('KitRuntime.ROW + "\\t" + madeHere', keep)
        self.assertIn('+ runtimeNote(pack)', method(kits, 'public static String runNote('))
        self.assertIn('runtimeNote(pack)', method(kits, 'public static String shareLine('))
        self.assertIn('KitRuntime.needed(c, titleId)', method(kits, 'public static File fetch('))
        self.assertIn('KitRuntime.forget(c, id);', method(kits, 'public static int removeUnsigned('))

    def test_a_stale_form_costs_the_code_step_and_keeps_the_shaders(self):
        prepare = src(BUILD / 'Prepare.java')
        self.assertIn('boolean runtime = KitRuntime.stale(c, packDir) || KitRuntime.due(c, id, packDir);', prepare)
        self.assertIn('|| kitCode || runtime, sh = shaders != null || stale || needsShaderRepair(packDir, id) || kitShaders;', prepare)
        self.assertIn('&& !KitRuntime.stale(c, packDir)', method(prepare, 'private boolean current('))
        self.assertIn('&& !KitRuntime.due(c, id, packDir);', method(prepare, 'private boolean current('), 'another kit: never "Already built"')
        plays = method(src(BUILD / 'GenericProfile.java'), 'private static boolean plays(')
        self.assertIn('if (KitRuntime.stale(c, packDir)) throw new IOException(KitRuntime.STALE);', plays)

    def test_prepare_again_builds_the_data_of_another_kit(self):
        """Storage › Prepare again is upstream's: it checks the code and the shaders only, and said "nothing needs building" with another kit in place"""
        library = src(UI / 'Library.java')
        self.assertIn('if (!busy && !runtimeBehind(a, dump)) return false;', method(library, 'public static boolean queuePrepare('))
        behind = method(library, 'public static boolean runtimeBehind(')
        self.assertIn('KitRuntime.stale(a, pack)', behind)
        self.assertIn('KitRuntime.due(a, e.titleId, pack)', behind)


if __name__ == '__main__':
    unittest.main()
