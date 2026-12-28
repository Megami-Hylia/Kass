package it.kass.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.content.res.AssetManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import org.json.JSONObject;

/** Keeps Kass alive in the background (music, imports) and shows the player controls in the notification. */
public class KassService extends Service {
    static final int PORT = 8765;
    static final String TOGGLE = "(()=>{const a=document.querySelector('audio');if(a&&a.src){a.paused?a.play():a.pause()}})()";
    static final String PLAY = "(()=>{const a=document.querySelector('audio');if(a&&a.src)a.play()})()";
    static final String PAUSE = "document.querySelectorAll('audio').forEach(a=>a.pause())";
    private static boolean started;
    private static String failure;
    MediaSession session;
    PowerManager.WakeLock wake;
    volatile boolean running = true;
    String shown = "";
    boolean playing;
    String coverUrl = "";
    Bitmap cover;

    /** Starts the Rust core once per process; null when it is ready, otherwise the message for the user. */
    static synchronized String ready(Context c) {
        if (started) return failure;
        started = true;
        try {
            AudioRuntime runtime = new AudioRuntime(c);
            runtime.init();
            File www = new File(c.getFilesDir(), "www");
            String version = String.valueOf(c.getPackageManager().getPackageInfo(c.getPackageName(), 0).lastUpdateTime);
            File marker = new File(www, ".version");
            if (!marker.exists() || !version.equals(new String(java.nio.file.Files.readAllBytes(marker.toPath()), StandardCharsets.UTF_8))) {
                copyAssets(c.getAssets(), "www", www);
                java.nio.file.Files.write(marker.toPath(), version.getBytes(StandardCharsets.UTF_8));
            }
            System.loadLibrary("kass");
            failure = Native.start(new File(c.getFilesDir(), "kass").getPath(), www.getPath(), runtime.ffmpeg(), runtime.ffprobe(), runtime.ytdlp(), runtime.environment());
        } catch (Throwable t) {
            failure = "Kass non può avviarsi: " + t.getMessage();
        }
        return failure;
    }

    static void copyAssets(AssetManager assets, String from, File to) throws Exception {
        String[] names = assets.list(from);
        if (names != null && names.length > 0) {
            to.mkdirs();
            for (String name : names) copyAssets(assets, from + "/" + name, new File(to, name));
            return;
        }
        try (InputStream in = assets.open(from); OutputStream out = new FileOutputStream(to)) {
            AudioRuntime.copy(in, out);
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        getSystemService(NotificationManager.class).createNotificationChannel(new NotificationChannel("music", "Riproduzione Kass", NotificationManager.IMPORTANCE_LOW));
        session = new MediaSession(this, "Kass");
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay() { MainActivity.js(PLAY); }
            @Override public void onPause() { MainActivity.js(PAUSE); }
            @Override public void onSkipToNext() { MainActivity.js(click("Brano successivo")); }
            @Override public void onSkipToPrevious() { MainActivity.js(click("Brano precedente")); }
        });
        session.setActive(true);
        wake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Kass:music");
        wake.setReferenceCounted(false);
        if (Build.VERSION.SDK_INT >= 29) startForeground(1, notification("Kass", "La tua musica"), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        else startForeground(1, notification("Kass", "La tua musica"));
        new Thread(this::watch, "kass-now-playing").start();
    }

    static String click(String label) {
        return "(()=>{const b=[...document.querySelectorAll('[aria-label=\"" + label + "\"]')].find(e=>e.offsetParent!==null)||document.querySelector('[aria-label=\"" + label + "\"]');b&&b.click()})()";
    }

