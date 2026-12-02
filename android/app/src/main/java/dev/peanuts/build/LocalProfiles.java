package dev.peanuts.build;

import android.content.Context;

import dev.nxnative.android.BuildConfig;
import dev.nxnative.android.Profile;

import java.io.BufferedReader;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.channels.FileChannel;
import java.nio.channels.FileLock;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.nio.file.StandardOpenOption;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.TreeMap;
import java.util.concurrent.TimeUnit;
import java.util.regex.Pattern;
import java.util.zip.CRC32;
import java.util.zip.ZipEntry;
import java.util.zip.ZipException;
import java.util.zip.ZipFile;

/** PEANUTS: Installs one data-only build profile from a ZIP rooted at the selected title ID. */
public final class LocalProfiles {
    private LocalProfiles() {}

    private static final Pattern TITLE = Pattern.compile("01[0-9A-F]{14}");
    private static final Pattern MODULE = Pattern.compile("main|rtld|sdk|subsdk[0-9]+");
    private static final Pattern BUILD_ID = Pattern.compile("[0-9a-f]{32}");
    private static final Pattern SHADER_KEY = Pattern.compile("[0-9a-f]{16}");
    private static final String METADATA = ".launcher.tsv";
    private static final long ZIP_LIMIT = 128L << 20;
    private static final long FILE_LIMIT = 64L << 20;
    private static final long GAME_TSV_LIMIT = 256L << 10;
    private static final int ENTRY_LIMIT = 64;
    private static final int LINE_LIMIT = 16 << 10;

    // Keep this order in sync with INPUT_TABLES in dm/gfx/tools/dmsh_chain.py.
    private static final List<String> SHADER_INPUTS = List.of("shader_facts.tsv", "shader_map.tsv",
            "shader_map.tsv.conflicts.tsv", "shader_pairs.tsv", "pso_pairs.tsv", "bf_want.tsv", "geo_mesh.tsv", "dual_want.tsv");
    private static final Set<String> OTHER_FILES = Set.of("game.tsv", "README.md", "shader_facts_manual.tsv", "shader_files.tsv",
            "shader_seen.tsv", "shader_optional.tsv", "shader_pairs_optional.tsv", "pso_pairs_optional.tsv",
            "pso_manifest.tsv", "vk_capture.tsv", "gl_capture.tsv", "readiness.tsv");
    // These keys describe game data and runtime defaults: code plans, address lists, variants and environment overrides are not installable.
    private static final Set<String> GAME_KEYS = Set.of("title_id", "program_id", "name", "ipa", "app_category", "build", "android_builds",
            "package", "shader_versions", "modules", "romfs_marker", "romfs_check", "zip_store", "mem_reserve", "mem_alias",
            "mem_stack", "app_pool", "mem_used", "sys_resource", "stdalloc_cap", "shader_groups", "shader_note", "shader_key_skip", "capture_keys",
            "device_api", "mem_map_limit", "present_interval", "present_snap", "pso_mtl4", "pso_gpu", "enc_thread", "core_preempt",
            "alloc_big_align", "fps_target", "fps_hold", "fps_limit", "fps_limit_min", "fps_limit_max", "fps_modes",
            "fps_limit_present", "fps_owned_default", "thermal_cap", "op_mode", "perf_mode", "pad_layout", "shared_font",
            "av1_decoder", "tex_flush_upload", "render_cond", "tex_dirty_upload", "tex_soft", "event_wait", "occlusion_split_pass",
            "tex_dyn_slots", "gpu_timestamps", "draw_barriers", "android_window", "vconv_range", "depth_mode", "render_base",
            "ue_texture_pool", "ue_fps_cvar", "link_play", "time_of_day", "low_ram_place_part_mb", "low_ram_img_cache_max_mb",
            "low_ram_app_pool_mb", "place_join_mb", "subgroup_one_lane");
    private static final Object INSTALL = new Object();
    private static volatile File root;
    private static long registryTime = Long.MIN_VALUE;
    private static Map<String, Entry> entries = Map.of();
    private static String launcherRows = "";

    public static boolean available() {
        return BuildConfig.NX_GENERIC_HOST && "native".equals(BuildConfig.NX_PACK_ENGINE) && !BuildConfig.NX_PEANUTS_ID.isEmpty();
    }

