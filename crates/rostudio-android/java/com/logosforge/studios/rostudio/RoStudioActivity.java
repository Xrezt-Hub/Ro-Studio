package com.logosforge.studios.rostudio;

import android.Manifest;
import android.app.ActivityManager;
import android.app.ApplicationExitInfo;
import android.app.NativeActivity;
import android.content.ContentValues;
import android.provider.MediaStore;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.nio.charset.StandardCharsets;
import java.util.List;
import android.app.PendingIntent;
import android.content.ClipData;
import android.content.ComponentCallbacks2;
import android.content.ContentResolver;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.database.Cursor;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.Uri;
import android.os.SystemClock;
import android.provider.OpenableColumns;
import android.provider.Settings;
import android.webkit.MimeTypeMap;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.view.Display;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.hardware.input.InputManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.ExtractedText;
import android.view.inputmethod.ExtractedTextRequest;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;
import android.annotation.TargetApi;
import android.app.assist.AssistContent;
import android.graphics.Rect;
import android.util.SparseArray;
import android.view.ViewStructure;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import java.util.HashSet;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Custom NativeActivity subclass that exposes a real Android InputConnection
 * directly to RoStudio's syntax-highlighted egui Script Editor (and other text
 * fields) with zero visible overlay views.
 *
 * This lets Gboard / Samsung Keyboard / SwiftKey deliver clipboard pastes,
 * swipe typing, smart backspace, and spacebar cursor sliding straight into
 * RoStudio's real editor buffer.
 */
public class RoStudioActivity extends NativeActivity {
    private static final int REQ_UNKNOWN_SOURCES = 4107;
    private static final int REQ_STORAGE_PERMISSION = 4108;
    private static final int REQ_SAF_CREATE_DOC = 0x5253;
    private static final int REQ_SAF_OPEN_DOC = 0x5254;
    private static final String PREFS_NAME = "rostudio_prefs";
    private static final String PREF_STORAGE_PROMPTED = "storage_perm_prompted_v1";
    private static final String ACTION_INSTALL_COMMIT = "com.logosforge.studios.rostudio.ACTION_INSTALL_COMMIT";
    private ImeProxyView imeView;
    private String pendingInstallApkPath = null;
    private BroadcastReceiver installReceiver = null;
    private boolean imeListenerInstalled = false;
    private boolean storagePromptScheduled = false;
    private final java.util.HashSet<Integer> activeShortcutKeys = new java.util.HashSet<Integer>();
    private View captureView = null;
    private boolean pointerCaptureListenerInstalled = false;
    private boolean pointerCaptured = false;
    private static final long POINTER_CAPTURE_RETRY_COOLDOWN_MS = 1500L;
    private long lastPointerCaptureAttemptMs = 0L;
    private boolean hardwareMouseActive = false;
    private ColorDrawable darkBgDrawable = null;
    private InputManager inputManager = null;
    private InputManager.InputDeviceListener inputDeviceListener = null;
    private boolean imeOpen = false;
    private int displayCutoutModePref = 1;
    private static final String PREF_LAST_EXIT_TS = "last_exit_info_ts_v1";
    private float lastUncapturedMouseX = Float.NaN;
    private float lastUncapturedMouseY = Float.NaN;
    private float lastTouchpadX = Float.NaN;
    private float lastTouchpadY = Float.NaN;
    private volatile boolean mcpServiceRunning = false;
    private volatile boolean highRefreshRateRequested = false;
    private AccessibilityBridgeView accessibilityBridgeView = null;
    private StudioAccessibilityNodeProvider accessibilityNodeProvider = null;

    static {
        // Register librostudio_android.so with this ClassLoader so ART resolves
        // our nativeIme* JNI methods (NativeActivity's internal dlopen does not).
        System.loadLibrary("rostudio_android");
    }

    // Implemented in Rust (librostudio_android.so)
    static native void nativeImeCommitText(String text);
    static native void nativeImeDelete(int before, int after);
    static native void nativeImeKey(int keyCode, boolean down);
    static native void nativeImeAction(int action);
    private static native void nativeImeMoveCursor(int deltaChars);
    static native void nativeHardwareKey(int keyCode, int metaState, boolean down, boolean repeat);
    static native void nativeMouseCapture(int action, float dx, float dy, int buttonState, int actionButton, float scrollX, float scrollY, float absX, float absY, boolean isCaptured);
    static native void nativeHardwareMouseDetected(boolean active);
    static native void nativePointerCaptureChanged(boolean hasCapture);
    static native void nativeImeVisibility(boolean visible, int bottomInsetPx);
    static native void nativeDisplayCutoutInsets(int left, int top, int right, int bottom);
    static native void nativeOnLifecycle(int state);
    static native void nativeOnTrimMemory(int level);
    static native void nativeOnSafDocumentCreated(String uri);
    static native void nativeOnSafDocumentOpened(String uri);
    private static native String nativeGetScreenNodesJson();
    private static native boolean nativePerformAccessibilityAction(int nodeId, String action);

