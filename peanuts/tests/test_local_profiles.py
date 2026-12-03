"""Test Android's profile ZIP activation and its shader digest against the packer."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
import warnings
import zipfile


ROOT = Path(__file__).resolve().parents[2]
JAVA = ROOT / 'android/app/src/main/java'
TITLE = '0100FACADE000000'
BUILTIN = '0100FACADE010000'
CONSOLE = '0100FACADE020000'
OTHER = '0100FACADE030000'
BUILD = '0123456789abcdef0123456789abcdef'
GAME = f"""# Synthetic profile
title_id\t{TITLE}
program_id\t{TITLE}
name\tFixture Handheld
modules\tmain\u00a0sdk
build\tv65536\t1.0.1\tmain={BUILD}\tsdk={BUILD}
package\tv65536
shader_versions\tv65536
romfs_marker\tdata/file
mem_reserve\t0x100000000
mem_alias\t0x10000000
mem_stack\t0x10000000
app_pool\t0x80000000
shader_groups\t/data/=data
shader_note\tSynthetic shader keys.
op_mode\thandheld
core_preempt\tlock
shader_key_skip\t 0x770+0x20
"""
MAP = (
    'package\tindex\tstage\tdm_ctl_sha16\tsource\n'
    'vs_data.bin\t0\tvertex\tffffffffffffffff\t/data/file#BNSH@0x0\n'
    'ps_data.bin\t0\tpixel\t0000000000000001\t/data/file#BNSH@0x0\n'
)
PROFILE = {
    'game.tsv': GAME, 'shader_map.tsv': MAP.replace('\n', '\r\n'), 'shader_facts.tsv': '', 'shader_pairs.tsv': 'ffffffffffffffff\t0000000000000001\r\n',
    'shader_seen.tsv': 'ffffffffffffffff\tvertex\n',
    'readiness.tsv': 'status\tbring-up\nrequired\tram_gib\t8\tMemory: test\n',
}


@unittest.skipUnless(shutil.which('javac') and shutil.which('java'), 'JDK required')
class LocalProfilesTest(unittest.TestCase):
    def test_zip_profile(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            profiles = work / 'python-profiles'
            console_game = (GAME.replace(TITLE, CONSOLE).replace('Fixture Handheld', 'Fixture Console')
                            .replace('v65536', 'v131072').replace('1.0.1', '1.0.2').replace('op_mode\thandheld\n', ''))
            extra_record = 'vs_data.bin\t{}\tvertex\t2222222222222222\t/data/other\n'
            console_profile = dict(PROFILE, **{'game.tsv': console_game,
                                              'shader_map.tsv': MAP + extra_record.format(1),
                                              'shader_map.tsv.conflicts.tsv': '# Synthetic conflict table\n'})
            for title, files in ((TITLE, PROFILE), (CONSOLE, console_profile)):
                src = profiles / title
                src.mkdir(parents=True)
                for name, content in files.items():
                    (src / name).write_bytes(content.encode())
            env = dict(os.environ, DM_GAMES_DIR=str(profiles), DM_GAME=TITLE, PYTHONDONTWRITEBYTECODE='1')
            digest = subprocess.check_output([sys.executable, ROOT / 'dm/gfx/tools/dmsh_chain.py', '--inputs'],
                                             env=env, text=True).strip()
            subprocess.run([sys.executable, ROOT / 'dm/peanuts/profile/gen_runtime_profile.py', 'profile', TITLE, work / 'profile.bin'],
                           env=env, check=True)
            runtime = work / 'runtime'
            runtime.mkdir()
            subprocess.run([sys.executable, ROOT / 'dm/peanuts/profile/gen_runtime_profile.py', 'installed', profiles / TITLE, runtime],
                           env=env, check=True)
            self.assertEqual((runtime / 'profile.bin').read_bytes(), (work / 'profile.bin').read_bytes())
            self.assertEqual((runtime / 'pairs').read_bytes(), bytes.fromhex('ffffffffffffffff0000000000000001'))
            console_digest = subprocess.check_output([sys.executable, ROOT / 'dm/gfx/tools/dmsh_chain.py', '--inputs'],
                                                     env=dict(env, DM_GAME=CONSOLE), text=True).strip()
            self.zip_file(work / 'console.zip', console_profile, title=CONSOLE)

            self.zip_file(work / 'valid.zip', PROFILE)
            self.zip_file(work / 'other.zip', PROFILE, title=OTHER)
            no_nvn = dict(PROFILE, **{'shader_map.tsv': '', 'game.tsv': GAME.replace('Synthetic shader keys.', 'No NVN shaders.')})
            no_nvn.pop('shader_seen.tsv')
            no_nvn['shader_pairs.tsv'] = ''
            groups_row = 'shader_groups\t/data/=data\n'
            self.zip_file(work / 'valid-no-nvn.zip', dict(no_nvn, **{'game.tsv': no_nvn['game.tsv'].replace(groups_row, '')}))
            variants = {
                'wrong-id': (dict(PROFILE, **{'game.tsv': GAME.replace(TITLE, OTHER, 1)}), 'title ID'),
                'wrong-program': (dict(PROFILE, **{'game.tsv': GAME.replace('program_id\t' + TITLE, 'program_id\t' + OTHER)}), 'program ID'),
                'bad-build': (dict(PROFILE, **{'game.tsv': GAME.replace('main=' + BUILD, 'main=broken')}), 'build'),
                'undeclared-build-module': (dict(PROFILE, **{'game.tsv': GAME.replace(f'sdk={BUILD}\n', f'sdk={BUILD}\tsubsdk0={BUILD}\n')}), 'build'),
                'duplicate-build': (dict(PROFILE, **{'game.tsv': GAME + next(row for row in GAME.splitlines() if row.startswith('build\t')) + '\n'}), 'build'),
                'unknown-package': (dict(PROFILE, **{'game.tsv': GAME.replace('package\tv65536', 'package\tv0')}), 'package'),
                'unicode-line': (dict(PROFILE, **{'game.tsv': GAME + '# a comment\u2028another line\n'}), 'game.tsv'),
                'bad-memory': (dict(PROFILE, **{'game.tsv': GAME.replace('0x100000000', '-1')}), 'mem_reserve'),
                'unknown-stage': (dict(PROFILE, **{'shader_map.tsv': MAP.replace('vertex', 'vertx')}), 'shader_map.tsv'),
                'wrong-stage': (dict(PROFILE, **{'shader_map.tsv': MAP.replace('vs_data.bin', 'ps_data.bin')}), 'shader_map.tsv'),
                'wrong-group': (dict(PROFILE, **{'shader_map.tsv': MAP.replace('vs_data.bin', 'vs_other.bin')}), 'shader package does not match the source group'),
                'overlong-selected-key': (dict(PROFILE, **{'shader_seen.tsv': 'ffffffffffffffff0\tvertex\n'}), 'shader_seen.tsv'),
                'bad-map': (dict(PROFILE, **{'shader_map.tsv': MAP.replace('ffffffffffffffff', 'unknown')}), 'shader_map.tsv'),
                'first-record-one': (dict(PROFILE, **{'shader_map.tsv': MAP.replace('vs_data.bin\t0\t', 'vs_data.bin\t1\t')}), 'expected record index 0'),
                'leading-zero': (dict(PROFILE, **{'shader_map.tsv': MAP.replace('vs_data.bin\t0\t', 'vs_data.bin\t00\t')}), 'expected record index 0'),
                'duplicate-record': (dict(PROFILE, **{'shader_map.tsv': MAP + extra_record.format(0)}), 'expected record index 1'),
                'record-gap': (dict(PROFILE, **{'shader_map.tsv': MAP + extra_record.format(2)}), 'expected record index 1'),
                'duplicate-key': (dict(PROFILE, **{'shader_map.tsv': MAP + 'vs_other.bin\t0\tvertex\tffffffffffffffff\t/data/other\n'}), 'Duplicate shader key'),
                'extra-column': (dict(PROFILE, **{'shader_map.tsv': MAP.replace('BNSH@0x0\n', 'BNSH@0x0\textra\n', 1)}), 'shader_map.tsv'),
                'empty-map': (dict(no_nvn, **{'game.tsv': GAME}), 'No shader keys'),
                'missing-map': ({k: v for k, v in PROFILE.items() if k != 'shader_map.tsv'}, 'game.tsv and shader_map.tsv'),
                'missing-facts': ({k: v for k, v in PROFILE.items() if k != 'shader_facts.tsv'}, 'shader_facts.tsv and shader_pairs.tsv'),
                'bad-facts': (dict(PROFILE, **{'shader_facts.tsv': 'ffffffffffffffff\t{broken JSON}\n'}), 'shader_facts.tsv'),
                'bad-mesh-fact': (dict(PROFILE, **{'shader_facts.tsv': 'ffffffffffffffff\t{"mesh":1}\n'}), 'invalid shader fact'),
                'bad-attribute-fact': (dict(PROFILE, **{'shader_facts.tsv': 'ffffffffffffffff\t{"attr":{"32":"float"}}\n'}), 'invalid shader fact'),
                'bad-local-size': (dict(PROFILE, **{'shader_facts.tsv': 'ffffffffffffffff\t{"local":[65536,1,1]}\n'}), 'invalid shader fact'),
                'bad-manual-facts': (dict(PROFILE, **{'shader_facts_manual.tsv': 'ffffffffffffffff\t[]\n'}), 'shader_facts_manual.tsv'),
                'bad-pairs': (dict(PROFILE, **{'pso_pairs.tsv': 'broken\n'}), 'pso_pairs.tsv'),
                'bad-optional': (dict(PROFILE, **{'shader_optional.tsv': 'not-a-key\tolder update\r\n'}), 'shader_optional.tsv'),
                'nvn-missing-groups': (dict(PROFILE, **{'game.tsv': GAME.replace(groups_row, '')}), 'shader_groups'),
                'no-nvn-missing-pairs': ({k: v for k, v in no_nvn.items() if k != 'shader_pairs.tsv'}, 'shader_pairs.tsv'),
                'no-nvn-empty-selection': (dict(no_nvn, **{'shader_seen.tsv': ''}), 'shader_seen.tsv'),
                'touch-console': (dict(PROFILE, **{'game.tsv': GAME.replace('op_mode\thandheld\n', '') + 'pad_layout\ttouch\n'}), 'pad_layout touch needs op_mode handheld'),
                'bad-group': (dict(PROFILE, **{'game.tsv': GAME.replace('=data', '=../../data')}), 'shader_groups'),
                'long-line': (dict(PROFILE, **{'README.md': 'x' * 20000}), 'line that is too long'),
                'bad-utf8': (dict(PROFILE, **{'shader_files.tsv': b'\xff'}), 'UTF-8'),
                'binary': (dict(PROFILE, **{'shader_facts.tsv': b'\x00'}), 'binary file'),
                'patch-setting': (dict(PROFILE, **{'game.tsv': GAME + 'option_patch\tthing\n'}), 'option_patch'),
                'patch-file': (dict(PROFILE, **{'patches.py': 'CUTS = {}'}), 'patches.py'),
                'cheats': (dict(PROFILE, **{'cheats/0000000000000000.txt': '[Test]'}), 'Unsupported file'),
                'game-data': (dict(PROFILE, **{'main.nso': 'data'}), 'Unsupported file'),
                'escape': (dict(PROFILE, **{'../game.tsv': GAME}), 'Unsupported file'),
                'slash': (dict(PROFILE, **{'..\\game.tsv': GAME}), 'Unsupported file'),
                'absolute': (dict(PROFILE, **{'/game.tsv': GAME}), 'Unsupported file'),
            }
            for key, (files, _) in variants.items():
                self.zip_file(work / f'{key}.zip', files)
            with warnings.catch_warnings():
                warnings.simplefilter('ignore', UserWarning)
                with zipfile.ZipFile(work / 'duplicate.zip', 'w') as z:
                    z.writestr(f'{TITLE}/game.tsv', GAME)
                    z.writestr(f'{TITLE}/game.tsv', GAME)
            damaged = (work / 'valid.zip').read_bytes()
            (work / 'truncated.zip').write_bytes(damaged[:-10])

            self.compile(work)
            rejected = ['other|contain only', 'duplicate|duplicate entry', 'truncated|damaged or incomplete']
            rejected.extend(f'{file}|{message}' for file, (_, message) in variants.items())
            subprocess.run(['java', '-ea', f'-Dprofile.python={sys.executable}', f'-Dprofile.tool={ROOT / "dm/peanuts/profile/gen_runtime_profile.py"}',
                            '-cp', '.', 'dev.nxnative.android.LocalProfilesCheck', digest, console_digest, *rejected],
                           cwd=work, check=True)

    @staticmethod
    def zip_file(path, files, title=TITLE):
        with zipfile.ZipFile(path, 'w', compression=zipfile.ZIP_DEFLATED) as z:
            z.writestr(f'{title}/', '')
            for name, contents in files.items():
                z.writestr(f'{title}/{name}', contents)

    @staticmethod
    def compile(work):
        sources = {
            'android/content/Context.java': """package android.content;