    public static synchronized void initialize(Context c) {
        File next = available() ? new File(c.getFilesDir(), "peanuts/local-profiles") : null;
        if (Objects.equals(root, next)) return;
        root = next;
        registryTime = Long.MIN_VALUE;
        Profile.localRows(LocalProfiles::launcherRows, LocalProfiles::modules);
        if (next != null && next.getParentFile().isDirectory()) {
            new Thread(() -> cleanAfterRestart(next.getParentFile()), "peanuts-profile-cleanup").start();
        }
    }

    public static File root() { return root; }

    public static File directory(String titleId) {
        Entry entry = entry(titleId);
        return entry == null ? null : entry.directory;
    }

    public static String digest(String titleId) {
        Entry entry = entry(titleId);
        return entry == null ? null : entry.digest;
    }

    public static boolean handheld(String titleId) {
        Entry entry = entry(titleId);
        return entry != null && entry.handheld;
    }

    public static boolean needsTouch(String titleId) {
        Entry entry = entry(titleId);
        return entry != null && entry.needsTouch;
    }

    public static long packageVersion(String titleId) {
        Entry entry = entry(titleId);
        return entry == null ? -1 : entry.packageVersion;
    }

    private static List<String> modules(String titleId) {
        Entry entry = entry(titleId);
        return entry == null ? List.of() : entry.modules;
    }

    private static synchronized Entry entry(String titleId) {
        if (!validTitle(titleId)) return null;
        refresh();
        return entries.get(titleId);
    }

    public static synchronized String launcherRows() {
        refresh();
        return launcherRows;
    }

    private static void refresh() {
        long time = 0;
        if (root != null) try {
            time = Files.getLastModifiedTime(root.toPath()).to(TimeUnit.NANOSECONDS);
        } catch (IOException e) { /* The registry directory is created on the first install. */ }
        if (time == registryTime) return;
        Map<String, Entry> found = new TreeMap<>();
        File[] dirs = root == null ? null : root.listFiles(File::isDirectory);
        if (dirs != null) for (File dir : dirs) {
            String id = dir.getName();
            if (!validTitle(id) || Profile.builtIn(id) || !new File(dir, "game.tsv").isFile()) continue;
            try {
                List<String> metadata = Files.readAllLines(new File(dir, METADATA).toPath(), StandardCharsets.UTF_8);
                if (metadata.size() == 2 && metadata.get(0).matches("[0-9a-f]{64}") && metadata.get(1).startsWith(id + "\t")) {
                    List<String[]> rows = gameRows(dir.toPath().resolve("game.tsv"));
                    List<String> modules = List.of(words(one(rows, "modules", true)));
                    boolean handheld = one(rows, "op_mode", false).equals("handheld");
                    boolean needsTouch = one(rows, "pad_layout", false).equals("touch");
                    String version = one(rows, "package", true);
                    if (!version.matches("v[0-9]{1,10}")) continue;
                    found.put(id, new Entry(dir, metadata.get(0), metadata.get(1), modules, handheld, needsTouch, Long.parseLong(version.substring(1))));
                }
            } catch (IOException e) { /* An unreadable install is omitted from the registry. */ }
        }
        entries = found;
        List<String> rows = new ArrayList<>();
        for (Entry entry : found.values()) rows.add(entry.row);
        launcherRows = String.join("\n", rows);
        registryTime = time;
    }

    private static final class Entry {
        final File directory;
        final String digest;
        final String row;
        final List<String> modules;
        final boolean handheld;
        final boolean needsTouch;
        final long packageVersion;

        Entry(File directory, String digest, String row, List<String> modules, boolean handheld, boolean needsTouch, long packageVersion) {
            this.directory = directory;
            this.digest = digest;
            this.row = row;
            this.modules = modules;
            this.handheld = handheld;
            this.needsTouch = needsTouch;
            this.packageVersion = packageVersion;
        }
    }

    private static boolean validTitle(String titleId) { return titleId != null && TITLE.matcher(titleId).matches(); }

    @FunctionalInterface
    public interface Validator { void validate(Path profile) throws IOException; }

