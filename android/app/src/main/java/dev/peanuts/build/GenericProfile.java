package dev.peanuts.build;

import android.content.Context;
import android.content.pm.PackageManager;
import android.content.res.AssetFileDescriptor;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.util.Collections;
import java.util.List;

import dev.nxnative.android.BuildConfig;

/** Makes generic host runtime files available from the APK, a build kit or an imported profile. */
public final class GenericProfile {
    private GenericProfile() {}

    private static final String TOOLS = "pack/tools.zip";

    public static List<String> envLines(Context c, String titleId) throws IOException {
        return envLines(c, titleId, null);
    }

    /** A modded pack can supply its own module list in profile.bin. The unmodded profile supplies the prewarm data. */
    public static List<String> envLines(Context c, String titleId, File packDir) throws IOException {
        if (!BuildConfig.NX_GENERIC_HOST || titleId == null || titleId.isEmpty()) return Collections.emptyList();
        File runtime = runtimeDirectory(c, titleId);
        if (runtime != null && !complete(runtime)) throw new IOException("Build this game to prepare its installed profile for this app version.");
        File dir = new File(c.getFilesDir(), "peanuts/profiles");
        Files.createDirectories(dir.toPath());
        long installed;
        try {
            installed = c.getPackageManager().getPackageInfo(c.getPackageName(), 0).lastUpdateTime;
        } catch (PackageManager.NameNotFoundException e) {
            installed = 0;   // Still usable. Refresh the assets on this launch.
        }

        boolean variant = packDir != null && ModdedBuild.isVariantPack(packDir);
        if (variant && !variantDigestMatches(packDir, titleId))
            throw new IOException("Build with mods again to use the current game profile.");
        File override = packDir != null && (runtime == null || variant) ? new File(packDir, "profile.bin") : null;
        boolean kept = runtime == null && plays(c, titleId, packDir);
        File profile;
        if (override != null && override.isFile()) {
            if (runtime != null && !sameSchema(override, new FileInputStream(new File(runtime, "profile.bin"))))
                throw new IOException("Build with mods again to prepare its profile for this app version.");
            try (InputStream in = new FileInputStream(override)) {
                profile = install(in, new File(dir, titleId + ".mod.profile.bin"), 0);
            }
        } else if (runtime != null) {
            profile = new File(runtime, "profile.bin");
        } else if (kept) {   // a remote build's own, from its build kit (a fix of the play files replaces it)
            profile = Kits.kept(packDir, Kits.PROFILE);
        } else {
            profile = asset(c, new File(dir, titleId + ".profile.bin"), installed, true);
        }
        // The game's programs (vertex and pixel shader pairs): their shader parts are compiled before the game starts (vka_pso.c pp_prepare).
        File seed = null, pairs, programs = null;
        if (runtime != null) {
            pairs = new File(runtime, "pairs");
        } else {
            seed = kept ? Kits.kept(packDir, Kits.SEED) : asset(c, new File(dir, titleId + ".seed"), installed, false);
            pairs = pairs(c, new File(dir, titleId + ".pairs"), installed, titleId, packDir);
            programs = kept ? Kits.kept(packDir, Kits.PROGRAMS) : asset(c, new File(dir, titleId + ".programs"), installed, false);
        }
        return java.util.Arrays.asList("DM_PROFILE_PATH=" + profile.getPath(),
                "DM_PROFILE_SEED=" + (seed != null && seed.length() > 0 ? seed.getPath() : ""),
                "DM_PROFILE_PAIRS=" + (pairs != null && pairs.length() > 0 ? pairs.getPath() : ""),
                "DM_PROFILE_PROGRAMS=" + (programs != null && programs.length() > 0 ? programs.getPath() : ""));
    }

