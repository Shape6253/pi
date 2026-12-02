package dev.peanuts.ui;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.widget.Toast;

import dev.peanuts.build.LocalProfiles;
import dev.peanuts.build.ProfileValidation;

import java.io.IOException;
import java.io.InputStream;

/** Imports a profile from the system picker for the exact title that opened it. */
final class ProfileImportUi {
    private static final int REQ_ZIP = 76;
    private static final String TITLE = "pending_title", GAME = "pending_game";
    private static boolean importing;

    private ProfileImportUi() {}

    static boolean offered(String titleId) {
        return LocalProfiles.available() && titleId.matches("01[0-9A-F]{14}") && !Upstream.hasProfile(titleId);
    }

    static void pick(Activity a, String titleId, String gameDir) {
        if (!offered(titleId)) return;
        if (importing) {
            Toast.makeText(a, "Wait for the current profile import to finish.", Toast.LENGTH_SHORT).show();
            return;
        }
        prefs(a).edit().putString(TITLE, titleId).putString(GAME, gameDir).apply();
        try {
            LibrarySettings.pickFile(a, REQ_ZIP, "Choose the game's profile ZIP", "application/zip");
        } catch (ActivityNotFoundException | SecurityException e) {
            prefs(a).edit().remove(TITLE).remove(GAME).apply();
            error(a, "The system file picker could not open.");
        }
    }

    static boolean result(Activity a, int request, int result, Intent data) {
        if (request != REQ_ZIP) return false;
        SharedPreferences pending = prefs(a);
        String titleId = pending.getString(TITLE, ""), gameDir = pending.getString(GAME, null);
        pending.edit().remove(TITLE).remove(GAME).apply();
        if (result != Activity.RESULT_OK || data == null || data.getData() == null || importing || !offered(titleId)) return true;

        importing = true;
        Uri uri = data.getData();
        Context app = a.getApplicationContext();
        AlertDialog progress = new AlertDialog.Builder(a).setMessage("Loading profile…").setCancelable(false).show();
        new Thread(() -> {
            String failure = null;
            try (InputStream input = app.getContentResolver().openInputStream(uri)) {
                if (input == null) throw new IOException("The file could not be opened.");
                LocalProfiles.install(input, titleId, profile -> ProfileValidation.validate(app, profile));
            } catch (IOException | RuntimeException e) {
                failure = e.getMessage() == null ? "The profile ZIP could not be read." : e.getMessage();
            }
            String message = failure;
            a.runOnUiThread(() -> {
                importing = false;
                if (!a.isDestroyed()) progress.dismiss();
                Library library = Library.now();
                Activity front = library == null ? a : library.activity();
                if (message == null) {
                    Toast.makeText(app, "Profile loaded", Toast.LENGTH_SHORT).show();
                    Library.profileInstalled(titleId, gameDir);
                } else error(front, message);
            });
        }, "peanuts-profile-import").start();
        return true;
    }

    private static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences("peanuts_profile_picker", Context.MODE_PRIVATE);
    }

    private static void error(Activity a, String message) {
        if (a.isFinishing() || a.isDestroyed()) return;
        new AlertDialog.Builder(a).setTitle("Profile could not be loaded").setMessage(message).setPositiveButton("OK", null).show();
    }
}