    public static void install(InputStream source, String expectedTitleId, Validator validator) throws IOException {
        File directory = root;
        if (directory == null) throw new IOException("Profile import is unavailable in this app.");
        Path base = directory.toPath();
        if (!validTitle(expectedTitleId)) throw new IOException("Select a game with a known title ID.");
        if (Profile.builtIn(expectedTitleId)) throw new IOException("This game already has a profile in the app.");
        Path target = base.resolve(expectedTitleId);
        if (Files.exists(target)) throw new IOException("This game already has an installed profile.");

        Files.createDirectories(base);
        synchronized (INSTALL) {
            Path lock = base.getParent().resolve(".local-profiles.lock");
            try (FileChannel channel = FileChannel.open(lock, StandardOpenOption.CREATE, StandardOpenOption.WRITE);
                 FileLock lease = channel.lock()) {
                if (!lease.isValid()) throw new IOException("Could not lock the profile registry.");
                cleanStages(base.getParent().toFile());
                if (Files.exists(target)) throw new IOException("This game already has an installed profile.");
                installLocked(source, expectedTitleId, validator, base, target);
            }
        }
        synchronized (LocalProfiles.class) { registryTime = Long.MIN_VALUE; }
    }

    private static void installLocked(InputStream source, String expectedTitleId, Validator validator, Path base, Path target) throws IOException {
        Path stage = Files.createTempDirectory(base.getParent(), ".profile-import-");
        try {
            Path zipPath = stage.resolve("profile.zip");
            try (OutputStream out = Files.newOutputStream(zipPath)) {
                copy(source, out, ZIP_LIMIT, null, null, false);
            }
            Path profile = Files.createDirectory(stage.resolve(expectedTitleId));
            Map<String, byte[]> content = unpack(zipPath, profile, expectedTitleId);
            String row = launcherRow(profile, expectedTitleId, content.keySet());
            validator.validate(profile);
            MessageDigest digest = sha256();
            for (Map.Entry<String, byte[]> file : content.entrySet()) {
                add(digest, file.getKey() + "\0");
                digest.update(file.getValue());
            }
            Files.write(profile.resolve(METADATA), List.of(hex(digest.digest()), row), StandardCharsets.UTF_8);
            Files.move(profile, target, StandardCopyOption.ATOMIC_MOVE);
        } finally {
            removeStage(stage.toFile());
        }
    }

    private static void cleanAfterRestart(File parent) {
        synchronized (INSTALL) {
            Path lock = new File(parent, ".local-profiles.lock").toPath();
            try (FileChannel channel = FileChannel.open(lock, StandardOpenOption.CREATE, StandardOpenOption.WRITE);
                 FileLock lease = channel.tryLock()) {
                if (lease != null) cleanStages(parent);
            } catch (IOException ignored) { /* The next install retries cleanup under the same lock. */ }
        }
    }

    private static void cleanStages(File parent) {
        File[] abandoned = parent.listFiles((dir, name) -> name.startsWith(".profile-import-"));
        if (abandoned != null) for (File old : abandoned) removeStage(old);
    }

    private static void removeStage(File file) {
        File[] children = file.listFiles();
        if (children != null) for (File child : children) removeStage(child);
        file.delete();
    }