import java.io.File;
public final class Context {
    private final File files;
    public Context(File files) { this.files = files; }
    public File getFilesDir() { return files; }
}
""",
            'dev/nxnative/android/BuildConfig.java': f"""package dev.nxnative.android;
public final class BuildConfig {{
    public static final String NX_PROFILES = "{BUILTIN}\\tBuilt-in\\t0\\t\\t0";
    public static boolean NX_GENERIC_HOST = true;
    public static String NX_PACK_ENGINE = "native";
    public static String NX_PEANUTS_ID = "peanuts-test";
}}
""",
            'dev/nxnative/android/LocalProfilesCheck.java': f"""package dev.nxnative.android;
import android.content.Context;
import dev.peanuts.build.LocalProfiles;
import java.io.*;
import java.nio.file.*;
import java.util.*;

public final class LocalProfilesCheck {{
    private static final String TITLE = "{TITLE}";
    private static final String BUILTIN = "{BUILTIN}";
    private static final String CONSOLE = "{CONSOLE}";

    public static void main(String[] args) throws IOException {{
        Context context = new Context(new File("private"));
        LocalProfiles.initialize(context);
        assert Profile.first().titleId.equals(BUILTIN);
        assert Profile.of(TITLE) == null;
        assert LocalProfiles.directory(null) == null;
        reject("valid", BUILTIN, "already has a profile");
        reject("valid", "04" + TITLE.substring(2), "known title ID");
        for (String failure : Arrays.copyOfRange(args, 2, args.length)) {{
            String[] fields = failure.split("\\\\|");
            reject(fields[0], TITLE, fields[1]);
            assert Profile.of(TITLE) == null;
            assert LocalProfiles.directory(TITLE) == null;
            assert !Files.exists(LocalProfiles.root().toPath().resolve(TITLE));
        }}
        Path abandoned = Files.createDirectories(LocalProfiles.root().toPath().getParent().resolve(".profile-import-orphan"));
        Files.write(abandoned.resolve("profile.zip"), new byte[8]);
        try (InputStream in = Files.newInputStream(Path.of("valid.zip"))) {{
            LocalProfiles.install(in, TITLE, LocalProfilesCheck::validate);
        }}
        assert !Files.exists(abandoned);
        Profile profile = Profile.of(TITLE);
        assert profile != null && profile.name.equals("Fixture Handheld");
        assert profile.shaderInputs.equals(args[0]) : profile.shaderInputs + " vs " + args[0];
        assert profile.shaderTotal == 2;
        assert profile.buildMap().get(65536L).get("main").equals("{BUILD}");
        assert profile.status.equals("bring-up") && profile.reqs.startsWith("required|ram_gib|8|");
        assert List.copyOf(Profile.names().keySet()).equals(List.of(BUILTIN, TITLE));
        assert LocalProfiles.directory(TITLE).getName().equals(TITLE);
        assert LocalProfiles.packageVersion(TITLE) == 65536;
        assert LocalProfiles.handheld(TITLE);
        assert !LocalProfiles.needsTouch(TITLE);
        assert !LocalProfiles.handheld(BUILTIN);
        String digest = LocalProfiles.digest(TITLE);
        assert digest.matches("[0-9a-f]{{64}}");
        reject("valid", TITLE, "already has an installed profile");
        assert LocalProfiles.digest(TITLE).equals(digest);

        BuildConfig.NX_PACK_ENGINE = "fake";
        LocalProfiles.initialize(context);
        assert !LocalProfiles.available() && Profile.of(TITLE) == null;
        BuildConfig.NX_PACK_ENGINE = "native";
        LocalProfiles.initialize(context);
        assert Profile.of(TITLE) != null && LocalProfiles.digest(TITLE).equals(digest) && LocalProfiles.handheld(TITLE);
        try (InputStream in = Files.newInputStream(Path.of("console.zip"))) {{
            LocalProfiles.install(in, CONSOLE, LocalProfilesCheck::validate);
        }}
        Profile console = Profile.of(CONSOLE);
        assert console.name.equals("Fixture Console") && console.display(131072L).equals("1.0.2");
        assert !LocalProfiles.handheld(CONSOLE);
        assert console.shaderInputs.equals(args[1]) : console.shaderInputs + " vs " + args[1];

        LocalProfiles.initialize(new Context(new File("private-no-nvn")));
        try (InputStream in = Files.newInputStream(Path.of("valid-no-nvn.zip"))) {{
            LocalProfiles.install(in, TITLE, LocalProfilesCheck::validate);
        }}
        assert Profile.of(TITLE).shaderTotal == 0;
    }}

