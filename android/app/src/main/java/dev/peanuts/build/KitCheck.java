package dev.peanuts.build;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.os.RemoteException;
import android.os.SystemClock;
import android.util.Log;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicReference;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;

/**
 * PEANUTS: an unsigned build kit's tables checked with the app's own build tools before the player's yes counts (KitImportUi, Use this kit;
 * peanuts-docs/development/BUILD-KITS.md, "An unsigned kit without play files"). The packer unpacks the kit's dm/games/&lt;title ID&gt;/ into its cache and runs
 * gen_runtime_profile.py validate-tables on it, so a table a build cannot use is found before it: game.tsv's keys and the generic host's layout, and the shader tables. It runs as
 * the packer's short tool (one at a time; a build that starts meanwhile waits for it). The launcher waits at most TIMEOUT_MS and the player can cancel it; either
 * way MSG_STOP stops the tool, and the kit is not used. The packer also stops a check that outlives TIMEOUT_MS on its own (a launcher that went away).
 */
public final class KitCheck {
    private KitCheck() {}

    /** PackService's messages (after its own MSG_* 1 to 8) */
    public static final int MSG_CHECK = 9, MSG_DONE = 10, MSG_STOP = 11;
    public static final String KEY_KIT = "kit", KEY_TITLE = "title", KEY_ERROR = "error";
    public static final String TOOL = "dm/peanuts/profile/gen_runtime_profile.py";
    public static final long TIMEOUT_MS = 120_000;

    static final String CANCELLED = "You stopped the check of its tables, so the kit was not used. Nothing was changed.";
    static final String TIMED_OUT = "The check of its tables did not end within " + TIMEOUT_MS / 60_000 + " minutes, so the kit was not used. Nothing was changed.";
    static final String GONE = "The app's build tools stopped during the check of its tables, so the kit was not used. Nothing was changed. Try again.";
    public static final String STOPPED = "The check of its tables was stopped, so the kit was not used. Nothing was changed.";
    public static final String BUSY = "A build or another task of the app's build tools runs now, so the kit's tables could not be checked and the kit was not used. "
            + "Use the kit file again when it has ended.";
    public static final String FAILED = "The app's build tools could not check its tables, so the kit was not used. Nothing was changed.";

    /** The player's Cancel (or B) while the check runs */
    public static final class Cancel {
        private volatile boolean asked;
        public void cancel() { asked = true; }
    }