    /**
     * Whether the game plays with the files its build kept from its kit (&lt;pack&gt;/kit/). Not in a bundled app, whose own files are the newer ones whenever it
     * comes after a remote one. In a remote app only while the kept profile has the form this app's host reads (profile_rt.h: magic and schema, its first eight
     * bytes; the host refuses any other): a newer app plays with its own, which every APK carries, until the pack has the newer kit's.
     */
    private static boolean plays(Context c, String titleId, File packDir) throws IOException {
        File f = Kits.kept(packDir, Kits.PROFILE);
        if (f == null || !Kits.remote()) return false;
        byte[] own;
        try (InputStream in = c.getAssets().open("profiles/" + titleId + ".profile.bin")) { own = form(in); }
        catch (FileNotFoundException e) { return true; }   // nothing else to play with
        try (InputStream in = new FileInputStream(f)) { return sameSchema(own, form(in)); }
    }

    private static byte[] form(InputStream in) throws IOException {
        byte[] b = new byte[8];
        int n = 0;
        for (int k; n < b.length && (k = in.read(b, n, b.length - n)) > 0; ) n += k;
        return java.util.Arrays.copyOf(b, n);
    }

    /** A build in a bundled app: what an earlier remote app kept from a build kit (&lt;pack&gt;/kit/) is of the build it replaced */
    static void forget(File pack) {
        File d = pack == null ? null : new File(pack, Kits.PACK_KIT);
        File[] l = d == null ? null : d.listFiles();
        if (l == null) return;
        for (File f : l) f.delete();
        d.delete();
    }

    /** The runtime data for the current installation of the APK and profile, or null for a built-in title. */
    public static File runtimeDirectory(Context c, String titleId) throws IOException {
        if (!BuildConfig.NX_GENERIC_HOST) return null;
        String digest = LocalProfiles.digest(titleId);
        if (digest == null) return null;
        try {
            long installed = c.getPackageManager().getPackageInfo(c.getPackageName(), 0).lastUpdateTime;
            return new File(c.getFilesDir(), "peanuts/profile-runtime/" + titleId.toUpperCase(java.util.Locale.ROOT) + "-" + digest + "-" + installed);
        } catch (PackageManager.NameNotFoundException e) {
            throw new IOException("Cannot identify the app version for the installed profile.", e);
        }
    }

    public static boolean complete(File runtime) {
        File profile = new File(runtime, "profile.bin");
        File pairs = new File(runtime, "pairs");
        return profile.isFile() && profile.length() >= 8 && pairs.isFile() && pairs.length() % 16 == 0;
    }

    /** Publish generated runtime data within private app storage. */
    public static void promoteRuntime(File stage, File runtime, String titleId) throws IOException {
        Files.move(stage.toPath(), runtime.toPath(), StandardCopyOption.ATOMIC_MOVE);
        File[] older = runtime.getParentFile().listFiles((dir, name) -> name.startsWith(titleId + "-") && !name.equals(runtime.getName()));
        if (older != null) for (File old : older) {
            new File(old, "profile.bin").delete();
            new File(old, "pairs").delete();
            old.delete();
        }
    }

    public static boolean ready(Context c, String titleId) {
        try {
            File runtime = runtimeDirectory(c, titleId);
            return runtime == null || complete(runtime);
        } catch (IOException e) {
            return false;
        }
    }

    private static final String VARIANT_DIGEST = ".local-profile-digest";

    /** A legacy variant has no digest and belongs to a bundled profile. */
    public static void recordVariantProfile(File variant, String titleId) throws IOException {
        Path mark = new File(variant, VARIANT_DIGEST).toPath();
        String digest = LocalProfiles.digest(titleId);
        if (digest == null) Files.deleteIfExists(mark);
        else Files.write(mark, digest.getBytes(StandardCharsets.US_ASCII));
    }

    private static boolean variantDigestMatches(File variant, String titleId) {
        File mark = new File(variant, VARIANT_DIGEST);
        String digest = LocalProfiles.digest(titleId);
        if (digest == null) return !mark.exists();
        try {
            return mark.length() == digest.length() && digest.equals(new String(Files.readAllBytes(mark.toPath()),
                    StandardCharsets.US_ASCII));
        } catch (IOException e) {
            return false;
        }
    }

