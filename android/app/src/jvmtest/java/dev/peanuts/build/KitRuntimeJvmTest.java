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
        String sha = KitRuntime.made(c, ID, out, KitRuntime.kit(c, ID));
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

    /** Another kit file, and the same one used again: the pack keeps what it plays with until a build made the new kit's runtime data */
    private static void another(File t) throws IOException {
        Context c = new Context();
        c.files = new File(t, "another");
        Context.host = bytes("FORM-ONEthe app's own game");
        Kits.allowUnsigned(c, true);
        File pack = new File(t, "another-pack");
        Files.createDirectories(pack.toPath());
        String a = "title_id\t" + ID + "\n";
        kit(Kits.unsigned(c, ID), "kit.tsv", "x", DIR + "game.tsv", a);
        check(KitRuntime.due(c, ID, pack), "the first build makes it");
        build(c, pack, "FORM-ONEkit A");
        check(!KitRuntime.due(c, ID, pack) && play(pack).equals("FORM-ONEkit A"), "built: nothing to do");

        kit(Kits.unsigned(c, ID), "kit.tsv", "x", DIR + "game.tsv", a + "env\tX=1\n");
        check(KitRuntime.due(c, ID, pack) && !KitRuntime.stale(c, pack), "another kit: a build makes its data though the form is the same");
        String record = Files.readString(new File(pack, "kit/" + Kits.RECORD).toPath());
        boolean refused = false;
        try { Kits.keep(c, ID, pack); } catch (IOException e) { refused = true; }
        check(refused && play(pack).equals("FORM-ONEkit A") && Files.readString(new File(pack, "kit/" + Kits.RECORD).toPath()).equals(record), "until then the pack keeps its files");
        build(c, pack, "FORM-ONEkit B");
        check(!KitRuntime.due(c, ID, pack) && play(pack).equals("FORM-ONEkit B"), "the new kit's");

        // another kit used while the packer made the data of the one before: stamped with the kit it is of, so it is not taken for the new one's
        String before = KitRuntime.kit(c, ID);
        kit(Kits.unsigned(c, ID), "kit.tsv", "x", DIR + "game.tsv", a + "env\tX=2\n");
        File late = KitRuntime.staging(c, ID);
        Files.write(late.toPath(), bytes("FORM-ONEkit B again"));
        KitRuntime.made(c, ID, late, before);
        check(KitRuntime.current(c, ID) == null && KitRuntime.due(c, ID, pack), "the data of the kit before is not the new kit's");
        build(c, pack, "FORM-ONEkit B");

        byte[] same = Files.readAllBytes(Kits.unsigned(c, ID).toPath());
        Kits.removeUnsigned(c);
        check(!KitRuntime.due(c, ID, pack), "no unsigned kit: nothing to make");
        Files.write(Kits.unsigned(c, ID).toPath(), same);
        check(KitRuntime.due(c, ID, pack) && play(pack).equals("FORM-ONEkit B"), "the same file used again");
        kit(Kits.unsigned(c, ID), "kit.tsv", "x", DIR + "game.tsv", a, "profiles/" + ID + ".profile.bin", "FORM-ONEown");
        check(!KitRuntime.due(c, ID, pack), "a kit with its own profile.bin needs none");
    }

    /** What a packer job and the launcher after it do: the generator's output taken (PackService.kitRuntime), then the pack's files kept (Kits.keep) */
    private static void build(Context c, File pack, String data) throws IOException {
        File out = KitRuntime.staging(c, ID);
        Files.write(out.toPath(), bytes(data));
        KitRuntime.made(c, ID, out, KitRuntime.kit(c, ID));
        Kits.keep(c, ID, pack);
    }

    private static String play(File pack) throws IOException { return Files.readString(new File(pack, "kit/" + Kits.PROFILE).toPath()); }

    public static void main(String[] a) throws IOException {
        File t = new File(a[0]);
        unpacking(t);
        form(t);
        another(t);
        System.out.println("ok");
    }
}
// PEANUTS end
