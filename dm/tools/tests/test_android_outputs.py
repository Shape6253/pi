"""The Android app's split outputs (android/app/src/ondevice Outputs.java): the split writes into split/ in place and the folder counts as complete only once a
marker is written after every output is synced, so Prepare never renames a folder on shared storage (MediaProvider may refuse that with EPERM,
BananaNative issue #1) and a stop at any point never leaves cut tables accepted. Skipped without a JDK."""
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
SRC = REPO / 'android/app/src/ondevice/java/dev/nxnative/android/Outputs.java'
TEST = REPO / 'android/app/src/jvmtest/java/dev/nxnative/android/OutputsJvmTest.java'
PACK_SERVICE = REPO / 'android/app/src/ondevice/java/dev/nxnative/android/PackService.java'


@unittest.skipUnless(shutil.which('javac') and shutil.which('java'), 'no JDK')
class SplitOutputs(unittest.TestCase):
    def test_marker(self):
        tmp = Path(tempfile.mkdtemp(prefix='outputs_'))
        try:
            classes = tmp / 'classes'
            subprocess.run(['javac', '-d', str(classes), str(SRC), str(TEST)], check=True)
            work = tmp / 'work'; work.mkdir()
            r = subprocess.run(['java', '-cp', str(classes), 'dev.nxnative.android.OutputsJvmTest', str(work)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertIn('all ok', r.stdout)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


class NoFolderRename(unittest.TestCase):
    def test_split_not_renamed(self):
        """The split step writes into split/ and marks it, with no folder rename (Files.move of a folder) left in PackService"""
        s = PACK_SERVICE.read_text(encoding='utf-8')
        self.assertIn('Outputs.begin(split)', s)
        self.assertIn('Outputs.finish(split)', s)
        self.assertIn('Outputs.complete(split)', s)
        self.assertNotIn('Files.move(', s)


class OutputsThatWent(unittest.TestCase):
    """BananaNative issue #3: job.json beside the dump outlives the app's pack folder (gone with an uninstall), so a step recorded done is checked against its
    outputs before the pack step uses them, and runs again when they went (OutputsJvmTest checks Outputs.redo and the checks themselves)"""
    def test_wired(self):
        s = PACK_SERVICE.read_text(encoding='utf-8')
        work = s[s.index('private void work()'):s.index('private void finished(')]   # finished(Thread w) since #150 (PEANUTS, 0.1.8)
        self.assertLess(work.index('dropMissing(j, "before it goes on")'), work.index('while ((i = nextStep(j)) >= 0)'), 'checked before the steps run')   # PEANUTS: nextStep (the rewrite beside, #120)
        self.assertIn('j.codeModules(Outputs.codeModules(j.pack()))', work, 'the rewrite records the modules it wrote')
        pack = s[s.index('case "pack": {'):s.index('default:\n                return "unknown step "')]
        self.assertLess(pack.index('dropMissing(j, "before the pack step")'), pack.index('"--keep-code"'), 'the pack step goes back instead of stopping')
        self.assertIn('return "interrupted"', pack)
        job = (SRC.parent / 'Job.java').read_text(encoding='utf-8')
        self.assertIn('USES = {null, {PACK}, null, {PACK}, null}', job)
        self.assertIn('Outputs.codeComplete(pack(), codeModules())', job)
        self.assertIn('Outputs.libraryComplete(shaderCache(), BuildConfig.NX_DMSH_VK_CHAIN)', job)
        fake = (SRC.parent / 'FakeEngine.java').read_text(encoding='utf-8')
        self.assertIn('".android.key"', fake, 'the simulated rewrite writes the key the check looks for')


# PEANUTS: invalidate build outputs when the installed profile changes.
class ProfileChanges(unittest.TestCase):
    def test_resumed_job_invalidates_outputs_before_recording_profile(self):
        job = (SRC.parent / 'Job.java').read_text(encoding='utf-8')
        self.assertIn('o.put("profile_digest", LocalProfiles.digest(r.titleId))', job)
        self.assertIn('!java.util.Objects.equals(o.optString("profile_digest", null), LocalProfiles.digest(titleId()))', job)
        reset = job[job.index('synchronized void resetProfileSteps()'):job.index('synchronized boolean takeUpgrade()')]
        self.assertIn('for (String step : STEPS) resetStep(step);', reset)
        self.assertIn('o.remove("shader_cache");', reset)
        self.assertIn('o.put("profile_digest", digest);', reset)
        self.assertIn('o.put("apk", apk());', reset)
        service = PACK_SERVICE.read_text(encoding='utf-8')
        work = service[service.index('private void work()'):service.index('private void finished(')]
        transition = work[work.index('if (j.profileChanged())'):work.index('// Identify against')]
        for old in ('Outputs.delete(new File(j.dir(), "split"))', 'Job.deleteTree(j.splitScan(this))', 'j.deleteResults(this)', 'Job.deleteTree(new File(j.dir(), "lib"))'):
            self.assertLess(transition.index(old), transition.index('j.resetProfileSteps()'))
        self.assertLess(work.index('j.resetProfileSteps()'), work.index('dropMissing(j, "before it goes on")'))
        running = work.index('j.state("running", null, null);')
        self.assertLess(work.index('j.resetProfileSteps()'), running)
        self.assertLess(work.index('save(j, true);', running), work.index('while ((i = nextStep(j)) >= 0)'))

    def test_finished_job_resumes_with_its_previous_profile_digest(self):
        prepare = (REPO / 'android/app/src/main/java/dev/peanuts/build/Prepare.java').read_text(encoding='utf-8')
        self.assertLess(prepare.index('s.equals("done") ? Upstream.jobProfileChanged(existing)'),
                        prepare.index('if (same && resume) job = existing;'))
        self.assertLess(prepare.index('if (same && resume) job = existing;'), prepare.index('Upstream.jobAdopt('))

    def test_mod_variant_job_is_replanned_for_a_new_profile(self):
        service = PACK_SERVICE.read_text(encoding='utf-8')
        transition = service[service.index('if (j.profileChanged())'):service.index('// Identify against')]
        self.assertRegex(transition, r'if \(!j.modArgs\(\).isEmpty\(\)\) \{[\s\S]*?return;')
        prepare = (REPO / 'android/app/src/main/java/dev/peanuts/build/Prepare.java').read_text(encoding='utf-8')
        mod = prepare[prepare.index('private File runModded0('):]
        self.assertIn('!Upstream.jobProfileChanged(existing) && had.equals', mod)
        self.assertIn('Upstream.jobReuseShaders(job, normalPackShaders)', mod)


class GuestVulkanHasNoShaderSteps(unittest.TestCase):
    """#1388: a guest Vulkan game (Hades) has no NVN shaders and its profile no shader_groups, so shader_split.py stopped on it in every phone build. The phone
    skips the split and the shaders as scripts/pack_android.py does (verified_guest_bank), and a done job does not ask for a library it never makes"""
    def test_wired(self):
        s = PACK_SERVICE.read_text(encoding='utf-8')
        step = s[s.index('private String step(Job j, int i)'):s.index('case "split":')]
        self.assertIn('(s.equals("split") || s.equals("shaders")) && Pack.guestVulkan(j.titleId())', step, 'both steps skipped before the split runs')
        self.assertIn('return null;', step[step.index('Pack.guestVulkan'):])
        job = (SRC.parent / 'Job.java').read_text(encoding='utf-8')
        self.assertIn('present[SHADERS] = Pack.guestVulkan(titleId()) || Outputs.libraryComplete(', job, 'no library to look for, or the pack step loops')
        pack = (REPO / 'scripts/pack_android.py').read_text(encoding='utf-8')
        self.assertIn('shaders = None if guest_vk or a.no_shaders else pack_shaders(', pack, 'the pack step takes no library for it either')


class ShaderResultsInAppStorage(unittest.TestCase):
    """The shaders step's results (DMSH_VK_RESULTS) are a file a shader. Beside the job on shared storage each was written, synced and renamed through FUSE,
    the folder grew to the profile's whole count, and Mario Tennis Fever's 35,045 took over two hours on an Odin 3, its cores mostly idle. They go where
    the split's kept scan results are, in the app's own storage (Outputs.results; OutputsJvmTest checks the rule)"""
    def test_wired(self):
        s = PACK_SERVICE.read_text(encoding='utf-8')
        self.assertNotIn('new File(od, "xlate")', s)
        self.assertNotIn('new File(j.dir(), "xlate")', s)
        self.assertIn('xlate = j.results(this)', s)
        self.assertIn('PackEngine.setenv("DMSH_VK_RESULTS", xlate.getPath())', s)
        job = (SRC.parent / 'Job.java').read_text(encoding='utf-8')
        self.assertIn('Outputs.results(dir(), c.getNoBackupFilesDir(), titleId())', job)
        ondevice = (SRC.parent / 'Ondevice.java').read_text(encoding='utf-8')
        self.assertIn('j.deleteResults(a)', ondevice, "Delete working files deletes them too")


if __name__ == '__main__':
    unittest.main()