    private static Map<String, byte[]> unpack(Path archive, Path profile, String titleId) throws IOException {
        String prefix = titleId + "/";
        Set<String> seen = new HashSet<>();
        Map<String, byte[]> content = new TreeMap<>();
        long remaining = ZIP_LIMIT;
        try (ZipFile zip = new ZipFile(archive.toFile(), StandardCharsets.UTF_8)) {
            if (zip.size() > ENTRY_LIMIT) throw new IOException("The profile ZIP has too many entries.");
            for (ZipEntry item : Collections.list(zip.entries())) {
                String name = item.getName();
                if (!name.startsWith(prefix)) throw new IOException("The ZIP must contain only the " + titleId + " profile folder.");
                String rel = name.substring(prefix.length());
                if (!seen.add(rel)) throw new IOException("The profile ZIP contains a duplicate entry.");
                if (item.isDirectory() && rel.isEmpty() && item.getSize() == 0) continue;
                if (!SHADER_INPUTS.contains(rel) && !OTHER_FILES.contains(rel))
                    throw new IOException("Unsupported file in profile ZIP: " + (rel.length() <= 80 ? rel : rel.substring(0, 80)));
                Path file = profile.resolve(rel);
                long limit = Math.min(Set.of("game.tsv", "readiness.tsv").contains(rel) ? GAME_TSV_LIMIT : FILE_LIMIT, remaining);
                if (item.getSize() > limit) throw new IOException("The profile ZIP exceeds its size limit.");
                CRC32 crc = new CRC32();
                MessageDigest hash = sha256();
                long size;
                try (InputStream in = zip.getInputStream(item); OutputStream out = Files.newOutputStream(file, StandardOpenOption.CREATE_NEW)) {
                    size = copy(in, out, limit, crc, hash, true);
                }
                if (size != item.getSize() || crc.getValue() != item.getCrc())
                    throw new IOException("The profile ZIP is damaged: " + rel);
                validateText(file);
                remaining -= size;
                content.put(rel, hash.digest());
            }
        } catch (ZipException e) {
            throw new IOException("The profile ZIP is damaged or incomplete.", e);
        } catch (IllegalArgumentException e) {
            throw new IOException("The profile ZIP has an invalid file name.", e);
        }
        return content;
    }

    private static long copy(InputStream in, OutputStream out, long limit, CRC32 crc, MessageDigest digest, boolean text) throws IOException {
        byte[] buffer = new byte[1 << 15];
        long size = 0;
        int lineBytes = 0;
        for (int n; (n = in.read(buffer)) != -1; ) {
            size += n;
            if (size > limit) throw new IOException("The profile ZIP exceeds its size limit.");
            if (text) for (int i = 0; i < n; i++) {
                int b = Byte.toUnsignedInt(buffer[i]);
                if (b == '\n' || b == '\r') lineBytes = 0;
                else if ((b < 0x20 && b != '\t') || ++lineBytes > LINE_LIMIT)
                    throw new IOException("The profile ZIP contains a binary file or a line that is too long.");
            }
            if (crc != null) crc.update(buffer, 0, n);
            if (digest != null) digest.update(buffer, 0, n);
            out.write(buffer, 0, n);
        }
        return size;
    }

    private static void validateText(Path file) throws IOException {
        try (BufferedReader in = Files.newBufferedReader(file, StandardCharsets.UTF_8)) {
            char[] chars = new char[8192];
            while (in.read(chars) != -1) { /* The reader rejects invalid UTF-8. */ }
        } catch (java.nio.charset.CharacterCodingException e) {
            throw new IOException(file.getFileName() + " must be UTF-8 text.", e);
        }
    }