    /** Check a variant's own profile against the app's current profile data (magic and schema version). */
    public static boolean staleVariantProfile(Context c, String titleId, File variantPack) {
        if (!variantDigestMatches(variantPack, titleId)) return true;
        File own = new File(variantPack, "profile.bin");
        if (!own.isFile()) return false;
        File runtime;
        try { runtime = runtimeDirectory(c, titleId); }
        catch (IOException e) { return false; }
        if (runtime != null && !complete(runtime)) return false;   // the normal build must generate this app version's profile first
        try {
            InputStream expected = runtime == null ? c.getAssets().open("profiles/" + titleId + ".profile.bin")
                    : new FileInputStream(new File(runtime, "profile.bin"));
            return !sameSchema(own, expected);
        } catch (IOException e) {
            return runtime != null;
        }
    }

    private static boolean sameSchema(File own, InputStream base) throws IOException {
        try (InputStream expected = base; InputStream actual = new FileInputStream(own)) {
            return sameSchema(form(expected), form(actual));
        }
    }

    private static boolean sameSchema(byte[] expected, byte[] actual) {
        return expected.length == 8 && java.util.Arrays.equals(expected, actual);
    }

    private static File asset(Context c, File dest, long installed, boolean required) throws IOException {
        // The install time also changes when a development APK reuses its version code.
        if (installed > 0 && dest.isFile() && dest.lastModified() == installed) return dest;
        String path = "profiles/" + dest.getName();
        InputStream stream;
        try {
            stream = c.getAssets().open(path);
        } catch (FileNotFoundException e) {
            if (!required) return null;
            throw new IOException("This app version is missing a file it needs for this game. Install the app again, then tap Retry.\nNo generic host profile at assets/" + path, e);
        }
        try (InputStream in = stream) {
            return install(in, dest, installed);
        }
    }

    /**
     * The game's pairs, made from its profile's tables in the APK's tools.zip (ProfilePairs) once per installed APK, as an asset is copied;
     * null in an APK without the packer's tools (-PnxPackEngine=fake). Empty when the profile has no pairs.
     */
    private static File pairs(Context c, File dest, long installed, String titleId, File packDir) throws IOException {
        if (Kits.remote()) {   // a remote APK's tools.zip has no tables: the pairs its build kept in the pack, else the cached build kit's
            File kept = Kits.kept(packDir, Kits.PAIRS);
            if (kept != null) return kept;
            File kit = Kits.kit(c, titleId);
            if (kit == null) return dest.length() > 0 ? dest : null;   // built by an app that carried the tables: the list it made is still here
            try (FileInputStream in = new FileInputStream(kit)) {
                return install(new ByteArrayInputStream(ProfilePairs.fromZip(in.getChannel(), 0, kit.length(), titleId)), dest, 0);
            } catch (IOException e) {
                return null;   // a damaged kit in the cache: the game starts without the preparing list (its next build downloads the kit again)
            }
        }
        if (installed > 0 && dest.isFile() && dest.lastModified() == installed) return dest;
        byte[] bytes;
        try (AssetFileDescriptor fd = c.getAssets().openFd(TOOLS); FileInputStream in = fd.createInputStream()) {
            bytes = ProfilePairs.fromZip(in.getChannel(), fd.getStartOffset(), fd.getLength(), titleId);
        } catch (FileNotFoundException notStored) {
            // build.gradle stores the zips (noCompress), so this is an APK without tools.zip, or one that compressed it
            try (InputStream in = c.getAssets().open(TOOLS)) {
                bytes = ProfilePairs.fromStream(in, titleId);
            } catch (FileNotFoundException none) {
                return null;
            }
        }
        return install(new ByteArrayInputStream(bytes), dest, installed);
    }

    private static File install(InputStream in, File dest, long installed) throws IOException {
        File tmp = File.createTempFile(dest.getName(), ".tmp", dest.getParentFile());
        try {
            Files.copy(in, tmp.toPath(), StandardCopyOption.REPLACE_EXISTING);
            if (installed > 0) tmp.setLastModified(installed);   // On failure the next launch copies it again.
            Files.move(tmp.toPath(), dest.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
            return dest;
        } finally {
            Files.deleteIfExists(tmp.toPath());
        }
    }
}
