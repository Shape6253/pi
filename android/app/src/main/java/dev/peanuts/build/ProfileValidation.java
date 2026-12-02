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
import android.util.Log;

import dev.nxnative.android.PackService;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.function.Consumer;
import java.util.stream.Stream;

/** Asks the pack process to validate the staged profile with the APK's own build tools. */
public final class ProfileValidation {
    public static final int REQUEST = 9, REPLY = 10;
    public static final String PATH = "profile", ERROR = "error";
    private static final String TAG = "nxpack";
    private static final String DISCONNECTED = "The profile checker stopped. Try loading the profile again.";

    private ProfileValidation() {}

    /** Called by the import worker, with Binder callbacks on the launcher thread. */
    public static void validate(Context app, Path profile) throws IOException {
        CompletableFuture<String> result = new CompletableFuture<>();
        Messenger reply = new Messenger(new Handler(Looper.getMainLooper(), m -> {
            if (m.what != REPLY) return false;
            result.complete(m.getData().getString(ERROR));
            return true;
        }));
        ServiceConnection connection = new ServiceConnection() {
            @Override public void onServiceConnected(ComponentName name, IBinder binder) {
                Bundle data = new Bundle();
                data.putString(PATH, profile.toString());
                Message message = Message.obtain(null, REQUEST);
                message.setData(data);
                message.replyTo = reply;
                try { new Messenger(binder).send(message); }
                catch (RemoteException e) { result.complete(DISCONNECTED); }
            }

            @Override public void onServiceDisconnected(ComponentName name) { result.complete(DISCONNECTED); }
            @Override public void onBindingDied(ComponentName name) { result.complete(DISCONNECTED); }
            @Override public void onNullBinding(ComponentName name) { result.complete(DISCONNECTED); }
        };
        boolean bound = app.bindService(new Intent(app, PackService.class), connection, Context.BIND_AUTO_CREATE);
        try {
            if (!bound)
                throw new IOException("The profile checker could not start. Try loading the profile again.");
            String error = result.get();
            if (error != null) throw new IOException(error);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new IOException(DISCONNECTED, e);
        } catch (ExecutionException e) {
            throw new IOException(DISCONNECTED, e);
        } finally {
            app.unbindService(connection);
        }
    }

    @FunctionalInterface
    public interface Tool { int run(String script, String[] args, String log); }

    /** Called off the packer's main thread, while there is no build or shader upgrade. */
    public static void check(File profile, Tool tool, Consumer<String> done) {
        File log = new File(profile.getParentFile(), "validation.log");
        String fallback = "The build tools could not validate this profile.";
        String error = fallback;
        try {
            int code = tool.run("dm/peanuts/profile/gen_runtime_profile.py",
                    new String[] {"validate-installed", profile.getPath()}, log.getPath());
            if (code == 0) error = null;
            else if (log.isFile()) {
                try (Stream<String> lines = Files.lines(log.toPath(), StandardCharsets.UTF_8)) {
                    error = lines.filter(l -> l.startsWith("[RED] ")).map(l -> l.substring(6))
                            .reduce((previous, current) -> current).orElse(fallback).replace(profile.getPath() + "/", "");
                    if (error.length() > 500) error = error.substring(0, 500) + "…";
                }
            }
        } catch (IOException | RuntimeException e) {
            Log.w(TAG, "profile validation", e);
        } finally {
            done.accept(error);
        }
    }

    public static void reply(Messenger reply, String error) {
        Message message = Message.obtain(null, REPLY);
        Bundle data = new Bundle();
        data.putString(ERROR, error);
        message.setData(data);
        try { reply.send(message); }
        catch (RemoteException e) { Log.w(TAG, "profile validation: the launcher is gone", e); }
    }
}