    private static String launcherRow(Path profile, String titleId, Set<String> files) throws IOException {
        if (!files.contains("game.tsv") || !files.contains("shader_map.tsv"))
            throw new IOException("The profile ZIP needs game.tsv and shader_map.tsv.");
        List<String[]> rows = gameRows(profile.resolve("game.tsv"));
        if (!one(rows, "title_id", true).equals(titleId)) throw new IOException("The profile is for a different title ID.");
        if (!one(rows, "program_id", true).equals(titleId)) throw new IOException("The profile program ID does not match the selected game.");
        String name = one(rows, "name", true);
        if (name.getBytes(StandardCharsets.UTF_8).length >= 128) throw invalid("name");
        Set<String> modules = new HashSet<>();
        for (String mod : words(one(rows, "modules", true))) {
            if (!MODULE.matcher(mod).matches() || mod.length() > 31 || !modules.add(mod)) throw invalid("modules");
        }
        if (!modules.contains("main") || modules.size() > 8) throw invalid("modules");
        validateRuntime(rows);
        String marker = one(rows, "romfs_marker", false);
        if (!contains(rows, "romfs_marker") || marker.getBytes(StandardCharsets.UTF_8).length >= 192
                || !marker.isEmpty() && !relativePath(marker)) throw invalid("romfs_marker");
        String note = one(rows, "shader_note", true);
        String groups = one(rows, "shader_groups", false);
        for (String group : words(groups)) if (!group.matches("[^=]+=[A-Za-z0-9_-]{1,64}")) throw invalid("shader_groups");
        String buildRows = builds(rows, modules);

        List<String> checks = new ArrayList<>();
        for (String[] row : rows) if (row[0].equals("romfs_check")) {
            if (row.length != 4 || !relativePath(row[1]) || !row[2].matches("[1-9][0-9]{0,7}") || row[3].isEmpty()
                    || String.join("", row).matches(".*[|;].*")) throw invalid("romfs_check");
            checks.add(String.join("|", Arrays.copyOfRange(row, 1, row.length)));
        }
        int shaders = shaderCount(profile);
        if (shaders != 0) {
            if (!files.containsAll(List.of("shader_facts.tsv", "shader_pairs.tsv")))
                throw new IOException("The profile ZIP needs shader_facts.tsv and shader_pairs.tsv for its NVN shaders.");
            if (!contains(rows, "shader_groups")) throw invalid("shader_groups");
        } else if (!note.toLowerCase(Locale.ROOT).contains("no nvn shaders")
                && !files.contains("vk_capture.tsv") && !files.contains("gl_capture.tsv"))
            throw new IOException("No shader keys were found in shader_map.tsv.");
        String[] launcher = new String[44];   // Profile.parse and build.gradle's NX_PROFILES columns.
        Arrays.fill(launcher, "");
        launcher[0] = titleId;
        launcher[1] = name;
        launcher[2] = Integer.toString(shaders);
        launcher[3] = shaderInputs(profile, rows);
        launcher[4] = buildRows;
        launcher[10] = String.join(";", checks);
        launcher[11] = one(rows, "gpu_timestamps", false);
        launcher[12] = one(rows, "android_window", false);
        launcher[15] = one(rows, "fps_limit", false);
        launcher[17] = flag(rows, "fps_limit_present");
        launcher[27] = one(rows, "link_play", false);
        launcher[29] = one(rows, "time_of_day", false);
        launcher[31] = one(rows, "fps_limit_max", false);
        launcher[34] = one(rows, "fps_limit_min", false);
        launcher[35] = one(rows, "fps_modes", false);
        launcher[38] = flag(rows, "fps_owned_default");
        launcher[41] = one(rows, "fps_target", false);
        launcher[43] = flag(rows, "thermal_cap");
        readiness(profile.resolve("readiness.tsv"), launcher);
        return String.join("\t", launcher);
    }

