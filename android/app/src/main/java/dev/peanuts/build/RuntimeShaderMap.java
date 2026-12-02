package dev.peanuts.build;

import java.io.BufferedReader;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;

/** Reads the profile without starting the packer's native engine in the launcher process. */
public final class RuntimeShaderMap {
    private static final String DAMAGED = "The app's list for this game is damaged. Install the app again, then tap Retry.\n";
    private RuntimeShaderMap() {}

    /** Cells in game.tsv, trimmed as in the build tools and profile importer. */
    static String[] gameCells(String line) {
        String[] cells = line.split("\t", -1);
        for (int i = 0; i < cells.length; i++) cells[i] = stripGameCell(cells[i]);
        return cells;
    }

    static String stripGameCell(String value) {
        int start = 0, end = value.length();
        while (start < end && space(value.charAt(start))) start++;
        while (end > start && space(value.charAt(end - 1))) end--;
        return value.substring(start, end);
    }

    private static boolean space(char c) { return Character.isWhitespace(c) || Character.isSpaceChar(c); }

    static boolean compilesAtRunTime(InputStream tools, String titleId) throws IOException {
        return !runtimeKeys(tools, titleId).isEmpty();
    }

    static boolean compilesAtRunTime(File profile) throws IOException {
        return !runtimeKeys(profile).isEmpty();
    }

    private static Set<Long> runtimeKeys(File profile) throws IOException {
        File table = new File(profile, "shader_map.tsv");
        try (BufferedReader r = Files.newBufferedReader(table.toPath(), StandardCharsets.UTF_8)) {
            return runtimeKeys(r, table.getName());
        }
    }

    private static Set<Long> runtimeKeys(InputStream tools, String titleId) throws IOException {
        String name = "dm/games/" + titleId + "/shader_map.tsv";
        try (BufferedReader r = table(tools, name)) {
            if (r != null) return runtimeKeys(r, name);
        }
        throw new IOException("The app's list for this game is missing. Install the app again, then tap Retry.\n" + titleId);
    }

    private static Set<Long> runtimeKeys(BufferedReader r, String name) throws IOException {
        Set<Long> keys = new HashSet<>();
        for (String line; (line = r.readLine()) != null; ) {
            if (line.startsWith("#")) continue;
            String[] cols = line.split("\t");
            if (cols.length >= 5 && cols[4].startsWith("/glslc_capture/")) {
                try { keys.add(Long.parseUnsignedLong(cols[3], 16)); }
                catch (NumberFormatException ex) { throw new IOException(DAMAGED + "Invalid run-time shader key in " + name, ex); }
            }
        }
        return keys;
    }

    /**
     * The profile's capture_keys row (game.tsv): the buttons a capture boot presses, in the host's DM_KEYS form, "" when the profile has none.
     * A capture boot starts on an empty save, and a game that then waits for a button before it compiles its shaders (Crash Team Racing Nitro-Fueled:
     * its Language Select screen) would never compile them (issue #111).
     */
    static String captureKeys(InputStream tools, String titleId) throws IOException {
        String name = "dm/games/" + titleId + "/game.tsv";
        try (BufferedReader r = table(tools, name)) {
            return r == null ? "" : captureKeys(r, name);
        }
    }

    static String captureKeys(File profile) throws IOException {
        File table = new File(profile, "game.tsv");
        try (BufferedReader r = Files.newBufferedReader(table.toPath(), StandardCharsets.UTF_8)) {
            return captureKeys(r, table.getName());
        }
    }

    private static String captureKeys(BufferedReader r, String name) throws IOException {
        for (String line; (line = r.readLine()) != null; ) {
            String[] cols = gameCells(line);
            if (cols.length < 2 || !cols[0].equals("capture_keys")) continue;
            String keys = cols[1];
            if (keys.isEmpty()) return "";
            // one environment line of button steps only: no touch of the env file's own syntax
            if (!keys.matches("[A-Za-z0-9:+~*/.,-]{1,256}")) throw new IOException(DAMAGED + "Invalid capture_keys in " + name);
            return keys;
        }
        return "";
    }

    /** Check the pack itself: an adopted job may have lost its shaders_missing count (issue #81). Reads only the library's entry table. */
    static int missing(InputStream tools, String titleId, File library) throws IOException {
        return missingKeys(runtimeKeys(tools, titleId), titleId, library);
    }

    static int missing(File profile, String titleId, File library) throws IOException {
        return missingKeys(runtimeKeys(profile), titleId, library);
    }

    /** Compare every data row, including its package and index. Imported maps can list packages in another order. */
    public static boolean sameRows(File profile, File split, boolean ignoreOrder) throws IOException {
        List<String> expected = tableRows(profile), actual = tableRows(split);
        if (expected.equals(actual)) return true;
        if (!ignoreOrder || expected.size() != actual.size()) return false;
        expected.sort(null);
        actual.sort(null);
        return expected.equals(actual);
    }

