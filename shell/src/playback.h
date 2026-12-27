#pragma once

#include <QRect>
#include <QString>
#include <QStringList>
#include <QtGlobal>

class QProcess;

/// Real-time preview playback. The Qt SDK this shell builds against has no
/// QtMultimedia, so the host renders short, proxy-first preview clips
/// (`preview.playback`) and this player shows them with `ffplay`: a borderless
/// window is positioned over the project viewer, with sound, and exits on its
/// own when the clip ends. One clip is played at a time; the window re-opens
/// for the next chunk so playback can roll through a long timeline.
class PlaybackPlayer {
public:
    PlaybackPlayer();
    ~PlaybackPlayer();

    PlaybackPlayer(const PlaybackPlayer &) = delete;
    PlaybackPlayer &operator=(const PlaybackPlayer &) = delete;

    /// Locate `ffplay.exe`: explicit path, `WIDEVIDEO_FFPLAY`, the Kdenlive bin
    /// folder, the folder holding the running executable, then PATH.
    static QString resolveFfplay(const QString &explicitPath = QString());

    bool isAvailable() const;
    bool isRunning() const;

    /// Smoke tests drive the player without opening a real window: `start`
    /// then only records the command line and reports running.
    void setDryRun(bool dryRun) { m_dryRun = dryRun; }
    bool isDryRun() const { return m_dryRun; }

    /// Preview volume, 0..100. Muting is separate so unmuting restores the level.
    void setVolume(int volume) { m_volume = qBound(0, volume, 100); }
    int volume() const { return m_volume; }
    void setMuted(bool muted) { m_muted = muted; }
    bool isMuted() const { return m_muted; }

    /// Start playing `file`. `geometry` is the screen rectangle the player
    /// window should cover (the project viewer); an invalid rectangle lets
    /// ffplay open its own window. `startSeconds` and `durationSeconds` seek
    /// into the file (source playback honours In/Out without re-encoding).
    bool start(const QString &file, const QRect &geometry, QString *error = nullptr,
               double startSeconds = -1.0, double durationSeconds = -1.0);
    /// Stop and wait briefly for ffplay to exit.
    void stop();

    /// Command line of the most recent `start` (for the smoke test and tooltips).
    QStringList lastArgs() const { return m_lastArgs; }
    QString lastProgram() const { return m_program; }

private:
    QProcess *m_process = nullptr;
    QString m_program;
    QStringList m_lastArgs;
    bool m_dryRun = false;
    bool m_dryRunning = false;
    int m_volume = 100;
    bool m_muted = false;
};