    /** Primary validation for the data keys serialized by game.py header and gen_runtime_profile.py. */
    private static void validateRuntime(List<String[]> rows) throws IOException {
        long pool = memoryNumber(one(rows, "app_pool", true), "app_pool");
        if (pool == 0) throw invalid("app_pool");
        for (String key : List.of("mem_reserve", "mem_alias", "mem_stack"))
            if (memoryNumber(one(rows, key, true), key) == 0) throw invalid(key);
        for (String key : List.of("mem_used", "sys_resource", "stdalloc_cap"))
            if (contains(rows, key)) memoryNumber(one(rows, key, true), key);

        for (String key : List.of("mem_map_limit", "present_snap", "pso_mtl4", "enc_thread", "alloc_big_align",
                "fps_hold", "tex_flush_upload", "render_cond", "tex_dirty_upload", "tex_soft", "event_wait", "occlusion_split_pass",
                "tex_dyn_slots", "vconv_range")) checkSetting(rows, key, "on", "off");
        checkSetting(rows, "core_preempt", "on", "off", "lock");
        checkSetting(rows, "present_interval", "game", "display");
        checkSetting(rows, "shared_font", "bfttf", "ttf");
        checkSetting(rows, "op_mode", "console", "handheld");
        checkSetting(rows, "perf_mode", "follow", "boost");
        checkSetting(rows, "pad_layout", "simple", "full", "touch");
        checkSetting(rows, "av1_decoder", "hardware", "dav1d");
        checkSetting(rows, "gpu_timestamps", "submission", "segment");
        checkSetting(rows, "draw_barriers", "full", "game");
        checkSetting(rows, "depth_mode", "gl", "zero");
        checkSetting(rows, "android_window", "1920x1080", "original", "1280x720");
        checkSetting(rows, "fps_target", "0", "30", "60");
        checkSetting(rows, "fps_limit_max", "60", "90", "120");
        checkSetting(rows, "fps_limit_min", "20", "30");
        for (String key : List.of("link_play", "time_of_day", "fps_limit_present", "fps_owned_default", "thermal_cap"))
            checkSetting(rows, key, "1");
        checkInteger(rows, "fps_limit", 10, 60);
        checkInteger(rows, "low_ram_place_part_mb", 16, 65536);
        checkInteger(rows, "low_ram_img_cache_max_mb", 512, 65536);
        checkInteger(rows, "low_ram_app_pool_mb", 1024, (pool >> 20) - 1);
        checkInteger(rows, "place_join_mb", 64, 2048);
        checkInteger(rows, "ue_texture_pool", 1, 0xffffffffL);
        checkPattern(rows, "ue_fps_cvar", "[A-Za-z][A-Za-z0-9_.]{0,30}");
        checkPattern(rows, "device_api", "[0-9]{1,4}\\.[0-9]{1,4}");
        checkPattern(rows, "capture_keys", "[A-Za-z0-9:+~*/.,-]{1,256}");

        String modes = one(rows, "fps_modes", false);
        if (!modes.isEmpty() && (!modes.matches("(?:20,)?(?:30,)?(?:40,)?(?:45,)?60(?:,90)?(?:,120)?")))
            throw invalid("fps_modes");
        if (one(rows, "tex_dirty_upload", false).equals("on") && !one(rows, "tex_flush_upload", false).equals("on"))
            throw invalid("tex_dirty_upload");
        String[] skip = one(rows, "shader_key_skip", false).split("\\+", -1);
        if (contains(rows, "shader_key_skip")) {
            if (skip.length != 2) throw invalid("shader_key_skip");
            long offset = memoryNumber(skip[0], "shader_key_skip");
            long count = memoryNumber(skip[1], "shader_key_skip");
            if (offset < 0x30 || count == 0 || offset + count > 0x880 || offset < 0x760 && offset + count > 0x700)
                throw invalid("shader_key_skip");
        }
        int lanes = 0;
        for (String[] row : rows) if (row[0].equals("subgroup_one_lane")) {
            if (row.length != 2 || !SHADER_KEY.matcher(row[1]).matches() || ++lanes > 16) throw invalid("subgroup_one_lane");
        }
        String[] gpus = words(one(rows, "pso_gpu", false));
        if (gpus.length > 4) throw invalid("pso_gpu");
        for (String gpu : gpus)
            if (gpu.equals("none") || !gpu.matches("(?:applegpu_)?[A-Za-z0-9]+")) throw invalid("pso_gpu");
    }

    private static long memoryNumber(String value, String key) throws IOException {
        if (value.matches("0[xX][0-9a-fA-F]{1,12}")) return Long.parseLong(value.substring(2), 16);
        if (value.matches("0|[1-9][0-9]{0,13}")) return Long.parseLong(value);
        throw invalid(key);
    }

    private static void checkSetting(List<String[]> rows, String key, String... allowed) throws IOException {
        if (contains(rows, key) && !Arrays.asList(allowed).contains(one(rows, key, true))) throw invalid(key);
    }

    private static void checkPattern(List<String[]> rows, String key, String pattern) throws IOException {
        if (contains(rows, key) && !one(rows, key, true).matches(pattern)) throw invalid(key);
    }

    private static void checkInteger(List<String[]> rows, String key, long min, long max) throws IOException {
        if (!contains(rows, key)) return;
        String text = one(rows, key, true);
        if (!text.matches("[0-9]{1,10}")) throw invalid(key);
        long value = Long.parseLong(text);
        if (value != 0 && (value < min || value > max)) throw invalid(key);
    }

    private static List<String[]> gameRows(Path file) throws IOException {
        List<String[]> rows = new ArrayList<>();
        for (String line : Files.readAllLines(file, StandardCharsets.UTF_8)) {
            if (line.indexOf('\u0085') >= 0 || line.indexOf('\u2028') >= 0 || line.indexOf('\u2029') >= 0) throw invalid("game.tsv");
            String trimmed = RuntimeShaderMap.stripGameCell(line);
            if (trimmed.isEmpty() || trimmed.startsWith("#")) continue;
            String[] cells = RuntimeShaderMap.gameCells(line);
            if (cells.length < 2 || !cells[0].matches("[a-z][a-z0-9_]*")) throw invalid("game.tsv");
            if (!GAME_KEYS.contains(cells[0])) throw new IOException("Unsupported setting in profile ZIP: " + cells[0]);
            rows.add(cells);
        }
        return rows;
    }