    private static List<String> tableRows(File map) throws IOException {
        List<String> rows = new ArrayList<>();
        try (BufferedReader r = Files.newBufferedReader(map.toPath(), StandardCharsets.UTF_8)) {
            for (String line; (line = r.readLine()) != null; ) {
                if (isDataRow(line)) rows.add(line);
            }
        }
        return rows;
    }

    private static boolean isDataRow(String line) {
        return !line.trim().isEmpty() && !line.startsWith("#") && !line.startsWith("package\t");
    }

    /** A first build may lack only boot-generated outputs; every file-based record must still be present. */
    public static List<String> missingRuntime(File profile, File found) throws IOException {
        if (!profile.isFile()) return null;
        Map<String, String[]> have = new HashMap<>();
        try (BufferedReader r = Files.newBufferedReader(found.toPath(), StandardCharsets.UTF_8)) {
            for (String line; (line = r.readLine()) != null; ) {
                if (!isDataRow(line)) continue;
                String[] row = line.split("\t", 5);
                if (row.length != 5 || !row[0].endsWith(".bin") || have.putIfAbsent(row[3], row) != null)
                    return null;
            }
        }
        Set<String> missing = new TreeSet<>();
        try (BufferedReader r = Files.newBufferedReader(profile.toPath(), StandardCharsets.UTF_8)) {
            for (String line; (line = r.readLine()) != null; ) {
                if (!isDataRow(line)) continue;
                String[] expected = line.split("\t", 5);
                if (expected.length != 5 || !expected[0].endsWith(".bin")) return null;
                String[] actual = have.remove(expected[3]);
                if (actual == null) {
                    if (!expected[4].startsWith("/glslc_capture/")) return null;
                    missing.add(expected[3]);
                // A missing record can shift the later indices in its package.
                } else if (!expected[0].equals(actual[0]) || !expected[2].equals(actual[2]) || !expected[4].equals(actual[4])) {
                    return null;
                }
            }
        }
        return have.isEmpty() && !missing.isEmpty() ? new ArrayList<>(missing) : null;
    }

    // PEANUTS begin: a profile whose shaders are all compiled by the game at run time (The Binding of Isaac: Afterbirth+, 43 GLSLC outputs at boot)
    /**
     * Whether every shader row of the profile's map (profileMap: dm/games/&lt;title ID&gt;/shader_map.tsv) is a GLSLC run-time capture (/glslc_capture/ source), and it has
     * one at least. Its game files hold no shader, so the first pass of an on-device build splits none: that pass builds an empty library and Build's capture boot
     * (RuntimeShaders) feeds the second pass (PackService.emptySplit, the shaders step; vk_android_delta.py package_keys). A map with one file-based row is not
     */
    public static boolean allRuntime(File profileMap) throws IOException {
        boolean any = false;
        try (BufferedReader r = Files.newBufferedReader(profileMap.toPath(), StandardCharsets.UTF_8)) {
            for (String line; (line = r.readLine()) != null; ) {
                String[] cols = line.split("\t");
                if (cols.length < 5 || !cols[0].endsWith(".bin")) continue;
                if (!cols[4].startsWith("/glslc_capture/")) return false;
                any = true;
            }
        }
        return any;
    }
    // PEANUTS end

    /** The shipped shader map describes the package build, not every registered older game version. */
    static boolean matchesBuild(InputStream tools, String titleId, List<String> actual) throws IOException {
        try (BufferedReader r = table(tools, "dm/games/" + titleId + "/game.tsv")) {
            return r != null && matchesBuild(r, actual);
        }
    }

    static boolean matchesBuild(File profile, List<String> actual) throws IOException {
        try (BufferedReader r = Files.newBufferedReader(new File(profile, "game.tsv").toPath(), StandardCharsets.UTF_8)) {
            return matchesBuild(r, actual);
        }
    }

    private static boolean matchesBuild(BufferedReader r, List<String> actual) throws IOException {
        String primary = null;
        Map<String, String[]> builds = new HashMap<>();
        for (String line; (line = r.readLine()) != null; ) {
            String[] cols = gameCells(line);
            if (cols.length > 1 && cols[0].equals("package")) primary = cols[1];
            if (cols.length > 3 && cols[0].equals("build")) builds.put(cols[1], cols);
        }
        String[] expected = builds.get(primary);
        if (expected == null) return false;
        boolean checked = false;
        for (int i = 3; i < expected.length; i++) {
            String[] pair = expected[i].split("=", 2);
            if (pair.length != 2 || pair[1].length() < 32) continue;
            boolean found = false;
            for (String value : actual) {
                String[] a = value.split("=", 2);
                if (a.length == 2 && a[0].equals(pair[0]) && a[1].length() >= 32 && a[1].substring(0, 32).equalsIgnoreCase(pair[1].substring(0, 32))) found = true;
            }
            if (!found) return false;
            checked = true;
        }
        return checked;
    }

