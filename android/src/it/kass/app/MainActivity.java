package it.kass.app;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.graphics.Color;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.WindowInsets;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;

/** The same Kass interface as on the PC, served by the Rust core inside this app. */
public class MainActivity extends Activity {
    static final int BACKGROUND = Color.rgb(16, 12, 23);
    static volatile MainActivity live;
    /** Closes the topmost thing (menu, dialog, queue, page); false when already on the home page. */
    static final String BACK = "(()=>{const c=s=>{const e=document.querySelector(s);if(e)e.click();return !!e};"
        + "if(document.querySelector('.dropdown,.track-volume-panel')){document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));return true}"
        + "return c('dialog[open] .modal-heading .icon-button')||c('[aria-label=\"Chiudi coda\"]')||c('.back-button')||c('.mobile-nav button:first-child:not(.active)')})()";
    WebView web;
    ValueCallback<Uri[]> chooser;

    @Override
    public void onCreate(Bundle state) {
        super.onCreate(state);
        live = this;
        // Sideways a phone would get the desktop layout in a 360px high window; tablets can rotate.
        if (getResources().getConfiguration().smallestScreenWidthDp < 600) setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_PORTRAIT);
        getWindow().setStatusBarColor(BACKGROUND);
        getWindow().setNavigationBarColor(BACKGROUND);
        web = new WebView(this);
        web.setBackgroundColor(BACKGROUND);
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(false);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri uri = request.getUrl();
                if ("127.0.0.1".equals(uri.getHost())) return false;
                try { startActivity(new Intent(Intent.ACTION_VIEW, uri)); } catch (Exception ignored) { }
                return true;
            }
        });
        web.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> callback, FileChooserParams params) {
                if (chooser != null) chooser.onReceiveValue(null);
                chooser = callback;
                try {
                    startActivityForResult(params.createIntent(), 7);
                    return true;
                } catch (Exception e) {
                    chooser = null;
                    return false;
                }
            }
        });
        safeLayout();
        web.loadDataWithBaseURL(null, page("Preparo la tua musica", "Avvio la libreria e il motore audio"), "text/html", "utf-8", null);
        startForegroundService(new Intent(this, KassService.class));
        new Thread(() -> {
            String error = KassService.ready(getApplicationContext());
            runOnUiThread(() -> {
                if (error == null) web.loadUrl("http://127.0.0.1:" + KassService.PORT + "/");
                else web.loadDataWithBaseURL(null, page("Kass non può aprirsi", error), "text/html", "utf-8", null);
            });
        }, "kass-start").start();
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission("android.permission.POST_NOTIFICATIONS") != 0)
            requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 42);
    }

    /** The page starts below the status bar and above the navigation bar, also with screen cutouts. */
    void safeLayout() {
        FrameLayout frame = new FrameLayout(this);
        frame.setBackgroundColor(BACKGROUND);
        frame.addView(web, new FrameLayout.LayoutParams(-1, -1));
        if (Build.VERSION.SDK_INT >= 30) getWindow().setDecorFitsSystemWindows(false);
        else getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        frame.setOnApplyWindowInsetsListener((v, insets) -> {
            int left, top, right, bottom;
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets safe = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                left = safe.left; top = safe.top; right = safe.right; bottom = safe.bottom;
            } else {
                left = insets.getSystemWindowInsetLeft(); top = insets.getSystemWindowInsetTop();
                right = insets.getSystemWindowInsetRight(); bottom = insets.getSystemWindowInsetBottom();
                if (Build.VERSION.SDK_INT >= 28 && insets.getDisplayCutout() != null) {
                    android.view.DisplayCutout cut = insets.getDisplayCutout();
                    left = Math.max(left, cut.getSafeInsetLeft()); top = Math.max(top, cut.getSafeInsetTop());
                    right = Math.max(right, cut.getSafeInsetRight()); bottom = Math.max(bottom, cut.getSafeInsetBottom());
                }
            }
            frame.setPadding(left, top, right, bottom);
            return insets;
        });
        setContentView(frame);
        frame.requestApplyInsets();
    }

    static String page(String title, String text) {
        String esc = text.replace("&", "&amp;").replace("<", "&lt;");
        return "<!doctype html><html lang=it><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>"
            + "<style>html,body{margin:0;height:100%;background:#100c17;color:#f3eef8;font:16px sans-serif}"
            + "main{height:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center;padding:0 32px}"
            + "h1{font-size:20px;margin:0 0 12px}p{opacity:.85;margin:0}</style><main><h1>" + title + "</h1><p>" + esc + "</p></main></html>";
    }

    /** Runs a script in the interface (notification and headset buttons). */
    static void js(String code) {
        MainActivity a = live;
        if (a != null) a.runOnUiThread(() -> { if (a.web != null) a.web.evaluateJavascript(code, null); });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == 7 && chooser != null) {
            chooser.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(result, data));
            chooser = null;
        }
    }

    @Override
    public void onBackPressed() {
        // On the home page Back never closes Kass: the music keeps playing, like going to the home screen.
        web.evaluateJavascript(BACK, handled -> { if (!"true".equals(handled)) moveTaskToBack(true); });
    }

    @Override
    protected void onDestroy() {
        if (live == this) live = null;
        web.destroy();
        super.onDestroy();
    }
}