    private static String one(List<String[]> rows, String key, boolean required) throws IOException {
        String found = null;
        for (String[] row : rows) if (row[0].equals(key)) {
            if (found != null || row.length != 2) throw invalid(key);
            found = row[1];
        }
        if (required && (found == null || found.isEmpty())) throw invalid(key);
        return found == null ? "" : found;
    }

    private static IOException invalid(String key) { return new IOException("Missing or invalid " + key + " in the game profile."); }

    private static String[] words(String value) { return value.isEmpty() ? new String[0] : value.split("[\\s\\p{Z}]+"); }

    private static String flag(List<String[]> rows, String key) {
        return contains(rows, key) ? "1" : "";
    }

    private static boolean contains(List<String[]> rows, String key) { return rows.stream().anyMatch(row -> row[0].equals(key)); }

    private static boolean relativePath(String path) {
        if (path.contains("\\") || path.contains(":")) return false;
        for (String part : path.split("/", -1)) if (part.isEmpty() || part.equals(".") || part.equals("..")) return false;
        return true;
    }

    private static String builds(List<String[]> rows, Set<String> modules) throws IOException {
        Map<String, String> byVersion = new LinkedHashMap<>();
        Set<String> covered = new HashSet<>();
        for (String[] row : rows) {
            if (!row[0].equals("build")) continue;
            if (row.length < 4 || !row[1].matches("v(?:0|[1-9][0-9]{0,9})")
                    || Long.parseLong(row[1].substring(1)) > 0xffffffffL
                    || row[2].isEmpty() || row[2].getBytes(StandardCharsets.UTF_8).length >= 16) throw invalid("build");
            Map<String, String> ids = new LinkedHashMap<>();
            for (int i = 3; i < row.length; i++) {
                String[] pair = row[i].split("=", -1);
                if (pair.length != 2 || !modules.contains(pair[0]) || !BUILD_ID.matcher(pair[1]).matches()
                        || ids.putIfAbsent(pair[0], pair[1].toLowerCase(Locale.ROOT)) != null) throw invalid("build");
            }
            if (!ids.containsKey("main")) throw invalid("build");
            covered.addAll(ids.keySet());
            StringBuilder value = new StringBuilder(row[1].substring(1));
            if (row[2].matches("[0-9]+(?:\\.[0-9]+)+")) value.append(" @").append(row[2]);
            ids.forEach((m, id) -> value.append(' ').append(m).append('=').append(id));
            if (byVersion.putIfAbsent(row[1], value.toString()) != null) throw invalid("build");
        }
        if (byVersion.isEmpty() || byVersion.size() > 16 || !covered.containsAll(modules)) throw invalid("build");
        if (!byVersion.containsKey(one(rows, "package", true))) throw invalid("package");
        for (String version : words(one(rows, "shader_versions", false)))
            if (!byVersion.containsKey(version)) throw invalid("shader_versions");
        Set<String> android = new HashSet<>();
        for (String[] row : rows) if (row[0].equals("android_builds"))
            for (int i = 1; i < row.length; i++) Collections.addAll(android, words(row[i]));
        if (!byVersion.keySet().containsAll(android)) throw invalid("android_builds");
        if (!android.isEmpty()) byVersion.keySet().retainAll(android);
        return String.join(";", byVersion.values());
    }