    /**
     * The launcher, off the main thread: checks the kit the player is asked about (Kits.pending, by its SHA-256). null when its tables pass, else why the kit is
     * not used, in the player's words
     */
    public static String run(Context app, String sha, String titleId, Cancel cancel) {
        File kit = sha == null || !sha.matches("[0-9a-f]{64}") ? null : Kits.pending(app, sha);
        if (kit == null || !kit.isFile()) return "This unsigned build kit is no longer here. Pick the file again.";
        CompletableFuture<String> result = new CompletableFuture<>();
        Messenger reply = new Messenger(new Handler(Looper.getMainLooper(), m -> {
            if (m.what != MSG_DONE) return false;
            result.complete(m.getData().getString(KEY_ERROR, ""));
            return true;
        }));
        AtomicReference<Messenger> packer = new AtomicReference<>();
        ServiceConnection connection = new ServiceConnection() {
            @Override public void onServiceConnected(ComponentName name, IBinder binder) {
                Messenger to = new Messenger(binder);
                packer.set(to);
                Bundle data = new Bundle();
                data.putString(KEY_KIT, kit.getPath());
                data.putString(KEY_TITLE, titleId);
                Message m = Message.obtain(null, MSG_CHECK);
                m.setData(data);
                m.replyTo = reply;
                try { to.send(m); } catch (RemoteException e) { result.complete(GONE); }
            }
            @Override public void onServiceDisconnected(ComponentName name) { result.complete(GONE); }
            @Override public void onBindingDied(ComponentName name) { result.complete(GONE); }
            @Override public void onNullBinding(ComponentName name) { result.complete(GONE); }
        };
        boolean bound;
        try { bound = app.bindService(new Intent(app, dev.nxnative.android.PackService.class), connection, Context.BIND_AUTO_CREATE); }
        catch (RuntimeException e) { bound = false; }
        if (!bound) return FAILED;
        long end = SystemClock.elapsedRealtime() + TIMEOUT_MS;
        try {
            while (true) {
                if (cancel != null && cancel.asked) { stop(packer.get()); return CANCELLED; }
                long left = end - SystemClock.elapsedRealtime();
                if (left <= 0) { stop(packer.get()); return TIMED_OUT; }
                try {
                    String e = result.get(Math.min(left, 250), TimeUnit.MILLISECONDS);
                    return e.isEmpty() ? null : e;
                } catch (TimeoutException waiting) { /* again: the Cancel and the time are checked every quarter second */ }
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            stop(packer.get());
            return GONE;
        } catch (ExecutionException e) {
            return GONE;
        } finally {
            try { app.unbindService(connection); } catch (IllegalArgumentException e) { /* not bound any more */ }
        }
    }

    private static void stop(Messenger packer) {
        if (packer == null) return;
        try { packer.send(Message.obtain(null, MSG_STOP)); } catch (RemoteException e) { Log.w("peanuts", "kit check: the packer is gone: " + e); }
    }

    /** The packer's answer: "" when the tables pass, else why not */
    public static void done(Messenger to, String error) {
        Message m = Message.obtain(null, MSG_DONE);
        Bundle b = new Bundle();
        b.putString(KEY_ERROR, error);
        m.setData(b);
        try { to.send(m); } catch (RemoteException e) { Log.w("nxpack", "kit check: the launcher is gone: " + e); }
    }

    /** The packer: the kit file a check may read, a kit waiting for the player's yes in the app's own kit folder; null for any other path */
    public static File kitFile(Context c, String path) {
        try {
            File f = new File(path).getCanonicalFile();
            if (!f.isFile() || !Kits.dir(c).getCanonicalFile().equals(f.getParentFile())) return null;
            return f.getName().matches(Kits.PENDING + "[0-9a-f]{64}\\.zip") ? f : null;
        } catch (IOException e) {
            return null;
        }
    }

    /** The packer: the kit's dm/games/&lt;title ID&gt;/ unpacked into dest/&lt;title ID&gt;/ (dest is made anew); that folder */
    public static File unpack(File kit, String titleId, File dest) throws IOException {
        String prefix = "dm/games/" + titleId + "/";
        File game = new File(dest, titleId);
        if (!game.mkdirs() && !game.isDirectory()) throw new IOException("cannot make " + game);
        String top = game.getCanonicalPath() + File.separator;
        try (ZipInputStream z = new ZipInputStream(new FileInputStream(kit))) {
            byte[] b = new byte[1 << 16];
            for (ZipEntry e; (e = z.getNextEntry()) != null; ) {
                if (e.isDirectory() || !e.getName().startsWith(prefix)) continue;
                File f = new File(game, e.getName().substring(prefix.length()));
                if (!f.getCanonicalPath().startsWith(top)) throw new IOException("an entry outside its folder: " + e.getName());
                File parent = f.getParentFile();
                if (!parent.isDirectory() && !parent.mkdirs()) throw new IOException("cannot make " + parent);
                try (OutputStream out = new FileOutputStream(f)) { for (int k; (k = z.read(b)) > 0; ) out.write(b, 0, k); }
            }
        }
        if (!new File(game, "game.tsv").isFile()) throw new IOException("the kit holds no game.tsv of " + titleId);
        return game;
    }

    /** The packer: why the tool refused the tables, from its log (its last [RED] line: the generator's own sentence), without the check's folder */
    public static String reason(File log, File game) {
        String why = null;
        try {
            List<String> lines = Files.readAllLines(log.toPath(), StandardCharsets.UTF_8);
            for (String l : lines) if (l.startsWith("[RED] ")) why = l.substring(6).trim();
        } catch (IOException e) { /* no log: the sentence below */ }
        if (why == null || why.isEmpty()) return "the check ended with an error";
        why = why.replace(game.getPath() + File.separator, "").replaceFirst("\\.$", "");   // the caller's sentence goes on after it
        return why.length() > 300 ? why.substring(0, 300) + "…" : why;
    }
}
