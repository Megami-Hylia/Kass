package it.kass.app;

import android.content.Context;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;

/** Python, FFmpeg and QuickJS for Android (from youtubedl-android), unpacked once into the app's private folder. */
final class AudioRuntime {
    final Context context;
    final File bin, base, python, ffmpeg, yt;

    AudioRuntime(Context c) {
        context = c;
        bin = new File(c.getApplicationInfo().nativeLibraryDir);
        base = new File(c.getNoBackupFilesDir(), "audio-tools-v2");
        python = new File(base, "python");
        ffmpeg = new File(base, "ffmpeg");
        yt = new File(base, "yt-dlp");
    }

    synchronized void init() throws Exception {
        if (!new File(bin, "libpython.so").exists()) throw new IOException("Processore Android non supportato");
        base.mkdirs();
        unpack(new File(bin, "libpython.zip.so"), python);
        unpack(new File(bin, "libffmpeg.zip.so"), ffmpeg);
        // yt-dlp is replaced at every app update, so a new APK also brings a new yt-dlp.
        String version = String.valueOf(context.getPackageManager().getPackageInfo(context.getPackageName(), 0).lastUpdateTime);
        File marker = new File(base, "yt-dlp.version");
        if (!yt.exists() || !marker.exists() || !version.equals(new String(java.nio.file.Files.readAllBytes(marker.toPath()), "UTF-8"))) {
            try (InputStream in = context.getAssets().open("yt-dlp"); OutputStream out = new FileOutputStream(yt)) { copy(in, out); }
            java.nio.file.Files.write(marker.toPath(), version.getBytes("UTF-8"));
        }
    }

    String ffmpeg() { return new File(bin, "libffmpeg.so").getPath(); }

    String ffprobe() { return new File(bin, "libffprobe.so").getPath(); }

    String[] ytdlp() {
        return new String[]{new File(bin, "libpython.so").getPath(), yt.getPath(), "--js-runtimes", "quickjs:" + new File(bin, "libqjs.so").getPath(), "--ffmpeg-location", ffmpeg()};
    }

    String[] environment() {
        List<String> env = new ArrayList<>();
        env.add("LD_LIBRARY_PATH=" + python.getPath() + "/usr/lib:" + ffmpeg.getPath() + "/usr/lib:" + bin.getPath());
        env.add("PYTHONHOME=" + python.getPath() + "/usr");
        env.add("HOME=" + python.getPath() + "/usr");
        env.add("SSL_CERT_FILE=" + python.getPath() + "/usr/etc/tls/cert.pem");
        env.add("TMPDIR=" + context.getCacheDir().getPath());
        env.add("PATH=" + System.getenv("PATH") + ":" + bin.getPath());
        return env.toArray(new String[0]);
    }

    static void copy(InputStream in, OutputStream out) throws IOException {
        byte[] b = new byte[65536];
        int n;
        while ((n = in.read(b)) != -1) out.write(b, 0, n);
    }

    static void unpack(File archive, File dir) throws Exception {
        File marker = new File(dir, ".ready");
        String version = String.valueOf(archive.length());
        if (marker.exists() && new String(java.nio.file.Files.readAllBytes(marker.toPath()), "UTF-8").equals(version)) return;
        dir.mkdirs();
        String root = dir.getCanonicalPath() + File.separator;
        try (ZipInputStream zip = new ZipInputStream(new FileInputStream(archive))) {
            ZipEntry e;
            while ((e = zip.getNextEntry()) != null) {
                File target = new File(dir, e.getName());
                if (!target.getCanonicalPath().startsWith(root)) throw new IOException("Archivio non valido");
                if (e.isDirectory()) { target.mkdirs(); continue; }
                target.getParentFile().mkdirs();
                target.delete();
                try (FileOutputStream out = new FileOutputStream(target)) { copy(zip, out); }
            }
        }
        // The archives keep their symbolic links in an index added by Kass.
        File linksFile = new File(dir, ".kass-links.json");
        if (linksFile.exists()) {
            org.json.JSONObject links = new org.json.JSONObject(new String(java.nio.file.Files.readAllBytes(linksFile.toPath()), "UTF-8"));
            Iterator<String> names = links.keys();
            while (names.hasNext()) {
                String name = names.next(), destination = links.getString(name);
                File alias = new File(dir, name);
                File resolved = new File(alias.getParentFile(), destination);
                if (!alias.getCanonicalPath().startsWith(root) || !resolved.getCanonicalPath().startsWith(root)) throw new IOException("Collegamento non valido");
                alias.delete();
                android.system.Os.symlink(destination, alias.getPath());
            }
        }
        java.nio.file.Files.write(marker.toPath(), version.getBytes("UTF-8"));
    }
}
