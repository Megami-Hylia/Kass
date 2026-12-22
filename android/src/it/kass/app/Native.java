package it.kass.app;

/** The Kass core (Rust, libkass.so): the same library, API and imports as Kass for Windows. */
final class Native {
    /** Starts the core on 127.0.0.1:8765; returns null when ready, otherwise the message for the user. */
    static native String start(String local, String www, String ffmpeg, String ffprobe, String[] ytdlp, String[] env);
}