    /** Required file-based shaders: optional keys and deliberately selected libraries are not incomplete packs. */
    static int missingStatic(InputStream tools, String titleId, File library) throws IOException {
        Set<Long> keys = new HashSet<>(), optional = new HashSet<>();
        String root = "dm/games/" + titleId + "/";
        boolean found = false, selected = false;
        try (ZipInputStream zip = new ZipInputStream(tools)) {
            for (ZipEntry e; (e = zip.getNextEntry()) != null; ) {
                String name = e.getName();
                if (name.equals(root + "shader_seen.tsv")) selected = true;
                boolean map = name.equals(root + "shader_map.tsv"), opt = name.equals(root + "shader_optional.tsv");
                if (!map && !opt) continue;
                if (map) found = true;
                readStatic(new BufferedReader(new InputStreamReader(zip, StandardCharsets.UTF_8)), name, map, map ? keys : optional);
            }
        }
        if (!found) return 0;   // a generated profile may live only with its pack: no shipped map to compare
        keys.removeAll(optional);
        return selected ? 0 : missingKeys(keys, titleId, library);
    }

    static int missingStatic(File profile, String titleId, File library) throws IOException {
        File map = new File(profile, "shader_map.tsv"), optional = new File(profile, "shader_optional.tsv");
        if (!map.isFile() || new File(profile, "shader_seen.tsv").isFile()) return 0;
        Set<Long> keys = new HashSet<>();
        try (BufferedReader r = Files.newBufferedReader(map.toPath(), StandardCharsets.UTF_8)) {
            readStatic(r, map.getName(), true, keys);
        }
        if (optional.isFile()) {
            Set<Long> omit = new HashSet<>();
            try (BufferedReader r = Files.newBufferedReader(optional.toPath(), StandardCharsets.UTF_8)) {
                readStatic(r, optional.getName(), false, omit);
            }
            keys.removeAll(omit);
        }
        return missingKeys(keys, titleId, library);
    }

    private static void readStatic(BufferedReader r, String name, boolean map, Set<Long> keys) throws IOException {
        for (String line; (line = r.readLine()) != null; ) {
            if (line.isEmpty() || line.startsWith("#") || line.startsWith("package\t")) continue;
            String[] cols = line.split("\t");
            try {
                if (map && cols.length >= 5 && cols[0].endsWith(".bin") && !cols[4].startsWith("/glslc_capture/")) keys.add(Long.parseUnsignedLong(cols[3], 16));
                else if (!map) keys.add(Long.parseUnsignedLong(cols[0], 16));
            } catch (NumberFormatException ex) { throw new IOException("Invalid shader key in " + name, ex); }
        }
    }

    private static BufferedReader table(InputStream tools, String name) throws IOException {
        ZipInputStream zip = new ZipInputStream(tools);
        try {
            for (ZipEntry e; (e = zip.getNextEntry()) != null; ) {
                if (name.equals(e.getName())) return new BufferedReader(new InputStreamReader(zip, StandardCharsets.UTF_8));
            }
        } catch (IOException | RuntimeException e) {
            try { zip.close(); } catch (IOException close) { e.addSuppressed(close); }
            throw e;
        }
        zip.close();
        return null;
    }

    private static int missingKeys(Set<Long> keys, String titleId, File library) throws IOException {
        if (keys.isEmpty()) return 0;
        // dmsh_abi_vk.h: 128-byte header; entry_count/off at 72/76; 64-byte entries, key at 0 and module count at 17.
        try (RandomAccessFile f = new RandomAccessFile(library, "r")) {
            if (f.length() < 128 || Integer.reverseBytes(f.readInt()) != 0x4B56534D || Integer.reverseBytes(f.readInt()) != 1)
                throw new IOException("Cannot read the run-time shader library: " + library.getName());
            byte[] game = new byte[16]; f.seek(40); f.readFully(game);
            if (!titleId.equalsIgnoreCase(new String(game, StandardCharsets.US_ASCII)))
                throw new IOException("The shader library belongs to another game.");
            f.seek(72);
            long count = Integer.toUnsignedLong(Integer.reverseBytes(f.readInt()));
            long offset = Integer.toUnsignedLong(Integer.reverseBytes(f.readInt()));
            if (offset < 128 || offset > f.length() || count > (f.length() - offset) / 64)
                throw new IOException("The shader library's entry table is incomplete.");
            for (long i = 0; i < count && !keys.isEmpty(); i++) {
                f.seek(offset + i * 64);
                long key = Long.reverseBytes(f.readLong());
                f.seek(offset + i * 64 + 17);
                if (f.readUnsignedByte() != 0) keys.remove(key);
            }
        }
        return keys.size();
    }
}