    private static void reject(String file, String title, String message) throws IOException {{
        try (InputStream in = Files.newInputStream(Path.of(file + ".zip"))) {{
            LocalProfiles.install(in, title, LocalProfilesCheck::validate);
            throw new AssertionError("Accepted " + file);
        }} catch (IOException e) {{
            assert e.getMessage().contains(message) : e;
        }}
    }}

    private static void validate(Path profile) throws IOException {{
        Process process = new ProcessBuilder(System.getProperty("profile.python"), System.getProperty("profile.tool"),
                "validate-installed", profile.toAbsolutePath().toString()).redirectErrorStream(true).start();
        try (InputStream output = process.getInputStream()) {{
            String text = new String(output.readAllBytes(), java.nio.charset.StandardCharsets.UTF_8);
            if (process.waitFor() != 0) throw new IOException(text);
        }} catch (InterruptedException e) {{
            Thread.currentThread().interrupt();
            throw new IOException(e);
        }}
    }}
}}
""",
        }
        for name, text in sources.items():
            path = work / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding='utf-8')
        production = [JAVA / 'dev/nxnative/android/Profile.java', JAVA / 'dev/peanuts/build/LocalProfiles.java',
                      JAVA / 'dev/peanuts/build/RuntimeShaderMap.java']
        subprocess.run(['javac', '-Xlint:all', '-Werror', '-encoding', 'UTF-8', '-d', '.', *sources, *production], cwd=work, check=True)
