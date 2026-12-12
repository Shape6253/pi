package dev.peanuts.build;

import android.content.Context;

import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Arrays;
import java.util.Map;

/**
 * PEANUTS: the runtime data (profile.bin) of a game whose unsigned build kit holds no play files (peanuts-docs/development/BUILD-KITS.md, "An unsigned kit without play
 * files"). The packer makes it on this phone from the kit's own tables with the app's own generator (gen_runtime_profile.py profile, right after Kits.place),
 * so such a kit needs no play files made on a computer. It is kept per game with the SHA-256 of the kit it was made from, and used while it has the form this
 * app's host reads (profile_rt.h: magic and schema, its first eight bytes; the profile.bin every APK carries for its own games has it). An app update that keeps
 * that form keeps it; one that changes it has it made again at the game's next build, whose code step keeps what did not change and whose shaders are kept
 * (Prepare: stale). The build keeps it in &lt;pack&gt;/kit/ with a runtime row in the kit record (Kits.keep), which the build log, the run log and a shared build
 * log name (Kits.runNote, Kits.shareLine).
 */
public final class KitRuntime {
    private KitRuntime() {}

    /** The pack's kit record row (Kits.RECORD) of runtime data the phone made: its profile.bin's SHA-256 */
    static final String ROW = "runtime";

    /** GenericProfile: a game that needs runtime data made from its kit, and has none made for its current kit yet */
    public static final String NOT_MADE = "Build this game first: its runtime data is made on this phone from its unsigned build kit's tables when it builds.";
    /** GenericProfile: a pack whose runtime data the phone made no longer has the host's form (stale) */
    public static final String STALE = "This app update changed the form of the game's runtime data, which was made on this phone from its unsigned build kit. "
            + "Build the game again: only its code step runs, and its shaders are kept.";

    static File file(Context c, String titleId) { return new File(Kits.dir(c), "runtime-" + titleId + ".profile.bin"); }

    private static File stamp(Context c, String titleId) { return new File(Kits.dir(c), "runtime-" + titleId + ".tsv"); }

    /** The packer's output file for the generator (made the game's runtime data by made) */
    public static File staging(Context c, String titleId) {
        File d = Kits.dir(c);
        d.mkdirs();
        return new File(d, "runtime-" + titleId + ".profile.bin.part");
    }

    /** Whether builds of the game make its runtime data here: an unsigned kit the player accepted that holds no profile.bin of the game */
    public static boolean needed(Context c, String titleId) throws IOException {
        return Kits.isUnsigned(c, titleId) && !Kits.playFiles(Kits.unsigned(c, titleId), titleId).containsKey(Kits.PROFILE);
    }

    /**
     * The SHA-256 of the unsigned kit the game's runtime data is made from; null when none is needed. The packer reads it before it places the kit's tables and
     * stamps the data with it: the player can use another kit file while a build runs
     */
    public static String kit(Context c, String titleId) throws IOException { return needed(c, titleId) ? sha256(Kits.unsigned(c, titleId)) : null; }

    /** The packer's output (staging) becomes the game's runtime data, stamped with the kit whose tables it was made from (kit, its SHA-256); its SHA-256 */
    public static String made(Context c, String titleId, File out, String kit) throws IOException {
        if (!out.isFile() || out.length() < 8) throw new IOException("the generator wrote no runtime data");
        Files.move(out.toPath(), file(c, titleId).toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE);
        String sha = sha256(file(c, titleId));
        Kits.replace(stamp(c, titleId), ("kit\t" + kit + "\nprofile\t" + sha + "\n").getBytes(StandardCharsets.UTF_8));
        return sha;
    }

    /** The runtime data made here from the game's current unsigned kit, in the form this app's host reads; null when there is none such (the packer makes it) */
    public static File current(Context c, String titleId) {
        File f = file(c, titleId), s = stamp(c, titleId);
        if (!f.isFile() || !s.isFile() || !Kits.isUnsigned(c, titleId)) return null;
        try {
            Map<String, String> rows = Kits.rows(Files.readAllBytes(s.toPath()));
            if (!sha256(Kits.unsigned(c, titleId)).equals(rows.get("kit")) || !sha256(f).equals(rows.get("profile"))) return null;
            return hostForm(c, f) ? f : null;
        } catch (IOException e) {
            return null;
        }
    }

    /**
     * Whether the pack's runtime data was made on this phone (its kit record's runtime row) and no longer has the form this app's host reads: Play refuses it
     * (GenericProfile, STALE) and the next build makes it again (Prepare)
     */
    public static boolean stale(Context c, File pack) {
        File profile = Kits.kept(pack, Kits.PROFILE);
        if (profile == null || madeHere(pack) == null) return false;
        try { return !hostForm(c, profile); } catch (IOException e) { return false; }
    }

    /**
     * Whether the pack lacks the runtime data of the game's current unsigned kit: none was made from this kit yet (the player used another kit file, or removed the
     * kit and used it again), or the pack keeps another. Only a packer job makes it, so the next build must run one though its code and shaders fit (Prepare)
     */
    public static boolean due(Context c, String titleId, File pack) throws IOException {
        if (!needed(c, titleId)) return false;
        File made = current(c, titleId);
        return made == null || Kits.kept(pack, Kits.PROFILE) == null || !sha256(made).equals(madeHere(pack));
    }

    /** The SHA-256 of the pack's runtime data when the phone made it (the kit record's runtime row), null otherwise */
    public static String madeHere(File pack) {
        File rec = Kits.kept(pack, Kits.RECORD);
        if (rec == null) return null;
        try { return Kits.rows(Files.readAllBytes(rec.toPath())).get(ROW); } catch (IOException e) { return null; }
    }

    /** Remove unsigned kits (Kits.removeUnsigned): the runtime data made from the game's kit goes with it */
    static void forget(Context c, String titleId) {
        file(c, titleId).delete();
        stamp(c, titleId).delete();
    }

    /** Whether f has the form the profile.bin files the APK carries have (true when it carries none to compare with) */
    private static boolean hostForm(Context c, File f) throws IOException {
        byte[] host = hostForm(c);
        if (host == null) return true;
        try (InputStream in = new FileInputStream(f)) { return Arrays.equals(host, form(in)); }
    }

    /** The form of the profile.bin the APK carries for its first game (BuildConfig.NX_PROFILES; every APK game's has the same); null without one */
    private static byte[] hostForm(Context c) {
        String table = dev.nxnative.android.BuildConfig.NX_PROFILES;
        int tab = table.indexOf('\t');
        if (tab <= 0) return null;
        try (InputStream in = c.getAssets().open("profiles/" + table.substring(0, tab) + ".profile.bin")) {
            byte[] b = form(in);
            return b.length == 8 ? b : null;
        } catch (IOException e) {
            return null;   // none to compare with
        }
    }

    private static byte[] form(InputStream in) throws IOException {
        byte[] b = new byte[8];
        int n = 0;
        for (int k; n < b.length && (k = in.read(b, n, b.length - n)) > 0; ) n += k;
        return Arrays.copyOf(b, n);
    }

    static String sha256(File f) throws IOException {
        MessageDigest d;
        try { d = MessageDigest.getInstance("SHA-256"); } catch (NoSuchAlgorithmException e) { throw new IOException(e); }
        try (InputStream in = new FileInputStream(f)) {
            byte[] b = new byte[1 << 16];
            for (int k; (k = in.read(b)) > 0; ) d.update(b, 0, k);
        }
        StringBuilder s = new StringBuilder();
        for (byte x : d.digest()) s.append(String.format("%02x", x & 0xff));
        return s.toString();
    }
}