    private static int shaderCount(Path profile) throws IOException {
        Set<String> all = new HashSet<>();
        try (BufferedReader in = Files.newBufferedReader(profile.resolve("shader_map.tsv"), StandardCharsets.UTF_8)) {
            for (String line; (line = in.readLine()) != null; ) {
                if (line.trim().isEmpty() || line.startsWith("#") || line.startsWith("package\t")) continue;
                String[] c = line.split("\t", 6);
                if (c.length != 5 || !c[0].matches("[A-Za-z0-9_.-]+\\.bin") || !c[1].matches("[0-9]{1,9}")
                        || !c[2].matches("[a-z_]+") || !SHADER_KEY.matcher(c[3]).matches() || c[4].isEmpty()) throw invalid("shader_map.tsv");
                if (!all.add(c[3])) throw new IOException("Duplicate shader key in shader_map.tsv: " + c[3]);
                if (all.size() > 300_000) throw new IOException("The profile has more than 300,000 shader keys.");
            }
        }
        Path selection = profile.resolve("shader_seen.tsv");
        if (!Files.isRegularFile(selection)) return all.size();
        Set<String> selected = new HashSet<>();
        try (BufferedReader in = Files.newBufferedReader(selection, StandardCharsets.UTF_8)) {
            for (String line; (line = in.readLine()) != null; ) {
                if (line.trim().isEmpty() || line.startsWith("#")) continue;
                String key = line.split("\\s+", 2)[0];
                if (!SHADER_KEY.matcher(key).matches()) throw invalid("shader_seen.tsv");
                if (all.contains(key)) selected.add(key);
            }
        }
        if (selected.isEmpty()) throw invalid("shader_seen.tsv");
        Set<String> keys = new HashSet<>(selected);
        for (String name : List.of("shader_pairs.tsv", "pso_pairs.tsv")) {
            Path table = profile.resolve(name);
            if (!Files.isRegularFile(table)) continue;
            try (BufferedReader in = Files.newBufferedReader(table, StandardCharsets.UTF_8)) {
                for (String line; (line = in.readLine()) != null; ) {
                    String[] c = words(line.trim());
                    if (c.length == 2 && selected.contains(c[0]) && all.contains(c[1])) keys.add(c[1]);
                }
            }
        }
        return keys.size();
    }

    private static void readiness(Path table, String[] launcher) throws IOException {
        if (!Files.isRegularFile(table)) return;
        List<String> requirements = new ArrayList<>();
        try (BufferedReader in = Files.newBufferedReader(table, StandardCharsets.UTF_8)) {
            for (String line; (line = in.readLine()) != null; ) {
                if (line.trim().isEmpty() || line.startsWith("#")) continue;
                String[] c = line.split("\t", 4);
                if (c.length == 2 && c[0].equals("status") && Set.of("playable", "bring-up").contains(c[1])) {
                    launcher[6] = c[1];
                } else if (c.length == 4 && Set.of("required", "degraded").contains(c[0])
                        && c[1].matches("[A-Za-z][A-Za-z0-9_.]*")
                        && c[2].matches("0[xX][0-9A-Fa-f]+|[0-9]+(?:\\.[0-9]+)*") && !c[3].trim().isEmpty()) {
                    requirements.add(c[0] + "|" + c[1] + "|" + c[2] + "|" + c[3].replace('\t', ' ').replace(';', ',').replace('|', ','));
                } else {
                    throw invalid("readiness.tsv");
                }
            }
        }
        launcher[5] = String.join(";", requirements);
    }

    private static String shaderInputs(Path profile, List<String[]> rows) throws IOException {
        MessageDigest digest = sha256();
        byte[] buffer = new byte[1 << 15];
        for (String table : SHADER_INPUTS) {
            add(digest, "game/" + table + "\0");
            Path file = profile.resolve(table);
            if (Files.isRegularFile(file)) {
                try (InputStream in = Files.newInputStream(file)) {
                    for (int n; (n = in.read(buffer)) != -1; ) digest.update(buffer, 0, n);
                }
            } else {
                add(digest, "missing");
            }
            digest.update((byte) 0);
        }
        for (String[] row : rows) if (row[0].startsWith("nvn_") || row[0].startsWith("shader_"))
            add(digest, String.join("\t", row) + "\n");
        return hex(digest.digest()).substring(0, 12);
    }

    private static MessageDigest sha256() {
        try { return MessageDigest.getInstance("SHA-256"); }
        catch (NoSuchAlgorithmException e) { throw new AssertionError(e); }
    }

    private static void add(MessageDigest digest, String value) { digest.update(value.getBytes(StandardCharsets.UTF_8)); }

    private static String hex(byte[] bytes) {
        final String digits = "0123456789abcdef";
        StringBuilder text = new StringBuilder(bytes.length * 2);
        for (byte b : bytes) text.append(digits.charAt((b & 0xf0) >>> 4)).append(digits.charAt(b & 0xf));
        return text.toString();
    }
}
