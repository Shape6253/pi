"""Exercise the launch and pack-service profile cache across a same-version APK update, with the pairs made from tools.zip (ProfilePairs)."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(shutil.which('javac') and shutil.which('java'), 'JDK required')
class GenericProfileInstall(unittest.TestCase):
    def test_install_update_and_modded_pack(self):
        sources = {
            'android/content/pm/PackageManager.java': '''package android.content.pm;
public class PackageManager {
    public static class NameNotFoundException extends Exception {}
    public long lastUpdateTime = 1700000000123L;
    public PackageManager getPackageInfo(String pkg, int flags) throws NameNotFoundException { return this; }
}''',
            'android/content/Context.java': '''package android.content;
import android.content.pm.PackageManager;
import android.content.res.AssetFileDescriptor;
import java.io.*;
import java.nio.file.*;
public class Context {
    public int opens, fds;
    public byte[] profile = {1}, seed = {2}, programs = {7};
    public byte[] tools;   // pack/tools.zip
    public boolean stored = true;   // whether the APK stores it, so openFd can give its range
    public final PackageManager pm = new PackageManager();
    public PackageManager getPackageManager() { return pm; }
    public String getPackageName() { return "test"; }
    public File getFilesDir() { return new File("private"); }
    public Context getAssets() { return this; }
    public Context getApplicationContext() { return this; }
    public InputStream open(String path) throws IOException {
        opens++;
        if (path.equals("pack/tools.zip")) {
            if (tools == null) throw new FileNotFoundException(path);
            return new ByteArrayInputStream(tools);
        }
        byte[] bytes = path.endsWith(".seed") ? seed : path.endsWith(".programs") ? programs : profile;
        if (bytes == null) throw new FileNotFoundException(path);
        return new ByteArrayInputStream(bytes);
    }
    public AssetFileDescriptor openFd(String path) throws IOException {
        fds++;
        if (!path.equals("pack/tools.zip") || tools == null || !stored) throw new FileNotFoundException(path);
        File apk = new File("apk");
        byte[] before = new byte[1234];
        Files.write(apk.toPath(), before);
        Files.write(apk.toPath(), tools, StandardOpenOption.APPEND);
        return new AssetFileDescriptor(apk, before.length, tools.length);
    }
}''',
            'dev/peanuts/build/LocalProfiles.java': '''package dev.peanuts.build;
public class LocalProfiles {
    public static String digest(String id) { return "0123456701234567".equals(id) ? "0123456789abcdef".repeat(4) : null; }
}''',
            'dev/peanuts/build/ModdedBuild.java': '''package dev.peanuts.build;
public class ModdedBuild {
    public static boolean isVariantPack(java.io.File f) { return f.getName().equals("mod"); }
}''',
            'android/content/res/AssetFileDescriptor.java': '''package android.content.res;
import java.io.*;
public class AssetFileDescriptor implements Closeable {
    private final File file; private final long start, length;
    public AssetFileDescriptor(File file, long start, long length) { this.file = file; this.start = start; this.length = length; }
    public long getStartOffset() { return start; }
    public long getLength() { return length; }
    public FileInputStream createInputStream() throws IOException { return new FileInputStream(file); }
    public void close() {}
}''',
            'dev/nxnative/android/BuildConfig.java': '''package dev.nxnative.android;
public class BuildConfig { public static boolean NX_GENERIC_HOST = true; public static String NX_KITS = "bundled", VERSION_NAME = "0.1.10", NX_KITS_KEY = ""; public static boolean NX_MOD_KITS = true; }''',
            'Check.java': '''import android.content.Context;
import dev.peanuts.build.GenericProfile;
import dev.nxnative.android.BuildConfig;
import java.nio.file.*;
import java.util.Arrays;
import java.util.List;

public class Check {
    static Path file(String env) { return Path.of(env.split("=", 2)[1]); }

    static void checkLocal(Context c) throws Exception {
        String id = "0123456701234567";
        Path runtime = GenericProfile.runtimeDirectory(c, id).toPath();
        assert !GenericProfile.ready(c, id);
        try { GenericProfile.envLines(c, id); assert false; } catch (java.io.IOException expected) { }
        Files.createDirectories(runtime);
        byte[] profile = {1, 2, 3, 4, 1, 0, 0, 0, 8};
        Files.write(runtime.resolve("profile.bin"), profile);
        assert !GenericProfile.ready(c, id);
        Files.write(runtime.resolve("pairs"), new byte[15]);
        assert !GenericProfile.ready(c, id);
        Files.write(runtime.resolve("pairs"), new byte[16]);
        assert GenericProfile.ready(c, id);
        int opens = c.opens;
        List<String> env = GenericProfile.envLines(c, id);
        assert c.opens == opens;
        assert file(env.get(0)).equals(runtime.resolve("profile.bin"));
        assert env.get(1).equals("DM_PROFILE_SEED=");
        assert file(env.get(2)).equals(runtime.resolve("pairs"));
        assert env.get(3).equals("DM_PROFILE_PROGRAMS=");
        Path normal = Files.createDirectory(Path.of("normal"));
        Files.write(normal.resolve("profile.bin"), new byte[]{1});
        assert GenericProfile.envLines(c, id, normal.toFile()).equals(env);
        Path variant = Path.of("mod"), override = variant.resolve("profile.bin");
        byte[] modded = profile.clone();
        modded[8] = 5;
        Files.write(override, modded);
        assert GenericProfile.staleVariantProfile(c, id, variant.toFile());  // legacy bundled variant, same schema
        GenericProfile.recordVariantProfile(variant.toFile(), id);
        assert !GenericProfile.staleVariantProfile(c, id, variant.toFile());
        Path mod = file(GenericProfile.envLines(c, id, variant.toFile()).get(0));
        assert Files.readAllBytes(mod)[8] == 5;
        c.pm.lastUpdateTime++;
        assert !GenericProfile.ready(c, id);
        Path updated = GenericProfile.runtimeDirectory(c, id).toPath();
        assert !updated.equals(runtime);

        Path stage = Files.createDirectory(updated.resolveSibling(updated.getFileName() + ".tmp"));
        profile[4] = 2;
        Files.write(stage.resolve("profile.bin"), profile);
        Files.write(stage.resolve("pairs"), new byte[16]);
        GenericProfile.promoteRuntime(stage.toFile(), updated.toFile(), id);
        assert !Files.exists(runtime);
        assert GenericProfile.ready(c, id);
        assert GenericProfile.staleVariantProfile(c, id, variant.toFile());
        try {
            GenericProfile.envLines(c, id, variant.toFile());
            assert false : "selected a stale variant";
        } catch (java.io.IOException expected) {
            assert expected.getMessage().contains("Build with mods again");
        }
        assert file(GenericProfile.envLines(c, id).get(0)).equals(updated.resolve("profile.bin"));
        modded[4] = 2;
        Files.write(override, modded);
        assert !GenericProfile.staleVariantProfile(c, id, variant.toFile());
        assert Files.readAllBytes(file(GenericProfile.envLines(c, id, variant.toFile()).get(0)))[8] == 5;
    }

    public static void main(String[] args) throws Exception {
        Context c = new Context();
        c.tools = Files.readAllBytes(Path.of("tools.zip"));
        byte[] pairs = Files.readAllBytes(Path.of("expected.pairs"));
        List<String> initial = GenericProfile.envLines(c, "title");
        assert Files.readAllBytes(file(initial.get(0)))[0] == 1;
        assert Files.readAllBytes(file(initial.get(1)))[0] == 2;
        assert Arrays.equals(Files.readAllBytes(file(initial.get(2))), pairs) && initial.get(2).startsWith("DM_PROFILE_PAIRS=");
        assert Files.readAllBytes(file(initial.get(3)))[0] == 7 && initial.get(3).startsWith("DM_PROFILE_PROGRAMS=");
        // the pairs are made once per installed APK, as the assets are copied once
        assert GenericProfile.envLines(c, "title").equals(initial) && c.opens == 3 && c.fds == 1;
        // a game whose profile has no pairs: an empty file, so no list
        assert GenericProfile.envLines(c, "other").get(2).equals("DM_PROFILE_PAIRS=");

        c.pm.lastUpdateTime++;
        c.profile[0] = 3;
        c.seed = null;
        c.programs = null;
        c.stored = false;   // an APK that compressed tools.zip: read from its start
        List<String> updated = GenericProfile.envLines(c, "title");
        assert Files.readAllBytes(file(updated.get(0)))[0] == 3;
        assert updated.get(1).equals("DM_PROFILE_SEED=");
        assert Arrays.equals(Files.readAllBytes(file(updated.get(2))), pairs);
        assert updated.get(3).equals("DM_PROFILE_PROGRAMS=");
        c.pm.lastUpdateTime++;
        c.tools = null;   // an APK without the packer's tools (-PnxPackEngine=fake): no list
        assert GenericProfile.envLines(c, "title").get(2).equals("DM_PROFILE_PAIRS=");
        c.tools = Files.readAllBytes(Path.of("tools.zip"));
        c.stored = true;

        Path pack = Files.createDirectory(Path.of("mod"));
        Path override = pack.resolve("profile.bin");
        Files.write(override, new byte[]{4});
        Path mod = file(GenericProfile.envLines(c, "title", pack.toFile()).get(0));
        assert Files.readAllBytes(mod)[0] == 4 && !mod.equals(file(updated.get(0)));
        Files.write(override, new byte[]{5});
        GenericProfile.envLines(c, "title", pack.toFile());
        assert Files.readAllBytes(mod)[0] == 5;
        // a pack a remote APK built keeps its build kit's play files (<pack>/kit/)
        Path built = Files.createDirectories(Path.of("built/kit"));
        byte[] own = {'P', 'N', 'R', 'P', 1, 0, 0, 0, 10}, kept = {'P', 'N', 'R', 'P', 1, 0, 0, 0, 20}, later = {'P', 'N', 'R', 'P', 2, 0, 0, 0, 30};
        c.profile = own;
        c.pm.lastUpdateTime++;
        Files.write(built.resolve("profile.bin"), kept);
        Files.write(built.resolve("pairs.bin"), new byte[16]);
        // ... and a later bundled APK plays with its own, whatever the pack kept
        List<String> bundled = GenericProfile.envLines(c, "title", built.getParent().toFile());
        assert Arrays.equals(Files.readAllBytes(file(bundled.get(0))), own) && Arrays.equals(Files.readAllBytes(file(bundled.get(2))), pairs) : bundled;
        BuildConfig.NX_KITS = "remote";
        List<String> kit = GenericProfile.envLines(c, "title", built.getParent().toFile());
        assert file(kit.get(0)).equals(built.resolve("profile.bin")) && kit.get(1).equals("DM_PROFILE_SEED=") && file(kit.get(2)).equals(built.resolve("pairs.bin"))
                && kit.get(3).equals("DM_PROFILE_PROGRAMS=") : kit;
        // a newer remote APK whose host reads another form of the profile: its own profile, the kept pairs, so the game starts without a download
        c.profile = later;
        c.pm.lastUpdateTime++;
        List<String> newer = GenericProfile.envLines(c, "title", built.getParent().toFile());
        assert Arrays.equals(Files.readAllBytes(file(newer.get(0))), later) && file(newer.get(2)).equals(built.resolve("pairs.bin")) : newer;
        Files.write(built.resolve("profile.bin"), new byte[]{'P', 'N'});   // a cut one
        assert Arrays.equals(Files.readAllBytes(file(GenericProfile.envLines(c, "title", built.getParent().toFile()).get(0))), later);
        // a mod's own profile.bin still comes first
        Files.write(built.getParent().resolve("profile.bin"), new byte[]{9});
        assert Files.readAllBytes(file(GenericProfile.envLines(c, "title", built.getParent().toFile()).get(0)))[0] == 9;
        // a pack a bundled APK built, in a remote one without its kit and without network: the APK's own profile, and the list the bundled APK made
        Path before = Files.createDirectories(Path.of("before"));
        List<String> moved = GenericProfile.envLines(c, "title", before.toFile());
        assert Arrays.equals(Files.readAllBytes(file(moved.get(0))), later) && Arrays.equals(Files.readAllBytes(file(moved.get(2))), pairs) : moved;
        assert GenericProfile.envLines(c, "never", before.toFile()).get(2).equals("DM_PROFILE_PAIRS=");   // never started there: no list, and it starts
        checkLocal(c);
        BuildConfig.NX_KITS = "bundled";

        assert GenericProfile.staleVariantProfile(c, "title", pack.toFile());  // local variant, now bundled
        GenericProfile.recordVariantProfile(pack.toFile(), "title");
        c.profile = new byte[8];
        Files.write(override, c.profile);
        assert !GenericProfile.staleVariantProfile(c, "title", pack.toFile());
        c.profile[4] = 1;
        assert GenericProfile.staleVariantProfile(c, "title", pack.toFile());
        BuildConfig.NX_GENERIC_HOST = false;
        assert GenericProfile.envLines(c, "title", pack.toFile()).isEmpty();
    }
}''',
        }
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            for name, code in sources.items():
                path = work / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(code)
            with zipfile.ZipFile(work / 'tools.zip', 'w', zipfile.ZIP_DEFLATED) as z:
                z.writestr('dm/games/other/game.tsv', 'name\tAnother game\n')
                z.writestr('dm/games/title/game.tsv', 'name\tA game\n')
                z.writestr('dm/games/title/pso_pairs.tsv', '00000000000000bb\t00000000000000aa\n')
                z.writestr('dm/games/title/shader_pairs.tsv', '# vertex\tpixel\n00000000000000aa\t00000000000000bb\n')
            (work / 'expected.pairs').write_bytes(bytes.fromhex('00000000000000aa00000000000000bb' '00000000000000bb00000000000000aa'))
            build = ROOT / 'android/app/src/main/java/dev/peanuts/build'
            subprocess.run(['javac', '-d', '.', *sources, *(build / n for n in ('GenericProfile.java', 'ProfilePairs.java', 'Kits.java', 'ModKits.java', 'KitNotes.java', 'BuildListener.java', 'BuildLogBundle.java', 'BuildLog.java')),
                            *(build.parent / 'mods' / n for n in ('ModPort.java', 'PortInstall.java', 'ModStore.java', 'Bflan.java', 'Bflyt.java', 'Bntx.java', 'Msbt.java', 'Sarc.java'))], cwd=work, check=True)
            subprocess.run(['java', '-ea', 'Check'], cwd=work, check=True)