    private void applyDarkFullscreenWindow() {
        Window w = getWindow();
        if (w == null) {
            return;
        }
        int darkBg = 0xFF1C1E22;
        w.clearFlags(WindowManager.LayoutParams.FLAG_TRANSLUCENT_STATUS
                | WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION);
        w.addFlags(WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS
                | WindowManager.LayoutParams.FLAG_FULLSCREEN);
        // Prevent Android from panning the NativeActivity window upward off-screen
        // on API 30+ where WindowInsets.Type.ime reports keyboard height accurately.
        // On API 26-29, leave default resize behavior so system window insets report IME height.
        if (Build.VERSION.SDK_INT >= 30) {
            w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING);
        }
        if (darkBgDrawable == null) {
            darkBgDrawable = new ColorDrawable(darkBg);
        }
        w.setBackgroundDrawable(darkBgDrawable);
        w.setStatusBarColor(Color.TRANSPARENT);
        w.setNavigationBarColor(Color.TRANSPARENT);
        if (Build.VERSION.SDK_INT >= 29) {
            w.setStatusBarContrastEnforced(false);
            w.setNavigationBarContrastEnforced(false);
        }
        if (Build.VERSION.SDK_INT >= 30) {
            WindowManager.LayoutParams lp = w.getAttributes();
            lp.layoutInDisplayCutoutMode = (displayCutoutModePref == 0)
                    ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_NEVER
                    : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            w.setAttributes(lp);
            if (!imeOpen) {
                w.setDecorFitsSystemWindows(false);
            }
        } else if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams lp = w.getAttributes();
            lp.layoutInDisplayCutoutMode = (displayCutoutModePref == 0)
                    ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_NEVER
                    : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            w.setAttributes(lp);
        }
        View decor = w.getDecorView();
        if (decor != null) {
            decor.setBackgroundColor(darkBg);
            if (Build.VERSION.SDK_INT >= 28 && !imeListenerInstalled) {
                imeListenerInstalled = true;
                decor.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
                    @Override
                    public WindowInsets onApplyWindowInsets(View v, WindowInsets insets) {
                        if (insets != null) {
                            if (Build.VERSION.SDK_INT >= 30) {
                                boolean visible = insets.isVisible(WindowInsets.Type.ime());
                                int imeBottom = Math.max(0, insets.getInsets(WindowInsets.Type.ime()).bottom);
                                int navBottom = Math.max(0, insets.getInsets(WindowInsets.Type.navigationBars()).bottom);
                                // Subtract bottom navigation bar inset so a floating keyboard
                                // (which only brings up the nav bar) reports 0 layout height
                                // instead of triggering docked-keyboard layout shifts.
                                int bottom = visible ? Math.max(0, imeBottom - navBottom) : 0;
                                try {
                                    nativeImeVisibility(visible, bottom);
                                } catch (Throwable ignored) {
                                }
                                android.graphics.Insets cut = insets.getInsets(WindowInsets.Type.displayCutout());
                                try {
                                    nativeDisplayCutoutInsets(
                                            Math.max(0, cut.left),
                                            Math.max(0, cut.top),
                                            Math.max(0, cut.right),
                                            Math.max(0, cut.bottom)
                                    );
                                } catch (Throwable ignored) {
                                }
                            } else if (Build.VERSION.SDK_INT >= 28) {
                                android.view.DisplayCutout dc = insets.getDisplayCutout();
                                int l = dc != null ? Math.max(0, dc.getSafeInsetLeft()) : 0;
                                int t = dc != null ? Math.max(0, dc.getSafeInsetTop()) : 0;
                                int r = dc != null ? Math.max(0, dc.getSafeInsetRight()) : 0;
                                int b = dc != null ? Math.max(0, dc.getSafeInsetBottom()) : 0;
                                try {
                                    nativeDisplayCutoutInsets(l, t, r, b);
                                } catch (Throwable ignored) {
                                }
                            }
                        }
                        return v.onApplyWindowInsets(insets);
                    }
                });
            }
            if (Build.VERSION.SDK_INT >= 30) {
                if (!imeOpen) {
                    WindowInsetsController ctrl = decor.getWindowInsetsController();
                    if (ctrl != null) {
                        ctrl.setSystemBarsAppearance(
                                0,
                                WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
                        );
                        ctrl.setSystemBarsBehavior(
                                WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                        );
                        ctrl.hide(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
                    }
                }
            } else if (!imeOpen) {
                decor.setSystemUiVisibility(
                        View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                                | View.SYSTEM_UI_FLAG_FULLSCREEN
                                | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                );
            }
        }
    }

    private static boolean isHardwareMouseEvent(MotionEvent event) {
        if (event == null) {
            return false;
        }
        int src = event.getSource();
        if ((src & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE) {
            return true;
        }
        if (Build.VERSION.SDK_INT >= 26
                && (src & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE) {
            return true;
        }
        return event.getPointerCount() > 0
                && event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE;
    }

    private static boolean isRealFingerTouchEvent(MotionEvent event) {
        if (event == null || event.getPointerCount() <= 0) {
            return false;
        }
        return !isHardwareMouseEvent(event)
                && event.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER;
    }

    private void installCapturedPointerListenerIfNeeded(View target) {
        if (Build.VERSION.SDK_INT < 26 || target == null || pointerCaptureListenerInstalled) {
            return;
        }
        pointerCaptureListenerInstalled = true;
        target.setOnCapturedPointerListener(new View.OnCapturedPointerListener() {
            @Override
            public boolean onCapturedPointer(View view, MotionEvent event) {
                if (event == null) {
                    return false;
                }
                int action = event.getActionMasked();
                int source = event.getSource();
                boolean isRelative = (source & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE;
                boolean isTouchpad = !isRelative && ((source & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD);
                float dx = 0.0f;
                float dy = 0.0f;
                if (isRelative) {
                    if (action == MotionEvent.ACTION_MOVE) {
                        dx = event.getX();
                        dy = event.getY();
                        int history = event.getHistorySize();
                        for (int i = 0; i < history; i++) {
                            dx += event.getHistoricalX(i);
                            dy += event.getHistoricalY(i);
                        }
                    }
                } else if (isTouchpad) {
                    if (action == MotionEvent.ACTION_DOWN) {
                        lastTouchpadX = event.getX();
                        lastTouchpadY = event.getY();
                    } else if (action == MotionEvent.ACTION_MOVE) {
                        float x = event.getX();
                        float y = event.getY();
                        if (!Float.isNaN(lastTouchpadX) && !Float.isNaN(lastTouchpadY)) {
                            dx = x - lastTouchpadX;
                            dy = y - lastTouchpadY;
                        }
                        lastTouchpadX = x;
                        lastTouchpadY = y;
                    } else if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                        lastTouchpadX = Float.NaN;
                        lastTouchpadY = Float.NaN;
                    }
                }
                float scrollX = 0.0f;
                float scrollY = 0.0f;
                if (action == MotionEvent.ACTION_SCROLL) {
                    scrollX = event.getAxisValue(MotionEvent.AXIS_HSCROLL);
                    scrollY = event.getAxisValue(MotionEvent.AXIS_VSCROLL);
                    int history = event.getHistorySize();
                    for (int i = 0; i < history; i++) {
                        scrollX += event.getHistoricalAxisValue(MotionEvent.AXIS_HSCROLL, i);
                        scrollY += event.getHistoricalAxisValue(MotionEvent.AXIS_VSCROLL, i);
                    }
                }
                int buttonState = event.getButtonState();
                int actionButton = event.getActionButton();
                nativeMouseCapture(action, dx, dy, buttonState, actionButton, scrollX, scrollY, -1.0f, -1.0f, true);
                return true;
            }
        });
    }

    private void forwardUncapturedMouseEvent(MotionEvent event) {
        if (event == null) {
            return;
        }
        int action = event.getActionMasked();
        float absX = event.getX();
        float absY = event.getY();
        float dx = 0.0f;
        float dy = 0.0f;
        if (action == MotionEvent.ACTION_HOVER_ENTER
                || action == MotionEvent.ACTION_HOVER_EXIT
                || action == MotionEvent.ACTION_CANCEL) {
            lastUncapturedMouseX = Float.NaN;
            lastUncapturedMouseY = Float.NaN;
        } else if (action != MotionEvent.ACTION_SCROLL) {
            dx = Float.isNaN(lastUncapturedMouseX) ? 0.0f : (absX - lastUncapturedMouseX);
            dy = Float.isNaN(lastUncapturedMouseY) ? 0.0f : (absY - lastUncapturedMouseY);
            lastUncapturedMouseX = absX;
            lastUncapturedMouseY = absY;
        }
        float scrollX = event.getAxisValue(MotionEvent.AXIS_HSCROLL);
        float scrollY = event.getAxisValue(MotionEvent.AXIS_VSCROLL);
        int buttonState = event.getButtonState();
        int actionButton = (Build.VERSION.SDK_INT >= 23) ? event.getActionButton() : 0;
        nativeMouseCapture(action, dx, dy, buttonState, actionButton, scrollX, scrollY, absX, absY, false);
    }

    private void activateHardwareMouseCapture() {
        if (!hardwareMouseActive) {
            hardwareMouseActive = true;
            nativeHardwareMouseDetected(true);
        }
        if (Build.VERSION.SDK_INT < 26 || captureView == null || imeOpen) {
            return;
        }
        installCapturedPointerListenerIfNeeded(captureView);
        installAccessibilityBridge();
        registerInputDeviceListener();
        if (hasWindowFocus() && !captureView.hasPointerCapture()) {
            long nowMs = android.os.SystemClock.uptimeMillis();
            if (lastPointerCaptureAttemptMs == 0L
                    || (nowMs - lastPointerCaptureAttemptMs) >= POINTER_CAPTURE_RETRY_COOLDOWN_MS) {
                lastPointerCaptureAttemptMs = nowMs;
                try {
                    if (!captureView.hasFocus()) {
                        captureView.requestFocus();
                    }
                    captureView.requestPointerCapture();
                } catch (Throwable ignored) {
                }
            }
        }
    }

    private void releaseHardwareMouseCapture(boolean deactivateMouse) {
        lastUncapturedMouseX = Float.NaN;
        lastUncapturedMouseY = Float.NaN;
        lastTouchpadX = Float.NaN;
        lastTouchpadY = Float.NaN;
        if (Build.VERSION.SDK_INT >= 26 && captureView != null && captureView.hasPointerCapture()) {
            try {
                captureView.releasePointerCapture();
            } catch (Throwable ignored) {
            }
        }
        if (deactivateMouse && hardwareMouseActive) {
            hardwareMouseActive = false;
            nativeHardwareMouseDetected(false);
        }
    }

    /** Called from Rust JNI (src/android/jni.rs) to switch display cutout mode (0 = NEVER, 1 = ALWAYS/SHORT_EDGES). */
    public void setDisplayCutoutMode(final int mode) {
        final int clamped = (mode == 0) ? 0 : 1;
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                displayCutoutModePref = clamped;
                applyDarkFullscreenWindow();
                Window w = getWindow();
                if (w != null && w.getDecorView() != null) {
                    w.getDecorView().requestApplyInsets();
                }
            }
        });
    }

    /** Called from Rust JNI (src/android/jni.rs) to request or release capture on captureView. */
    public void setPointerCapture(final boolean capture) {
        if (Build.VERSION.SDK_INT < 26) {
            return;
        }
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (capture) {
                    lastPointerCaptureAttemptMs = 0L;
                    activateHardwareMouseCapture();
                } else if (!hardwareMouseActive) {
                    releaseHardwareMouseCapture(false);
                }
            }
        });
    }

    @Override
    public void onPointerCaptureChanged(boolean hasCapture) {
        super.onPointerCaptureChanged(hasCapture);
        pointerCaptured = hasCapture;
        lastUncapturedMouseX = Float.NaN;
        lastUncapturedMouseY = Float.NaN;
        lastTouchpadX = Float.NaN;
        lastTouchpadY = Float.NaN;
        try {
            nativePointerCaptureChanged(hasCapture);
        } catch (Throwable ignored) {
        }
    }

    private void unlockMaxRefreshRate() {
        if (Build.VERSION.SDK_INT < 23) {
            return;
        }
        try {
            Window w = getWindow();
            if (w == null) {
                return;
            }
            Display display = null;
            if (Build.VERSION.SDK_INT >= 30) {
                display = getDisplay();
            }
            if (display == null) {
                WindowManager wm = getWindowManager();
                if (wm != null) {
                    display = wm.getDefaultDisplay();
                }
            }
            if (display == null) {
                return;
            }
            Display.Mode currentMode = display.getMode();
            Display.Mode[] modes = display.getSupportedModes();
            if (modes == null || modes.length == 0) {
                return;
            }
            int curW = currentMode != null ? currentMode.getPhysicalWidth() : 0;
            int curH = currentMode != null ? currentMode.getPhysicalHeight() : 0;
            Display.Mode bestMode = null;
            float chosenRate = 0.0f;
            float bestDiff = Float.MAX_VALUE;
            for (int i = 0; i < modes.length; i++) {
                Display.Mode m = modes[i];
                if (m == null) {
                    continue;
                }
                if (curW > 0 && curH > 0
                        && (m.getPhysicalWidth() != curW || m.getPhysicalHeight() != curH)) {
                    continue;
                }
                float rate = m.getRefreshRate();
                if (highRefreshRateRequested) {
                    if (bestMode == null || rate > chosenRate) {
                        chosenRate = rate;
                        bestMode = m;
                    }
                } else {
                    float diff = Math.abs(rate - 60.0f);
                    boolean preferUnderCap = rate <= 60.5f && chosenRate > 60.5f;
                    boolean avoidOverCap = rate > 60.5f && bestMode != null && chosenRate <= 60.5f;
                    if (bestMode == null || preferUnderCap || (!avoidOverCap && diff < bestDiff)) {
                        bestDiff = diff;
                        chosenRate = rate;
                        bestMode = m;
                    }
                }
            }
            if (bestMode == null) {
                bestMode = currentMode;
                chosenRate = currentMode != null ? currentMode.getRefreshRate() : 60.0f;
            }
            if (bestMode != null && chosenRate > 0.0f) {
                WindowManager.LayoutParams lp = w.getAttributes();
                lp.preferredDisplayModeId = bestMode.getModeId();
                lp.preferredRefreshRate = chosenRate;
                w.setAttributes(lp);
            }
        } catch (Throwable ignored) {
        }
    }

    private void installJvmCrashHandler() {
        final Thread.UncaughtExceptionHandler previous = Thread.getDefaultUncaughtExceptionHandler();
        final File crashDir = new File(getFilesDir(), "crashes");
        Thread.setDefaultUncaughtExceptionHandler(new Thread.UncaughtExceptionHandler() {
            @Override
            public void uncaughtException(Thread t, Throwable e) {
                try {
                    if (!crashDir.exists()) {
                        crashDir.mkdirs();
                    }
                    StringWriter sw = new StringWriter();
                    PrintWriter pw = new PrintWriter(sw);
                    pw.println("=== RoStudio JVM Uncaught Exception Report ===");
                    pw.println("Crash Type: Android JVM Exception");
                    pw.println("TimestampMs: " + System.currentTimeMillis());
                    pw.println("Device: " + Build.MANUFACTURER + " " + Build.MODEL + " (Android " + Build.VERSION.RELEASE + ", SDK " + Build.VERSION.SDK_INT + ")");
                    pw.println("Thread: " + (t != null ? t.getName() : "<unknown>"));
                    pw.println();
                    if (e != null) {
                        e.printStackTrace(pw);
                    }
                    pw.flush();
                    byte[] data = sw.toString().getBytes(StandardCharsets.UTF_8);
                    File out = new File(crashDir, "pending_java_crash.txt");
                    FileOutputStream fos = new FileOutputStream(out, false);
                    try {
                        fos.write(data);
                        fos.flush();
                        fos.getFD().sync();
                    } finally {
                        fos.close();
                    }
                } catch (Throwable ignored) {
                }
                if (previous != null) {
                    previous.uncaughtException(t, e);
                }
            }
        });
    }

    private boolean writeTextToMediaStoreDownloads(String fileName, byte[] data, String relativePath) {
        if (Build.VERSION.SDK_INT < 29) {
            return false;
        }
        ContentResolver resolver = getContentResolver();
        Uri inserted = null;
        try {
            ContentValues cv = new ContentValues();
            cv.put(MediaStore.Downloads.DISPLAY_NAME, fileName);
            cv.put(MediaStore.Downloads.MIME_TYPE, "text/plain");
            cv.put(MediaStore.Downloads.RELATIVE_PATH, relativePath);
            cv.put(MediaStore.Downloads.IS_PENDING, 1);
            inserted = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, cv);
            if (inserted == null) {
                return false;
            }
            OutputStream os = resolver.openOutputStream(inserted);
            if (os == null) {
                resolver.delete(inserted, null, null);
                return false;
            }
            try {
                os.write(data);
                os.flush();
            } finally {
                os.close();
            }
            ContentValues clear = new ContentValues();
            clear.put(MediaStore.Downloads.IS_PENDING, 0);
            return resolver.update(inserted, clear, null, null) > 0;
        } catch (Throwable t) {
            if (inserted != null) {
                try {
                    resolver.delete(inserted, null, null);
                } catch (Throwable ignored) {
                }
            }
            return false;
        }
    }

    private void exportExitInfoToDownloads(String fileName, String reportText) {
        byte[] data = reportText.getBytes(StandardCharsets.UTF_8);
        try {
            File crashDir = new File(getFilesDir(), "crashes");
            if (!crashDir.exists()) {
                crashDir.mkdirs();
            }
            File privateFile = new File(crashDir, fileName);
            FileOutputStream fos = new FileOutputStream(privateFile, false);
            try {
                fos.write(data);
                fos.flush();
                fos.getFD().sync();
            } finally {
                fos.close();
            }
        } catch (Throwable ignored) {
        }
        boolean exported = false;
        if (Build.VERSION.SDK_INT >= 29) {
            exported = writeTextToMediaStoreDownloads(fileName, data, "Download/RoStudio/crashes/")
                    || writeTextToMediaStoreDownloads(fileName, data, "Download/");
        }
        if (!exported) {
            try {
                File publicDownloads = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS);
                if (publicDownloads != null) {
                    File publicCrashDir = new File(new File(publicDownloads, "RoStudio"), "crashes");
                    if (!publicCrashDir.exists()) {
                        publicCrashDir.mkdirs();
                    }
                    File out = new File(publicCrashDir, fileName);
                    FileOutputStream fos = new FileOutputStream(out, false);
                    try {
                        fos.write(data);
                        fos.flush();
                        fos.getFD().sync();
                    } finally {
                        fos.close();
                    }
                }
            } catch (Throwable ignored) {
            }
        }
    }

    private void writeAnrMarker(long timestampMs, int reason) {
        try {
            File crashDir = new File(getFilesDir(), "crashes");
            if (!crashDir.exists()) {
                crashDir.mkdirs();
            }
            File flag = new File(crashDir, "last_anr_flag.txt");
            byte[] payload = (timestampMs + "\n" + reason + "\n").getBytes(StandardCharsets.UTF_8);
            FileOutputStream fos = new FileOutputStream(flag);
            try {
                fos.write(payload);
                fos.flush();
                fos.getFD().sync();
            } finally {
                fos.close();
            }
        } catch (Throwable ignored) {
        }
    }

    /**
     * API 30+ harvester for uncatchable OS terminations (LMK SIGKILL, ANR, early native crash)
     * so Vivo/Funtouch OS silent kills still produce a readable .txt report in Downloads.
     */
    private void harvestHistoricalExitReasons() {
        if (Build.VERSION.SDK_INT < 30) {
            return;
        }
        try {
            ActivityManager am = (ActivityManager) getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null) {
                return;
            }
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            long lastSeenTs = prefs.getLong(PREF_LAST_EXIT_TS, 0L);
            long newestTs = lastSeenTs;
            List<ApplicationExitInfo> reasons = am.getHistoricalProcessExitReasons(getPackageName(), 0, 5);
            if (reasons == null) {
                return;
            }
            for (ApplicationExitInfo info : reasons) {
                long ts = info.getTimestamp();
                if (ts <= lastSeenTs) {
                    continue;
                }
                if (ts > newestTs) {
                    newestTs = ts;
                }
                int reason = info.getReason();
                boolean interesting = reason == ApplicationExitInfo.REASON_CRASH
                        || reason == ApplicationExitInfo.REASON_CRASH_NATIVE
                        || reason == ApplicationExitInfo.REASON_ANR
                        || reason == ApplicationExitInfo.REASON_LOW_MEMORY
                        || reason == ApplicationExitInfo.REASON_SIGNALED;
                if (!interesting) {
                    continue;
                }
                if (reason == ApplicationExitInfo.REASON_ANR) {
                    writeAnrMarker(ts, reason);
                }
                StringBuilder sb = new StringBuilder();
                sb.append("=== RoStudio Android Process Exit Report (ApplicationExitInfo) ===\n");
                sb.append("Device: ").append(Build.MANUFACTURER).append(" ").append(Build.MODEL)
                        .append(" (Android ").append(Build.VERSION.RELEASE)
                        .append(", SDK ").append(Build.VERSION.SDK_INT).append(")\n");
                sb.append("TimestampMs: ").append(ts).append("\n");
                sb.append("PID: ").append(info.getPid()).append("\n");
                sb.append("ReasonCode: ").append(reason).append("\n");
                sb.append("Status: ").append(info.getStatus()).append("\n");
                sb.append("Importance: ").append(info.getImportance()).append("\n");
                sb.append("PSS_KB: ").append(info.getPss()).append("\n");
                sb.append("RSS_KB: ").append(info.getRss()).append("\n");
                sb.append("Description: ").append(info.getDescription()).append("\n");
                try {
                    InputStream trace = info.getTraceInputStream();
                    if (trace != null) {
                        sb.append("\n=== System Trace / Tombstone ===\n");
                        BufferedReader br = new BufferedReader(new InputStreamReader(trace, StandardCharsets.UTF_8));
                        try {
                            String line;
                            int lines = 0;
                            while ((line = br.readLine()) != null && lines < 1500) {
                                sb.append(line).append("\n");
                                lines++;
                            }
                        } finally {
                            br.close();
                        }
                    }
                } catch (Throwable ignored) {
                }
                String fileName = "rostudio-exit-" + (ts / 1000L) + "-r" + reason + ".txt";
                exportExitInfoToDownloads(fileName, sb.toString());
            }
            if (newestTs > lastSeenTs) {
                prefs.edit().putLong(PREF_LAST_EXIT_TS, newestTs).apply();
            }
        } catch (Throwable ignored) {
        }
    }

    private void markRecentAnrSynchronously() {
        if (Build.VERSION.SDK_INT < 30) {
            return;
        }
        try {
            ActivityManager am = (ActivityManager) getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null) {
                return;
            }
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            long lastSeenTs = prefs.getLong(PREF_LAST_EXIT_TS, 0L);
            List<ApplicationExitInfo> reasons = am.getHistoricalProcessExitReasons(getPackageName(), 0, 2);
            if (reasons == null) {
                return;
            }
            for (ApplicationExitInfo info : reasons) {
                long ts = info.getTimestamp();
                if (ts <= lastSeenTs) {
                    continue;
                }
                if (info.getReason() == ApplicationExitInfo.REASON_ANR) {
                    writeAnrMarker(ts, ApplicationExitInfo.REASON_ANR);
                    break;
                }
            }
        } catch (Throwable ignored) {
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        installJvmCrashHandler();
        markRecentAnrSynchronously();
        Thread exitHarvester = new Thread(new Runnable() {
            @Override
            public void run() {
                harvestHistoricalExitReasons();
            }
        }, "rostudio-exit-harvester");
        exitHarvester.setPriority(Thread.MIN_PRIORITY);
        exitHarvester.start();
        super.onCreate(savedInstanceState);
        if (isFinishing()) {
            return;
        }
        applyDarkFullscreenWindow();
        unlockMaxRefreshRate();
        imeView = new ImeProxyView(this);
        imeView.setBackgroundColor(0);
        imeView.setFocusable(false);
        imeView.setFocusableInTouchMode(false);
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(1, 1);
        addContentView(imeView, lp);
        captureView = new View(this);
        captureView.setBackgroundColor(0);
        captureView.setFocusable(true);
        captureView.setFocusableInTouchMode(true);
        captureView.setClickable(false);
        addContentView(captureView, new FrameLayout.LayoutParams(1, 1));
        installCapturedPointerListenerIfNeeded(captureView);
        installAccessibilityBridge();
    }

    public void setMcpForegroundServiceActive(final boolean active) {
        if (mcpServiceRunning == active) {
            return;
        }
        mcpServiceRunning = active;
        try {
            Intent intent = new Intent(this, McpForegroundService.class);
            if (active) {
                intent.setAction(McpForegroundService.ACTION_START);
                if (Build.VERSION.SDK_INT >= 26) {
                    startForegroundService(intent);
                } else {
                    startService(intent);
                }
            } else {
                intent.setAction(McpForegroundService.ACTION_STOP);
                stopService(intent);
            }
        } catch (Throwable t) {
            mcpServiceRunning = false;
            android.util.Log.w("RoStudioMcp", "Failed to update McpForegroundService (active=" + active + ")", t);
        }
    }

    public void setHighRefreshRateRequested(final boolean enabled) {
        if (highRefreshRateRequested == enabled) {
            return;
        }
        highRefreshRateRequested = enabled;
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                unlockMaxRefreshRate();
            }
        });
    }

    private boolean hasAnyPhysicalHardwareMouse() {
        try {
            int[] ids = InputDevice.getDeviceIds();
            if (ids == null) {
                return false;
            }
            for (int id : ids) {
                InputDevice dev = InputDevice.getDevice(id);
                if (dev == null || dev.isVirtual()) {
                    continue;
                }
                int src = dev.getSources();
                if ((src & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE
                        || (src & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE
                        || (src & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD) {
                    return true;
                }
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    private void registerInputDeviceListener() {
        if (inputDeviceListener != null) {
            return;
        }
        try {
            inputManager = (InputManager) getSystemService(Context.INPUT_SERVICE);
            if (inputManager == null) {
                return;
            }
            inputDeviceListener = new InputManager.InputDeviceListener() {
                @Override
                public void onInputDeviceAdded(int deviceId) {
                }

                @Override
                public void onInputDeviceRemoved(int deviceId) {
                    if (hardwareMouseActive && !hasAnyPhysicalHardwareMouse()) {
                        releaseHardwareMouseCapture(true);
                    }
                }

                @Override
                public void onInputDeviceChanged(int deviceId) {
                    if (hardwareMouseActive && !hasAnyPhysicalHardwareMouse()) {
                        releaseHardwareMouseCapture(true);
                    }
                }
            };
            inputManager.registerInputDeviceListener(inputDeviceListener, new Handler(Looper.getMainLooper()));
        } catch (Throwable ignored) {
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        nativeOnLifecycle(0);
    }

    @Override
    protected void onResume() {
        super.onResume();
        nativeOnLifecycle(3);
        applyDarkFullscreenWindow();
        unlockMaxRefreshRate();
        maybeResumePendingInstall();
        if (!storagePromptScheduled) {
            storagePromptScheduled = true;
            new Handler(Looper.getMainLooper()).postDelayed(new Runnable() {
                @Override
                public void run() {
                    requestInitialStoragePermissionIfNeeded();
                }
            }, 400);
        }
    }

    private void requestInitialStoragePermissionIfNeeded() {
        if (isFinishing() || isDestroyed()) {
            return;
        }
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        if (prefs.getBoolean(PREF_STORAGE_PROMPTED, false)) {
            return;
        }
        prefs.edit().putBoolean(PREF_STORAGE_PROMPTED, true).apply();

        if (Build.VERSION.SDK_INT <= 29) {
            boolean hasRead = checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE)
                    == PackageManager.PERMISSION_GRANTED;
            boolean hasWrite = checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE)
                    == PackageManager.PERMISSION_GRANTED;
            if (!hasRead || !hasWrite) {
                try {
                    requestPermissions(
                            new String[]{
                                    Manifest.permission.READ_EXTERNAL_STORAGE,
                                    Manifest.permission.WRITE_EXTERNAL_STORAGE
                            },
                            REQ_STORAGE_PERMISSION
                    );
                } catch (Throwable ignored) {
                }
            }
        } else {
            if (!Environment.isExternalStorageManager()) {
                try {
                    Intent intent = new Intent(
                            Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                            Uri.parse("package:" + getPackageName())
                    );
                    startActivityForResult(intent, REQ_STORAGE_PERMISSION);
                } catch (Throwable t) {
                    try {
                        Intent fallback = new Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION);
                        startActivityForResult(fallback, REQ_STORAGE_PERMISSION);
                    } catch (Throwable ignored) {
                    }
                }
            }
        }
    }

    @Override
    protected void onPause() {
        activeShortcutKeys.clear();
        releaseHardwareMouseCapture(false);
        if (imeView != null) {
            imeView.resetComposing();
        }
        nativeOnLifecycle(1);
        super.onPause();
    }

    @Override
    protected void onStop() {
        nativeOnLifecycle(2);
        super.onStop();
    }

    @Override
    public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) {
            nativeOnTrimMemory(level);
        }
    }

    @Override
    public void onLowMemory() {
        super.onLowMemory();
        nativeOnTrimMemory(ComponentCallbacks2.TRIM_MEMORY_COMPLETE);
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_UNKNOWN_SOURCES) {
            maybeResumePendingInstall();
        } else if (requestCode == REQ_SAF_CREATE_DOC) {
            final String uri = (resultCode == RESULT_OK && data != null && data.getData() != null)
                    ? data.getData().toString()
                    : null;
            new Thread(new Runnable() {
                @Override
                public void run() {
                    nativeOnSafDocumentCreated(uri);
                }
            }, "rostudio-saf-export").start();
        } else if (requestCode == REQ_SAF_OPEN_DOC) {
            if (resultCode != RESULT_OK || data == null) {
                nativeOnSafDocumentOpened("");
                return;
            }
            final ArrayList<Uri> uris = new ArrayList<Uri>();
            ClipData clip = data.getClipData();
            if (clip != null && clip.getItemCount() > 0) {
                for (int i = 0; i < clip.getItemCount(); i++) {
                    ClipData.Item item = clip.getItemAt(i);
                    if (item != null && item.getUri() != null) {
                        uris.add(item.getUri());
                    }
                }
            } else if (data.getData() != null) {
                uris.add(data.getData());
            }
            if (uris.isEmpty()) {
                nativeOnSafDocumentOpened("");
                return;
            }
            new Thread(new Runnable() {
                @Override
                public void run() {
                    StringBuilder joined = new StringBuilder();
                    File pickedRoot = new File(getCacheDir(), "picked");
                    pickedRoot.mkdirs();
                    pruneOldPickedDirs(pickedRoot, 60);
                    String batchTag = String.valueOf(System.currentTimeMillis());
                    for (int i = 0; i < uris.size(); i++) {
                        File copied = copyUriToPickedCache(uris.get(i), pickedRoot, batchTag, i);
                        if (copied != null) {
                            if (joined.length() > 0) {
                                joined.append('\n');
                            }
                            joined.append(copied.getAbsolutePath());
                        }
                    }
                    nativeOnSafDocumentOpened(joined.toString());
                }
            }, "rostudio-saf-copy").start();
        }
    }

    private File copyUriToPickedCache(Uri uri, File pickedRoot, String batchTag, int index) {
        if (uri == null) {
            return null;
        }
        ContentResolver resolver = getContentResolver();
        if (resolver == null) {
            return null;
        }
        String fileName = queryDisplayName(resolver, uri);
        if (fileName == null || fileName.trim().isEmpty()) {
            String seg = uri.getLastPathSegment();
            if (seg != null) {
                int slash = seg.lastIndexOf('/');
                if (slash >= 0 && slash + 1 < seg.length()) {
                    seg = seg.substring(slash + 1);
                }
                int colon = seg.lastIndexOf(':');
                if (colon >= 0 && colon + 1 < seg.length()) {
                    seg = seg.substring(colon + 1);
                }
                fileName = seg;
            }
        }
        fileName = sanitizePickedName(fileName);
        int dot = fileName.lastIndexOf('.');
        boolean hasExt = dot > 0 && dot < fileName.length() - 1;
        if (!hasExt) {
            String mime = null;
            try {
                mime = resolver.getType(uri);
            } catch (Throwable ignored) {
            }
            String ext = resolveExtensionForMime(mime);
            if (ext != null && !ext.isEmpty()) {
                fileName = fileName + "." + ext;
            }
        }
        File slotDir = new File(pickedRoot, batchTag + "_" + index);
        if (!slotDir.exists() && !slotDir.mkdirs()) {
            slotDir = pickedRoot;
        }
        File dest = new File(slotDir, fileName);
        try (InputStream in = resolver.openInputStream(uri);
             FileOutputStream out = new FileOutputStream(dest)) {
            if (in == null) {
                return null;
            }
            byte[] buf = new byte[65536];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
            }
            out.flush();
            return dest;
        } catch (Throwable t) {
            try {
                dest.delete();
            } catch (Throwable ignored) {
            }
            return null;
        }
    }

    private static String queryDisplayName(ContentResolver resolver, Uri uri) {
        Cursor cursor = null;
        try {
            cursor = resolver.query(
                    uri,
                    new String[]{OpenableColumns.DISPLAY_NAME},
                    null,
                    null,
                    null
            );
            if (cursor != null && cursor.moveToFirst()) {
                int col = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (col < 0) {
                    col = 0;
                }
                return cursor.getString(col);
            }
        } catch (Throwable ignored) {
        } finally {
            if (cursor != null) {
                try {
                    cursor.close();
                } catch (Throwable ignored) {
                }
            }
        }
        return null;
    }

    private static String sanitizePickedName(String raw) {
        if (raw == null) {
            return "picked_file";
        }
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) {
            return "picked_file";
        }
        StringBuilder sb = new StringBuilder(trimmed.length());
        for (int i = 0; i < trimmed.length(); i++) {
            char c = trimmed.charAt(i);
            if (c == '/' || c == '\\' || c == ':' || c == '*' || c == '?'
                    || c == '"' || c == '<' || c == '>' || c == '|' || c < 32) {
                sb.append('_');
            } else {
                sb.append(c);
            }
        }
        String out = sb.toString().trim();
        if (out.isEmpty() || ".".equals(out) || "..".equals(out)) {
            return "picked_file";
        }
        return out;
    }

    private static String resolveExtensionForMime(String mime) {
        if (mime == null) {
            return null;
        }
        String m = mime.trim().toLowerCase();
        if (m.isEmpty()) {
            return null;
        }
        if ("image/jpeg".equals(m) || "image/jpg".equals(m)) {
            return "jpg";
        }
        if ("image/png".equals(m)) {
            return "png";
        }
        if ("image/webp".equals(m)) {
            return "webp";
        }
        if ("image/bmp".equals(m) || "image/x-ms-bmp".equals(m)) {
            return "bmp";
        }
        if ("image/gif".equals(m)) {
            return "gif";
        }
        if ("image/x-tga".equals(m) || "image/tga".equals(m)) {
            return "tga";
        }
        if ("model/obj".equals(m) || "text/plain+obj".equals(m)) {
            return "obj";
        }
        if ("application/octet-stream+fbx".equals(m) || "model/fbx".equals(m)) {
            return "fbx";
        }
        if ("text/x-lua".equals(m) || "application/x-lua".equals(m)) {
            return "luau";
        }
        if ("model/gltf-binary".equals(m)) {
            return "glb";
        }
        if ("model/gltf+json".equals(m)) {
            return "gltf";
        }
        if ("audio/mpeg".equals(m)) {
            return "mp3";
        }
        if ("audio/ogg".equals(m)) {
            return "ogg";
        }
        if ("audio/wav".equals(m) || "audio/x-wav".equals(m)) {
            return "wav";
        }
        if ("audio/flac".equals(m)) {
            return "flac";
        }
        String ext = MimeTypeMap.getSingleton().getExtensionFromMimeType(m);
        if (ext != null && !ext.isEmpty()) {
            if ("jpeg".equals(ext)) {
                return "jpg";
            }
            return ext;
        }
        return null;
    }

    private static void pruneOldPickedDirs(File pickedRoot, int maxKeep) {
        try {
            File[] children = pickedRoot.listFiles();
            if (children == null || children.length <= maxKeep) {
                return;
            }
            Arrays.sort(children, new Comparator<File>() {
                @Override
                public int compare(File a, File b) {
                    return Long.compare(a.lastModified(), b.lastModified());
                }
            });
            int toDelete = children.length - maxKeep;
            for (int i = 0; i < toDelete; i++) {
                deleteRecursive(children[i]);
            }
        } catch (Throwable ignored) {
        }
    }

    private static void deleteRecursive(File f) {
        if (f == null || !f.exists()) {
            return;
        }
        if (f.isDirectory()) {
            File[] kids = f.listFiles();
            if (kids != null) {
                for (int i = 0; i < kids.length; i++) {
                    deleteRecursive(kids[i]);
                }
            }
        }
        f.delete();
    }

    @Override
    protected void onDestroy() {
        if (inputManager != null && inputDeviceListener != null) {
            try {
                inputManager.unregisterInputDeviceListener(inputDeviceListener);
            } catch (Throwable ignored) {
            }
            inputDeviceListener = null;
        }
        if (installReceiver != null) {
            try {
                unregisterReceiver(installReceiver);
            } catch (Throwable ignored) {
            }
            installReceiver = null;
        }
        if (isFinishing()) {
            setMcpForegroundServiceActive(false);
        }
        super.onDestroy();
    }

    private void ensureInstallReceiver() {
        if (installReceiver != null) {
            return;
        }
        installReceiver = new BroadcastReceiver() {
            @Override
            public void onReceive(Context context, Intent intent) {
                if (intent == null) {
                    return;
                }
                int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
                if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                    Intent confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT);
                    if (confirm != null) {
                        confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                        try {
                            startActivity(confirm);
                        } catch (Throwable ignored) {
                        }
                    }
                }
            }
        };
        IntentFilter filter = new IntentFilter(ACTION_INSTALL_COMMIT);
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(installReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(installReceiver, filter);
        }
    }

    private void maybeResumePendingInstall() {
        final String path = pendingInstallApkPath;
        if (path == null) {
            return;
        }
        if (Build.VERSION.SDK_INT < 26 || getPackageManager().canRequestPackageInstalls()) {
            pendingInstallApkPath = null;
            new Thread(new Runnable() {
                @Override
                public void run() {
                    installApk(path);
                }
            }, "rostudio-apk-install").start();
        }
    }

    /**
     * Installs an APK from app-private cache using Android's PackageInstaller session API.
     * Requests "Install unknown apps" permission first if not yet granted, and automatically
     * resumes installation when the user returns from Settings.
     */
    public String installApk(String apkPath) {
        if (apkPath == null || apkPath.isEmpty()) {
            return "error:Empty APK path";
        }
        File apk = new File(apkPath);
        if (!apk.exists() || !apk.isFile() || apk.length() <= 0) {
            return "error:APK file not found";
        }
        if (Build.VERSION.SDK_INT >= 26 && !getPackageManager().canRequestPackageInstalls()) {
            pendingInstallApkPath = apkPath;
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        Intent intent = new Intent(
                                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                Uri.parse("package:" + getPackageName())
                        );
                        startActivityForResult(intent, REQ_UNKNOWN_SOURCES);
                    } catch (Throwable ignored) {
                    }
                }
            });
            return "permission_requested";
        }
        ensureInstallReceiver();
        PackageInstaller.Session session = null;
        try {
            PackageInstaller installer = getPackageManager().getPackageInstaller();
            PackageInstaller.SessionParams params =
                    new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
            params.setAppPackageName(getPackageName());
            params.setSize(apk.length());
            int sessionId = installer.createSession(params);
            session = installer.openSession(sessionId);
            try (FileInputStream in = new FileInputStream(apk);
                 OutputStream out = session.openWrite("rostudio_update.apk", 0, apk.length())) {
                byte[] buf = new byte[65536];
                int n;
                while ((n = in.read(buf)) > 0) {
                    out.write(buf, 0, n);
                }
                session.fsync(out);
            }
            Intent commitIntent = new Intent(ACTION_INSTALL_COMMIT);
            commitIntent.setPackage(getPackageName());
            int flags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= 31) {
                flags |= PendingIntent.FLAG_MUTABLE;
            }
            PendingIntent pi = PendingIntent.getBroadcast(this, sessionId, commitIntent, flags);
            session.commit(pi.getIntentSender());
            session.close();
            session = null;
            return "installing";
        } catch (Throwable t) {
            if (session != null) {
                try {
                    session.abandon();
                } catch (Throwable ignored) {
                }
            }
            String msg = t.getMessage();
            return "error:" + t.getClass().getSimpleName() + (msg != null ? (": " + msg) : "");
        }
    }

    /**
     * Relaunches the app in a fresh task and terminates the current process.
     */
    public void restartApp() {
        Intent intent = getPackageManager().getLaunchIntentForPackage(getPackageName());
        if (intent != null) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK);
            startActivity(intent);
        }
        finishAffinity();
        // Use killProcess instead of Runtime.exit(0): exit(0) runs C/C++ atexit
        // and static destructors while background Rust/Vulkan/AAudio threads are
        // still alive, triggering Bionic FORTIFY destroyed-mutex SIGABRT.
        android.os.Process.killProcess(android.os.Process.myPid());
    }

    /**
     * Closes the app task cleanly and terminates the current process without
     * running C/C++ atexit destructors while background threads are still alive.
     */
    public void exitApp() {
        setMcpForegroundServiceActive(false);
        try {
            if (Build.VERSION.SDK_INT >= 21) {
                finishAndRemoveTask();
            } else {
                finishAffinity();
            }
        } catch (Throwable ignored) {
        }
        android.os.Process.killProcess(android.os.Process.myPid());
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            if (!imeOpen) {
                applyDarkFullscreenWindow();
                if (hardwareMouseActive) {
                    activateHardwareMouseCapture();
                }
            }
        } else {
            releaseHardwareMouseCapture(false);
            if (imeView != null && !imeOpen) {
                imeView.resetComposing();
            }
        }
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent ev) {
        if (isHardwareMouseEvent(ev)) {
            activateHardwareMouseCapture();
            boolean captured = Build.VERSION.SDK_INT >= 26
                    && captureView != null
                    && captureView.hasPointerCapture();
            if (!captured) {
                forwardUncapturedMouseEvent(ev);
            }
            return true;
        }
        return super.dispatchGenericMotionEvent(ev);
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent ev) {
        if (isHardwareMouseEvent(ev)) {
            activateHardwareMouseCapture();
            boolean captured = Build.VERSION.SDK_INT >= 26
                    && captureView != null
                    && captureView.hasPointerCapture();
            if (!captured) {
                forwardUncapturedMouseEvent(ev);
            }
            return true;
        } else if ((hardwareMouseActive || pointerCaptured) && isRealFingerTouchEvent(ev)) {
            releaseHardwareMouseCapture(true);
        }
        return super.dispatchTouchEvent(ev);
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        applyDarkFullscreenWindow();
    }

    @Override
    public void onBackPressed() {
        // Handled natively as Esc in Rust (src/android/lifecycle.rs); never finish() on Back.
    }

    private static boolean isShortcutKeyEvent(KeyEvent event) {
        if (event == null) {
            return false;
        }
        int code = event.getKeyCode();
        if (code == KeyEvent.KEYCODE_VOLUME_UP
                || code == KeyEvent.KEYCODE_VOLUME_DOWN
                || code == KeyEvent.KEYCODE_VOLUME_MUTE
                || code == KeyEvent.KEYCODE_BACK
                || code == KeyEvent.KEYCODE_HOME) {
            return false;
        }
        if (event.isCtrlPressed() || event.isAltPressed() || event.isMetaPressed()) {
            return true;
        }
        if (event.isShiftPressed() && (
                code == KeyEvent.KEYCODE_DPAD_LEFT
                || code == KeyEvent.KEYCODE_DPAD_RIGHT
                || code == KeyEvent.KEYCODE_DPAD_UP
                || code == KeyEvent.KEYCODE_DPAD_DOWN
                || code == KeyEvent.KEYCODE_MOVE_HOME
                || code == KeyEvent.KEYCODE_MOVE_END
                || code == KeyEvent.KEYCODE_TAB
                || code == KeyEvent.KEYCODE_ENTER
                || code == KeyEvent.KEYCODE_NUMPAD_ENTER
                || code == KeyEvent.KEYCODE_DEL
                || code == KeyEvent.KEYCODE_FORWARD_DEL)) {
            return true;
        }
        return (code >= KeyEvent.KEYCODE_F1 && code <= KeyEvent.KEYCODE_F12)
                || code == KeyEvent.KEYCODE_ESCAPE;
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        // When ImeProxyView is focused (typing in Script Editor / Properties / Search),
        // Android routes hardware keyboard shortcuts through the Java View hierarchy
        // instead of NativeActivity's AInputQueue. Forward them directly to Rust so
        // Ctrl+C/V/X/A/Z/Y/S/D/F/M, F5, Shift+F5, Alt+S, and Esc always work.
        if (event != null) {
            int action = event.getAction();
            int code = event.getKeyCode();
            if (imeView != null && imeView.hasFocus()) {
                if (action == KeyEvent.ACTION_DOWN && isShortcutKeyEvent(event)) {
                    activeShortcutKeys.add(code);
                    nativeHardwareKey(code, event.getMetaState(), true, event.getRepeatCount() > 0);
                    return true;
                } else if (action == KeyEvent.ACTION_UP && (isShortcutKeyEvent(event) || activeShortcutKeys.remove(code))) {
                    activeShortcutKeys.remove(code);
                    nativeHardwareKey(code, event.getMetaState(), false, false);
                    return true;
                } else if ((action == KeyEvent.ACTION_DOWN || action == KeyEvent.ACTION_UP)
                        && (code == KeyEvent.KEYCODE_DPAD_LEFT || code == KeyEvent.KEYCODE_DPAD_RIGHT)
                        && !event.isShiftPressed() && !event.isCtrlPressed()
                        && !event.isAltPressed() && !event.isMetaPressed()) {
                    nativeImeKey(code, action == KeyEvent.ACTION_DOWN);
                    return true;
                }
            } else if ((action == KeyEvent.ACTION_DOWN || action == KeyEvent.ACTION_UP)
                    && code != KeyEvent.KEYCODE_BACK
                    && code != KeyEvent.KEYCODE_HOME
                    && code != KeyEvent.KEYCODE_VOLUME_UP
                    && code != KeyEvent.KEYCODE_VOLUME_DOWN
                    && code != KeyEvent.KEYCODE_VOLUME_MUTE
                    && code != KeyEvent.KEYCODE_POWER) {
                // Fast-path non-IME hardware keys directly on the Java UI thread so
                // Android's InputDispatcher never stalls 1-KeyEvent-per-frame on AInputQueue
                // when spamming WASD keys in Playtest. Drop redundant OS repeats outside IME.
                if (action == KeyEvent.ACTION_DOWN && event.getRepeatCount() > 0) {
                    return true;
                }
                nativeHardwareKey(code, event.getMetaState(), action == KeyEvent.ACTION_DOWN, false);
                return true;
            }
        }
        return super.dispatchKeyEvent(event);
    }

    /**
     * Called from Rust (src/android/keyboard.rs) on the Java main thread when
     * an egui TextEdit or Roblox TextBox gains or loses focus.
     */
    public void setNativeImeOpen(final boolean open) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (imeView == null) {
                    return;
                }
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm == null) {
                    return;
                }
                imeOpen = open;
                if (open) {
                    releaseHardwareMouseCapture(false);
                    if (captureView != null) {
                        captureView.setFocusable(false);
                        captureView.setFocusableInTouchMode(false);
                    }
                    imeView.resetComposing();
                    imeView.setFocusable(true);
                    imeView.setFocusableInTouchMode(true);
                    imeView.post(new Runnable() {
                        @Override
                        public void run() {
                            if (!imeOpen || imeView == null) {
                                return;
                            }
                            imeView.requestFocus();
                            imm.restartInput(imeView);
                            imm.showSoftInput(imeView, 0);
                        }
                    });
                } else {
                    imm.hideSoftInputFromWindow(imeView.getWindowToken(), 0);
                    imeView.resetComposing();
                    imeView.clearFocus();
                    imeView.setFocusable(false);
                    imeView.setFocusableInTouchMode(false);
                    if (captureView != null) {
                        captureView.setFocusable(true);
                        captureView.setFocusableInTouchMode(true);
                    }
                    if (hardwareMouseActive) {
                        activateHardwareMouseCapture();
                    }
                }
            }
        });
    }

    /**
     * Called from Rust (src/android/keyboard.rs) when focus moves between
     * text fields while the soft keyboard remains open.
     */
    public void resetImeComposing() {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (imeView == null) {
                    return;
                }
                imeView.resetComposing();
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm != null) {
                    imm.restartInput(imeView);
                }
            }
        });
    }

    /**
     * Called from Rust (src/android/ime_bridge.rs) when the focused editor's
     * surrounding text or cursor selection changes so Gboard spacebar cursor
     * sliding has accurate surrounding text and selection bounds.
     */
    public void updateSurroundingText(final String text, final int start, final int end) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (imeView == null) {
                    return;
                }
                imeView.setSyncedSurroundingText(text, start, end);
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm != null && imeOpen) {
                    imm.updateSelection(imeView, imeView.selStart, imeView.selEnd, -1, -1);
                }
            }
        });
    }

    private static final class ImeProxyView extends View {
        private static final int VIRTUAL_BUFFER_LEN = 128;
        private static final int VIRTUAL_CENTER = 64;
        private static final String VIRTUAL_BUFFER;
        static {
            char[] spaces = new char[VIRTUAL_BUFFER_LEN];
            Arrays.fill(spaces, ' ');
            VIRTUAL_BUFFER = new String(spaces);
        }

        private int composingLen = 0;
        private String composingText = "";
        private String surroundingText = VIRTUAL_BUFFER;
        private int selStart = VIRTUAL_CENTER;
        private int selEnd = VIRTUAL_CENTER;
        private boolean usingVirtualBuffer = true;

        ImeProxyView(Context ctx) {
            super(ctx);
        }

        void resetComposing() {
            composingLen = 0;
            composingText = "";
            surroundingText = VIRTUAL_BUFFER;
            selStart = VIRTUAL_CENTER;
            selEnd = VIRTUAL_CENTER;
            usingVirtualBuffer = true;
        }

        void setSyncedSurroundingText(String text, int start, int end) {
            if (text == null) {
                surroundingText = VIRTUAL_BUFFER;
                selStart = VIRTUAL_CENTER;
                selEnd = VIRTUAL_CENTER;
                usingVirtualBuffer = true;
                return;
            }
            surroundingText = text;
            int len = text.length();
            selStart = Math.max(0, Math.min(start, len));
            selEnd = Math.max(selStart, Math.min(end, len));
            usingVirtualBuffer = false;
        }

        @Override
        public boolean onTouchEvent(MotionEvent event) {
            // Never intercept touches from NativeActivity's Vulkan/GLES surface.
            return false;
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            outAttrs.inputType = InputType.TYPE_CLASS_TEXT
                    | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                    | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
                    | EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_ACTION_NONE;
            outAttrs.initialSelStart = selStart;
            outAttrs.initialSelEnd = selEnd;
            if (Build.VERSION.SDK_INT >= 30) {
                outAttrs.setInitialSurroundingText(surroundingText);
            }
            return new RoStudioInputConnection(this);
        }

        private final class RoStudioInputConnection extends BaseInputConnection {
            RoStudioInputConnection(View targetView) {
                super(targetView, false);
            }

            @Override
            public CharSequence getTextBeforeCursor(int n, int flags) {
                if (n <= 0 || surroundingText == null) {
                    return "";
                }
                int end = Math.max(0, Math.min(selStart, surroundingText.length()));
                int start = Math.max(0, end - n);
                return surroundingText.substring(start, end);
            }

            @Override
            public CharSequence getTextAfterCursor(int n, int flags) {
                if (n <= 0 || surroundingText == null) {
                    return "";
                }
                int start = Math.max(0, Math.min(selEnd, surroundingText.length()));
                int end = Math.min(surroundingText.length(), start + n);
                return surroundingText.substring(start, end);
            }

            @Override
            public CharSequence getSelectedText(int flags) {
                if (surroundingText == null) {
                    return null;
                }
                int start = Math.max(0, Math.min(selStart, surroundingText.length()));
                int end = Math.max(0, Math.min(selEnd, surroundingText.length()));
                if (start < end) {
                    return surroundingText.substring(start, end);
                }
                return null;
            }

            @Override
            public ExtractedText getExtractedText(ExtractedTextRequest request, int flags) {
                ExtractedText et = new ExtractedText();
                et.text = surroundingText != null ? surroundingText : "";
                et.startOffset = 0;
                et.partialStartOffset = -1;
                et.partialEndOffset = -1;
                et.selectionStart = selStart;
                et.selectionEnd = selEnd;
                et.flags = 0;
                return et;
            }

            @Override
            public boolean setSelection(int start, int end) {
                int len = surroundingText != null ? surroundingText.length() : 0;
                int clampedStart = Math.max(0, Math.min(start, len));
                int clampedEnd = Math.max(0, Math.min(end, len));
                int delta = clampedEnd - selEnd;
                selStart = clampedStart;
                selEnd = clampedEnd;
                if (delta != 0) {
                    nativeImeMoveCursor(delta);
                }
                InputMethodManager imm = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
                if (usingVirtualBuffer && (selEnd < 8 || selEnd > VIRTUAL_BUFFER_LEN - 8)) {
                    selStart = VIRTUAL_CENTER;
                    selEnd = VIRTUAL_CENTER;
                    if (imm != null) {
                        imm.updateSelection(ImeProxyView.this, VIRTUAL_CENTER, VIRTUAL_CENTER, -1, -1);
                    }
                } else if (imm != null) {
                    imm.updateSelection(ImeProxyView.this, selStart, selEnd, -1, -1);
                }
                return true;
            }

            private void applyComposingDiff(String nextText, boolean keepComposing) {
                String prev = composingText;
                int prevLen = prev.length();
                int nextLen = nextText.length();
                int common = 0;
                while (common < prevLen && common < nextLen && prev.charAt(common) == nextText.charAt(common)) {
                    common++;
                }
                int deleteCount = prev.codePointCount(common, prevLen);
                if (deleteCount > 0) {
                    nativeImeDelete(deleteCount, 0);
                }
                if (common < nextLen) {
                    nativeImeCommitText(nextText.substring(common));
                }
                if (keepComposing) {
                    composingText = nextText;
                    composingLen = nextText.codePointCount(0, nextLen);
                } else {
                    composingText = "";
                    composingLen = 0;
                }
            }

            @Override
            public boolean commitText(CharSequence text, int newCursorPosition) {
                String nextText = text != null ? text.toString() : "";
                applyComposingDiff(nextText, false);
                return true;
            }

            @Override
            public boolean setComposingText(CharSequence text, int newCursorPosition) {
                String nextText = text != null ? text.toString() : "";
                applyComposingDiff(nextText, true);
                return true;
            }

            @Override
            public boolean finishComposingText() {
                composingLen = 0;
                composingText = "";
                return true;
            }

            @Override
            public boolean deleteSurroundingText(int beforeLength, int afterLength) {
                if (composingLen > 0) {
                    composingLen = Math.max(0, composingLen - beforeLength);
                    if (composingLen == 0) {
                        composingText = "";
                    } else if (beforeLength > 0 && composingText.length() > beforeLength) {
                        composingText = composingText.substring(0, composingText.length() - beforeLength);
                    }
                }
                if (beforeLength > 0 || afterLength > 0) {
                    nativeImeDelete(beforeLength, afterLength);
                }
                return true;
            }

            @Override
            public boolean performEditorAction(int editorAction) {
                composingLen = 0;
                composingText = "";
                nativeImeKey(KeyEvent.KEYCODE_ENTER, true);
                nativeImeKey(KeyEvent.KEYCODE_ENTER, false);
                return true;
            }

            @Override
            public boolean performContextMenuAction(int id) {
                if (id == android.R.id.selectAll) {
                    nativeImeAction(1);
                    return true;
                } else if (id == android.R.id.cut) {
                    nativeImeAction(2);
                    return true;
                } else if (id == android.R.id.copy) {
                    nativeImeAction(3);
                    return true;
                } else if (id == android.R.id.paste || id == android.R.id.pasteAsPlainText) {
                    nativeImeAction(4);
                    return true;
                }
                return super.performContextMenuAction(id);
            }

            @Override
            public boolean sendKeyEvent(KeyEvent event) {
                if (isShortcutKeyEvent(event)) {
                    int a = event.getAction();
                    if (a == KeyEvent.ACTION_DOWN || a == KeyEvent.ACTION_UP) {
                        nativeHardwareKey(
                                event.getKeyCode(),
                                event.getMetaState(),
                                a == KeyEvent.ACTION_DOWN,
                                event.getRepeatCount() > 0
                        );
                        return true;
                    }
                }

                int code = event.getKeyCode();
                int action = event.getAction();
                boolean down = (action == KeyEvent.ACTION_DOWN);
                boolean up = (action == KeyEvent.ACTION_UP);

                // Let system navigation & volume keys pass through to Android / NativeActivity.
                if (code == KeyEvent.KEYCODE_BACK
                        || code == KeyEvent.KEYCODE_VOLUME_UP
                        || code == KeyEvent.KEYCODE_VOLUME_DOWN
                        || code == KeyEvent.KEYCODE_VOLUME_MUTE) {
                    return super.sendKeyEvent(event);
                }

                // Navigation / editing keys handled directly by Rust
                if (code == KeyEvent.KEYCODE_DEL
                        || code == KeyEvent.KEYCODE_FORWARD_DEL
                        || code == KeyEvent.KEYCODE_ENTER
                        || code == KeyEvent.KEYCODE_NUMPAD_ENTER
                        || code == KeyEvent.KEYCODE_TAB
                        || code == KeyEvent.KEYCODE_DPAD_LEFT
                        || code == KeyEvent.KEYCODE_DPAD_RIGHT
                        || code == KeyEvent.KEYCODE_DPAD_UP
                        || code == KeyEvent.KEYCODE_DPAD_DOWN
                        || code == KeyEvent.KEYCODE_MOVE_HOME
                        || code == KeyEvent.KEYCODE_MOVE_END) {
                    if (event.isShiftPressed()) {
                        return super.sendKeyEvent(event);
                    }
                    if (down && code == KeyEvent.KEYCODE_DEL && composingLen > 0) {
                        composingLen = Math.max(0, composingLen - 1);
                    }
                    if (down || up) {
                        nativeImeKey(code, down);
                    }
                    return true;
                }

                // Printable characters sent as KeyEvent (some OEM keyboards)
                if (down) {
                    int uni = event.getUnicodeChar();
                    if ((uni & android.view.KeyCharacterMap.COMBINING_ACCENT) == 0
                            && Character.isValidCodePoint(uni)
                            && uni != 0
                            && !Character.isISOControl(uni)) {
                        if (composingLen > 0) {
                            nativeImeDelete(composingLen, 0);
                            composingLen = 0;
                        }
                        nativeImeCommitText(new String(Character.toChars(uni)));
                        return true;
                    }
                } else if (up) {
                    int uni = event.getUnicodeChar();
                    if ((uni & android.view.KeyCharacterMap.COMBINING_ACCENT) == 0
                            && Character.isValidCodePoint(uni)
                            && uni != 0
                            && !Character.isISOControl(uni)) {
                        return true;
                    }
                }

                return super.sendKeyEvent(event);
            }
        }
    }

    private void installAccessibilityBridge() {
        if (accessibilityBridgeView != null) {
            return;
        }
        {
            accessibilityBridgeView = new AccessibilityBridgeView(this);
            accessibilityBridgeView.setBackgroundColor(0);
            accessibilityBridgeView.setClickable(false);
            accessibilityBridgeView.setLongClickable(false);
            accessibilityBridgeView.setFocusable(false);
            accessibilityBridgeView.setFocusableInTouchMode(false);
            accessibilityBridgeView.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
            addContentView(
                    accessibilityBridgeView,
                    new FrameLayout.LayoutParams(
                            ViewGroup.LayoutParams.MATCH_PARENT,
                            ViewGroup.LayoutParams.MATCH_PARENT
                    )
            );
        }
        View host = findViewById(android.R.id.content);
        if (host == null && getWindow() != null) {
            host = getWindow().getDecorView();
        }
        final View.AccessibilityDelegate delegate = new View.AccessibilityDelegate() {
            @Override
            public AccessibilityNodeProvider getAccessibilityNodeProvider(View view) {
                if (accessibilityNodeProvider == null || accessibilityNodeProvider.hostView != view) {
                    accessibilityNodeProvider = new StudioAccessibilityNodeProvider(view);
                }
                return accessibilityNodeProvider;
            }
        };
        accessibilityBridgeView.setAccessibilityDelegate(delegate);
        if (host != null) {
            host.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
            host.setAccessibilityDelegate(delegate);
        }
    }

    private static JSONArray parseScreenNodes() {
        try {
            String raw = nativeGetScreenNodesJson();
            if (raw == null || raw.isEmpty()) {
                return new JSONArray();
            }
            return new JSONArray(raw);
        } catch (Throwable ignored) {
            return new JSONArray();
        }
    }

    private static String mapRoleToClassName(String role, boolean editable, boolean clickable, boolean hasChecked) {
        if (role != null) {
            String r = role.trim().toLowerCase(java.util.Locale.ROOT);
            if ("button".equals(r)) {
                return "android.widget.Button";
            } else if ("checkbox".equals(r)) {
                return "android.widget.CheckBox";
            } else if ("switch".equals(r) || "toggle".equals(r)) {
                return "android.widget.Switch";
            } else if ("radio".equals(r) || "radiobutton".equals(r)) {
                return "android.widget.RadioButton";
            } else if ("textfield".equals(r) || "text_field".equals(r) || "edittext".equals(r)
                    || "textinput".equals(r) || "input".equals(r)) {
                return "android.widget.EditText";
            } else if ("slider".equals(r) || "seekbar".equals(r)) {
                return "android.widget.SeekBar";
            } else if ("image".equals(r) || "icon".equals(r)) {
                return "android.widget.ImageView";
            } else if ("list".equals(r)) {
                return "android.widget.ListView";
            } else if ("scroll".equals(r) || "scrollview".equals(r)) {
                return "android.widget.ScrollView";
            } else if ("label".equals(r) || "text".equals(r) || "heading".equals(r)) {
                return "android.widget.TextView";
            } else if ("dialog".equals(r) || "window".equals(r) || "panel".equals(r)
                    || "container".equals(r) || "group".equals(r)) {
                return "android.view.ViewGroup";
            }
        }
        if (editable) {
            return "android.widget.EditText";
        }
        if (hasChecked) {
            return "android.widget.CheckBox";
        }
        if (clickable) {
            return "android.widget.Button";
        }
        return "android.view.View";
    }

    @TargetApi(23)
    @Override
    public void onProvideAssistContent(AssistContent outContent) {
        super.onProvideAssistContent(outContent);
        if (Build.VERSION.SDK_INT < 23 || outContent == null) {
            return;
        }
        try {
            JSONArray nodes = parseScreenNodes();
            JSONObject payload = new JSONObject();
            payload.put("@type", "SoftwareApplication");
            payload.put("name", "Ro-Studio");
            payload.put("screenNodes", nodes);
            outContent.setStructuredData(payload.toString());
        } catch (Throwable ignored) {
        }
    }

    /**
     * Populates an Android {@link ViewStructure} hierarchy from Rust's current
     * semantic screen-node snapshot so Android OS, Assistant, and Screen Context
     * can inspect every visible label, button, and text field rendered by egui.
     */
    @TargetApi(23)
    public void onProvideVirtualStructure(ViewStructure structure) {
        if (Build.VERSION.SDK_INT < 23 || structure == null) {
            return;
        }
        JSONArray nodes = parseScreenNodes();
        int count = nodes.length();
        structure.setClassName("android.view.ViewGroup");
        if (count == 0) {
            structure.setChildCount(0);
            return;
        }

        SparseArray<JSONObject> byId = new SparseArray<JSONObject>(count);
        SparseArray<List<JSONObject>> childrenByParent = new SparseArray<List<JSONObject>>();
        List<JSONObject> roots = new ArrayList<JSONObject>();

        for (int i = 0; i < count; i++) {
            JSONObject obj = nodes.optJSONObject(i);
            if (obj == null) {
                continue;
            }
            byId.put(obj.optInt("id", i), obj);
        }

        for (int i = 0; i < count; i++) {
            JSONObject obj = nodes.optJSONObject(i);
            if (obj == null) {
                continue;
            }
            int parentId = obj.optInt("parent_id", -1);
            if (parentId >= 0 && byId.get(parentId) != null && parentId != obj.optInt("id", -1)) {
                List<JSONObject> siblings = childrenByParent.get(parentId);
                if (siblings == null) {
                    siblings = new ArrayList<JSONObject>();
                    childrenByParent.put(parentId, siblings);
                }
                siblings.add(obj);
            } else {
                roots.add(obj);
            }
        }

        HashSet<Integer> visited = new HashSet<Integer>();
        structure.setChildCount(roots.size());
        for (int i = 0; i < roots.size(); i++) {
            ViewStructure child = structure.newChild(i);
            populateVirtualStructureNode(child, roots.get(i), childrenByParent, visited);
        }
    }

    @TargetApi(23)
    private void populateVirtualStructureNode(
            ViewStructure out,
            JSONObject obj,
            SparseArray<List<JSONObject>> childrenByParent,
            HashSet<Integer> visited
    ) {
        if (out == null || obj == null) {
            return;
        }
        int id = obj.optInt("id", View.NO_ID);
        String role = obj.optString("role", "");
        String label = obj.optString("label", "");
        String value = obj.optString("value", "");
        int x = obj.optInt("x", 0);
        int y = obj.optInt("y", 0);
        int w = Math.max(0, obj.optInt("w", 0));
        int h = Math.max(0, obj.optInt("h", 0));
        boolean clickable = obj.optBoolean("clickable", false);
        boolean editable = obj.optBoolean("editable", false);
        boolean focused = obj.optBoolean("focused", false);
        boolean hasChecked = !obj.isNull("checked");
        boolean checked = hasChecked && obj.optBoolean("checked", false);

        out.setId(id, getPackageName(), "virtual", role.isEmpty() ? "node" : role);
        out.setClassName(mapRoleToClassName(role, editable, clickable, hasChecked));
        out.setDimens(x, y, 0, 0, w, h);
        out.setVisibility((w > 0 && h > 0) ? View.VISIBLE : View.INVISIBLE);
        out.setEnabled(true);
        out.setClickable(clickable);
        out.setFocusable(clickable || editable || focused);
        out.setFocused(focused);
        if (hasChecked) {
            out.setCheckable(true);
            out.setChecked(checked);
        }
        if (editable || !value.isEmpty()) {
            out.setText(value.isEmpty() ? label : value);
            if (!label.isEmpty()) {
                out.setContentDescription(label);
                if (editable) {
                    out.setHint(label);
                }
            }
        } else if (!label.isEmpty()) {
            out.setText(label);
            out.setContentDescription(label);
        }

        if (!visited.add(id)) {
            out.setChildCount(0);
            return;
        }
        List<JSONObject> children = childrenByParent.get(id);
        if (children == null || children.isEmpty()) {
            out.setChildCount(0);
            return;
        }
        out.setChildCount(children.size());
        for (int i = 0; i < children.size(); i++) {
            ViewStructure childStruct = out.newChild(i);
            populateVirtualStructureNode(childStruct, children.get(i), childrenByParent, visited);
        }
    }

    /**
     * Transparent, non-touch-intercepting overlay view that exposes Ro-Studio's
     * virtual Assist / Screen Context {@link ViewStructure} to Android API 23+.
     */
    private final class AccessibilityBridgeView extends View {
        AccessibilityBridgeView(Context context) {
            super(context);
        }

        @TargetApi(23)
        @Override
        public void onProvideVirtualStructure(ViewStructure structure) {
            super.onProvideVirtualStructure(structure);
            RoStudioActivity.this.onProvideVirtualStructure(structure);
        }
    }

    /**
     * Bridges Android's {@link AccessibilityNodeProvider} (TalkBack, UI Automator,
     * Switch Access) to Ro-Studio's native semantic screen-node snapshot.
     */
    private final class StudioAccessibilityNodeProvider extends AccessibilityNodeProvider {
        final View hostView;
        private int accessibilityFocusedId = AccessibilityNodeProvider.HOST_VIEW_ID;

        StudioAccessibilityNodeProvider(View hostView) {
            this.hostView = hostView;
        }

        @Override
        public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualViewId) {
            JSONArray nodes = parseScreenNodes();
            int count = nodes.length();
            SparseArray<JSONObject> byId = new SparseArray<JSONObject>(count);
            for (int i = 0; i < count; i++) {
                JSONObject obj = nodes.optJSONObject(i);
                if (obj != null) {
                    byId.put(obj.optInt("id", i), obj);
                }
            }

            if (virtualViewId == AccessibilityNodeProvider.HOST_VIEW_ID) {
                AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(hostView);
                hostView.onInitializeAccessibilityNodeInfo(info);
                info.setPackageName(getPackageName());
                info.setClassName("android.view.ViewGroup");
                for (int i = 0; i < count; i++) {
                    JSONObject obj = nodes.optJSONObject(i);
                    if (obj == null) {
                        continue;
                    }
                    int id = obj.optInt("id", i);
                    int parentId = obj.optInt("parent_id", -1);
                    if (parentId < 0 || byId.get(parentId) == null || parentId == id) {
                        info.addChild(hostView, id);
                    }
                }
                return info;
            }

            JSONObject obj = byId.get(virtualViewId);
            if (obj == null) {
                return null;
            }

            AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(hostView, virtualViewId);
            info.setPackageName(getPackageName());
            info.setSource(hostView, virtualViewId);

            int parentId = obj.optInt("parent_id", -1);
            if (parentId >= 0 && byId.get(parentId) != null && parentId != virtualViewId) {
                info.setParent(hostView, parentId);
            } else {
                info.setParent(hostView);
            }

            String role = obj.optString("role", "");
            String label = obj.optString("label", "");
            String value = obj.optString("value", "");
            int x = obj.optInt("x", 0);
            int y = obj.optInt("y", 0);
            int w = Math.max(0, obj.optInt("w", 0));
            int h = Math.max(0, obj.optInt("h", 0));
            boolean clickable = obj.optBoolean("clickable", false);
            boolean editable = obj.optBoolean("editable", false);
            boolean focused = obj.optBoolean("focused", false);
            boolean hasChecked = !obj.isNull("checked");
            boolean checked = hasChecked && obj.optBoolean("checked", false);

            info.setClassName(mapRoleToClassName(role, editable, clickable, hasChecked));
            if (editable || !value.isEmpty()) {
                info.setText(value.isEmpty() ? label : value);
                if (!label.isEmpty()) {
                    info.setContentDescription(label);
                }
            } else if (!label.isEmpty()) {
                info.setText(label);
                info.setContentDescription(label);
            }

            int[] hostLoc = new int[2];
            hostView.getLocationOnScreen(hostLoc);
            Rect screenBounds = new Rect(x, y, x + w, y + h);
            Rect parentBounds = new Rect(
                    x - hostLoc[0],
                    y - hostLoc[1],
                    x - hostLoc[0] + w,
                    y - hostLoc[1] + h
            );
            info.setBoundsInScreen(screenBounds);
            info.setBoundsInParent(parentBounds);
            info.setVisibleToUser(w > 0 && h > 0);
            info.setEnabled(true);
            info.setClickable(clickable);
            info.setFocusable(clickable || editable || focused);
            info.setFocused(focused);
            info.setEditable(editable);
            if (hasChecked) {
                info.setCheckable(true);
                info.setChecked(checked);
            }

            boolean isA11yFocused = (accessibilityFocusedId == virtualViewId);
            info.setAccessibilityFocused(isA11yFocused);
            if (clickable) {
                info.addAction(AccessibilityNodeInfo.ACTION_CLICK);
            }
            if (clickable || editable) {
                info.addAction(AccessibilityNodeInfo.ACTION_FOCUS);
            }
            if (isA11yFocused) {
                info.addAction(AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS);
            } else {
                info.addAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
            }

            for (int i = 0; i < count; i++) {
                JSONObject candidate = nodes.optJSONObject(i);
                if (candidate != null && candidate.optInt("parent_id", -1) == virtualViewId) {
                    int childId = candidate.optInt("id", i);
                    if (childId != virtualViewId) {
                        info.addChild(hostView, childId);
                    }
                }
            }

            return info;
        }

        @Override
        public boolean performAction(int virtualViewId, int action, Bundle arguments) {
            if (virtualViewId == AccessibilityNodeProvider.HOST_VIEW_ID) {
                return hostView.performAccessibilityAction(action, arguments);
            }
            String actionName;
            switch (action) {
                case AccessibilityNodeInfo.ACTION_CLICK:
                    actionName = "click";
                    break;
                case AccessibilityNodeInfo.ACTION_LONG_CLICK:
                    actionName = "long_click";
                    break;
                case AccessibilityNodeInfo.ACTION_FOCUS:
                    actionName = "focus";
                    break;
                case AccessibilityNodeInfo.ACTION_CLEAR_FOCUS:
                    actionName = "clear_focus";
                    break;
                case AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS:
                    accessibilityFocusedId = virtualViewId;
                    actionName = "accessibility_focus";
                    break;
                case AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS:
                    if (accessibilityFocusedId == virtualViewId) {
                        accessibilityFocusedId = AccessibilityNodeProvider.HOST_VIEW_ID;
                    }
                    actionName = "clear_accessibility_focus";
                    break;
                default:
                    return false;
            }
            try {
                return nativePerformAccessibilityAction(virtualViewId, actionName);
            } catch (Throwable ignored) {
                return false;
            }
        }

        @Override
        public AccessibilityNodeInfo findFocus(int focus) {
            if (focus == AccessibilityNodeInfo.FOCUS_ACCESSIBILITY
                    && accessibilityFocusedId != AccessibilityNodeProvider.HOST_VIEW_ID) {
                return createAccessibilityNodeInfo(accessibilityFocusedId);
            }
            if (focus == AccessibilityNodeInfo.FOCUS_INPUT) {
                JSONArray nodes = parseScreenNodes();
                for (int i = 0; i < nodes.length(); i++) {
                    JSONObject obj = nodes.optJSONObject(i);
                    if (obj != null && obj.optBoolean("focused", false)) {
                        return createAccessibilityNodeInfo(obj.optInt("id", i));
                    }
                }
            }
            return null;
        }
    }
}
