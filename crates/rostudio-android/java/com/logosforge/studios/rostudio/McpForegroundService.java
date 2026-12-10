package com.logosforge.studios.rostudio;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.os.IBinder;
import android.util.Log;

/**
 * Foreground service that keeps the Ro-Studio process alive while the MCP bridge
 * or cloud relay tunnel is active in the background.
 */
public final class McpForegroundService extends Service {
    private static final String TAG = "RoStudioMcp";
    public static final String ACTION_START = "com.logosforge.studios.rostudio.action.MCP_START";
    public static final String ACTION_STOP = "com.logosforge.studios.rostudio.action.MCP_STOP";

    private static final String CHANNEL_ID = "rostudio_mcp_bridge";
    private static final String CHANNEL_NAME = "MCP Studio Bridge";
    private static final int NOTIFICATION_ID = 44755;

    /**
     * Starts the foreground service using the platform-appropriate API.
     */
    public static void start(Context context) {
        if (context == null) {
            return;
        }
        Intent intent = new Intent(context, McpForegroundService.class);
        intent.setAction(ACTION_START);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent);
            } else {
                context.startService(intent);
            }
        } catch (Throwable t) {
            Log.w(TAG, "Unable to start McpForegroundService", t);
        }
    }

    /**
     * Stops the foreground service if it is currently running.
     */
    public static void stop(Context context) {
        if (context == null) {
            return;
        }
        try {
            Intent intent = new Intent(context, McpForegroundService.class);
            intent.setAction(ACTION_STOP);
            context.stopService(intent);
        } catch (Throwable t) {
            Log.w(TAG, "Unable to stop McpForegroundService", t);
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        ensureNotificationChannel();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent != null ? intent.getAction() : null;
        if (ACTION_STOP.equals(action)) {
            stopForegroundAndSelf();
            return START_NOT_STICKY;
        }

        ensureNotificationChannel();
        Notification notification = buildNotification();
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(
                        NOTIFICATION_ID,
                        notification,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
            } else {
                startForeground(NOTIFICATION_ID, notification);
            }
        } catch (Throwable t) {
            // Android 12-15 ForegroundServiceStartNotAllowedException / SecurityException
            // (e.g. background launch restriction or dataSync quota exhausted).
            Log.w(TAG, "startForeground rejected by OS; stopping service cleanly", t);
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        return START_NOT_STICKY;
    }

    /**
     * Android 15 (API 35) dataSync foreground service 6-hour timeout callback.
     * Stopping cleanly here prevents RemoteServiceException crashes on Android 15+.
     */
    @Override
    public void onTimeout(int startId, int fgsType) {
        Log.i(TAG, "Foreground service timeout reached (fgsType=" + fgsType + "); stopping cleanly");
        stopForegroundAndSelf();
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        stopForegroundAndSelf();
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void stopForegroundAndSelf() {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                stopForeground(STOP_FOREGROUND_REMOVE);
            }
        } catch (Throwable ignored) {
        }
        stopSelf();
    }

    private void ensureNotificationChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager == null) {
            return;
        }
        NotificationChannel existing = manager.getNotificationChannel(CHANNEL_ID);
        if (existing != null) {
            return;
        }
        NotificationChannel channel = new NotificationChannel(
                CHANNEL_ID,
                CHANNEL_NAME,
                NotificationManager.IMPORTANCE_LOW);
        channel.setDescription("Keeps the Ro-Studio MCP server and relay tunnel active while backgrounded.");
        channel.setShowBadge(false);
        manager.createNotificationChannel(channel);
    }

    private Notification buildNotification() {
        int piFlags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            piFlags |= PendingIntent.FLAG_IMMUTABLE;
        }

        Intent launchIntent = new Intent(this, RoStudioActivity.class);
        launchIntent.setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT);
        PendingIntent contentIntent = PendingIntent.getActivity(this, 0, launchIntent, piFlags);

        Intent stopIntent = new Intent(this, McpForegroundService.class);
        stopIntent.setAction(ACTION_STOP);
        PendingIntent stopPendingIntent = PendingIntent.getService(this, 1, stopIntent, piFlags);

        Notification.Action stopAction = new Notification.Action.Builder(
                (Icon) null,
                "Stop",
                stopPendingIntent).build();

        Notification.Builder builder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL_ID)
                : new Notification.Builder(this);

        return builder
                .setContentTitle("Ro-Studio MCP Bridge Active")
                .setContentText("Listening for AI tool requests in the background.")
                .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setContentIntent(contentIntent)
                .addAction(stopAction)
                .build();
    }
}
