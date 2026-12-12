// PEANUTS begin: a Peanuts file as a whole (build kits), so every hunk of it is marked.
// An unsigned kit without play files on the JVM (peanuts/tests/test_kit_runtime.py compiles it with stand-ins for Android): unpacking a kit for the check of its
// tables never writes outside the game's folder, and runtime data made here is used only while it has the form of the profile.bin the APK carries
package dev.peanuts.build;

import android.content.Context;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

public final class KitRuntimeJvmTest {
    private static void check(boolean ok, String what) { if (!ok) throw new AssertionError(what); }

    static final String ID = "0100000000010000", DIR = "dm/games/" + ID + "/";

    private static File kit(File to, String... nameThenText) throws IOException {
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        try (ZipOutputStream z = new ZipOutputStream(b)) {
            for (int i = 0; i < nameThenText.length; i += 2) {
                z.putNextEntry(new ZipEntry(nameThenText[i]));
                z.write(nameThenText[i + 1].getBytes(StandardCharsets.UTF_8));
                z.closeEntry();
            }
        }
        Files.createDirectories(to.getParentFile().toPath());
        Files.write(to.toPath(), b.toByteArray());
        return to;
    }

    private static byte[] bytes(String s) { return s.getBytes(StandardCharsets.UTF_8); }

    private static void unpacking(File t) throws IOException {
        File game = KitCheck.unpack(kit(new File(t, "good.zip"), "kit.tsv", "x", DIR + "game.tsv", "tables", DIR + "sub/a.tsv", "a", "profiles/x", "x"), ID, new File(t, "good"));
        check(Files.readString(new File(game, "game.tsv").toPath()).equals("tables") && new File(game, "sub/a.tsv").isFile() && game.list().length == 2, "the game's folder only");
        // beside the game's folder, and in one whose name starts with its name
        for (String out : new String[] {"../outside.tsv", "../" + ID + "x/outside.tsv", "sub/../../outside.tsv"}) {
            File dest = new File(t, "bad");
            boolean refused = false;
            try { KitCheck.unpack(kit(new File(t, "bad.zip"), DIR + "game.tsv", "tables", DIR + out, "x"), ID, dest); }
            catch (IOException e) { refused = e.getMessage().contains("an entry outside its folder"); }
            check(refused, "refused: " + out);
            check(dest.list().length == 1, "nothing written outside the game's folder: " + out);
        }
    }

    private static void form(File t) throws IOException {
        Context c = new Context();
        c.files = new File(t, "files");
        Context.host = bytes("FORM-ONEthe app's own game");
        check(Kits.allowUnsigned(c, true), "unsigned kits on");
        kit(Kits.unsigned(c, ID), "kit.tsv", "format\t1\ntitle_id\t" + ID + "\n", DIR + "game.tsv", "title_id\t" + ID + "\n");
        check(Kits.isUnsigned(c, ID) && KitRuntime.needed(c, ID) && KitRuntime.current(c, ID) == null, "needed, not made yet");
        File out = KitRuntime.staging(c, ID);
        Files.write(out.toPath(), bytes("FORM-ONEthis game"));
        String sha = KitRuntime.made(c, ID, out);
        check(KitRuntime.current(c, ID) != null, "made in the host's form: used");

        File pack = new File(t, "pack");
        Files.createDirectories(new File(pack, "kit").toPath());
        Files.copy(KitRuntime.current(c, ID).toPath(), new File(pack, "kit/" + Kits.PROFILE).toPath());
        Files.write(new File(pack, "kit/" + Kits.RECORD).toPath(), bytes(KitRuntime.ROW + "\t" + sha + "\n"));
        check(!KitRuntime.stale(c, pack), "a pack in the host's form plays");

        Context.host = bytes("FORM-ONEanother app version, the same form");
        check(KitRuntime.current(c, ID) != null && !KitRuntime.stale(c, pack), "an app update that keeps the form keeps the data");
        Context.host = bytes("FORM-TWOthe app's own game");
        check(KitRuntime.current(c, ID) == null && KitRuntime.stale(c, pack), "an app update that changes the form has it made again");
        Files.write(new File(pack, "kit/" + Kits.RECORD).toPath(), bytes("unsigned\t1\n"));
        check(!KitRuntime.stale(c, pack), "a kit's own profile.bin is not the phone's to make again");
        Context.host = null;
        check(KitRuntime.current(c, ID) != null, "no profile.bin in the APK to compare with");
    }

    public static void main(String[] a) throws IOException {
        File t = new File(a[0]);
        unpacking(t);
        form(t);
        System.out.println("ok");
    }
}
// PEANUTS end