    /** Reads what is playing from the core, like the OBS widget does, and mirrors it in the notification. */
    void watch() {
        while (running) {
            try {
                HttpURLConnection c = (HttpURLConnection) new URL("http://127.0.0.1:" + PORT + "/api/now-playing").openConnection();
                c.setConnectTimeout(2000);
                c.setReadTimeout(2000);
                java.io.ByteArrayOutputStream body = new java.io.ByteArrayOutputStream();
                try (InputStream in = c.getInputStream()) { AudioRuntime.copy(in, body); }
                JSONObject now = new JSONObject(body.toString("UTF-8"));
                boolean isPlaying = now.optBoolean("playing");
                String title = now.optString("title", "Kass"), artist = now.optString("artist", "");
                String key = title + "\n" + artist + "\n" + isPlaying;
                if (!key.equals(shown)) {
                    shown = key;
                    loadCover(now.optString("image"));
                    playing = isPlaying;
                    if (isPlaying) wake.acquire(); else wake.release();
                    session.setMetadata(new MediaMetadata.Builder().putString(MediaMetadata.METADATA_KEY_TITLE, title)
                        .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
                        .putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, cover).putLong(MediaMetadata.METADATA_KEY_DURATION, now.optLong("duration_ms")).build());
                    session.setPlaybackState(new PlaybackState.Builder()
                        .setActions(PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_SKIP_TO_NEXT | PlaybackState.ACTION_SKIP_TO_PREVIOUS)
                        .setState(isPlaying ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED, now.optLong("progress_ms"), isPlaying ? 1 : 0).build());
                    getSystemService(NotificationManager.class).notify(1, notification(title, artist));
                }
            } catch (Exception ignored) {
                // the core is still starting
            }
            try { Thread.sleep(1000); } catch (InterruptedException e) { return; }
        }
    }

    /** Fetches the cover only when the song changes; without a network the notification simply has no picture. */
    void loadCover(String image) {
        if (image.equals(coverUrl)) return;
        coverUrl = image;
        cover = null;
        try {
            HttpURLConnection c = (HttpURLConnection) new URL(image.startsWith("/") ? "http://127.0.0.1:" + PORT + image : image).openConnection();
            c.setConnectTimeout(2000);
            c.setReadTimeout(3000);
            try (InputStream in = c.getInputStream()) { cover = BitmapFactory.decodeStream(in); }
            // Large pictures would exceed what a notification may carry.
            if (cover != null && Math.max(cover.getWidth(), cover.getHeight()) > 512) {
                float k = 512f / Math.max(cover.getWidth(), cover.getHeight());
                cover = Bitmap.createScaledBitmap(cover, Math.max(1, Math.round(cover.getWidth() * k)), Math.max(1, Math.round(cover.getHeight() * k)), true);
            }
        } catch (Exception ignored) {
            // no picture
        }
    }

    PendingIntent action(String name) {
        return PendingIntent.getService(this, name.hashCode(), new Intent(this, KassService.class).putExtra("action", name), PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    Notification notification(String title, String text) {
        PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, "music").setSmallIcon(R.drawable.notification).setLargeIcon(cover).setContentTitle(title).setContentText(text)
            .setContentIntent(open).setOngoing(true).setVisibility(Notification.VISIBILITY_PUBLIC)
            .addAction(new Notification.Action.Builder(android.R.drawable.ic_media_previous, "Precedente", action("previous")).build())
            .addAction(new Notification.Action.Builder(playing ? android.R.drawable.ic_media_pause : android.R.drawable.ic_media_play, playing ? "Pausa" : "Riproduci", action("toggle")).build())
            .addAction(new Notification.Action.Builder(android.R.drawable.ic_media_next, "Successivo", action("next")).build())
            .setStyle(new Notification.MediaStyle().setMediaSession(session.getSessionToken()).setShowActionsInCompactView(0, 1, 2)).build();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        String name = intent == null ? null : intent.getStringExtra("action");
        if ("toggle".equals(name)) MainActivity.js(TOGGLE);
        else if ("next".equals(name)) MainActivity.js(click("Brano successivo"));
        else if ("previous".equals(name)) MainActivity.js(click("Brano precedente"));
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent root) {
        // Swiping Kass away from the recent apps closes it, music included; the session is saved by the page.
        MainActivity.js(PAUSE + ";window.dispatchEvent(new Event('pagehide'))");
        running = false;
        stopSelf();
        new android.os.Handler(getMainLooper()).postDelayed(() -> android.os.Process.killProcess(android.os.Process.myPid()), 800);
    }

    @Override
    public void onDestroy() {
        running = false;
        if (wake.isHeld()) wake.release();
        session.release();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) { return null; }
}
