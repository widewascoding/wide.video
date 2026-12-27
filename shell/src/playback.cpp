#include "playback.h"

#include "processutil.h"

#include <QCoreApplication>
#include <QDir>
#include <QFileInfo>
#include <QProcess>
#include <QStandardPaths>

namespace {

bool isExecutableFile(const QString &path) {
    if (path.isEmpty()) {
        return false;
    }
    const QFileInfo info(path);
    return info.exists() && info.isFile();
}

} // namespace

PlaybackPlayer::PlaybackPlayer() = default;

PlaybackPlayer::~PlaybackPlayer() {
    stop();
    delete m_process;
}

QString PlaybackPlayer::resolveFfplay(const QString &explicitPath) {
    if (isExecutableFile(explicitPath)) {
        return QDir::cleanPath(explicitPath);
    }
    const QString fromEnv = qEnvironmentVariable("WIDEVIDEO_FFPLAY");
    if (isExecutableFile(fromEnv)) {
        return QDir::cleanPath(fromEnv);
    }
    const QDir appDir(QCoreApplication::applicationDirPath());
    // Prefer the media runtime bundled with the portable package.
    const QString bundled = appDir.filePath(QStringLiteral("media/bin/ffplay.exe"));
    if (isExecutableFile(bundled)) {
        return QDir::cleanPath(bundled);
    }
    const QString sibling = appDir.filePath(QStringLiteral("ffplay.exe"));
    if (isExecutableFile(sibling)) {
        return QDir::cleanPath(sibling);
    }
    // Fall back to Kdenlive when it is installed on this machine.
    const QString kdenlive = QStringLiteral("C:/Program Files/Kdenlive/bin/ffplay.exe");
    if (isExecutableFile(kdenlive)) {
        return kdenlive;
    }
    return QStandardPaths::findExecutable(QStringLiteral("ffplay"));
}

bool PlaybackPlayer::isAvailable() const {
    return m_dryRun || !resolveFfplay().isEmpty();
}

bool PlaybackPlayer::isRunning() const {
    if (m_dryRunning) {
        return true;
    }
    return m_process && m_process->state() != QProcess::NotRunning;
}

bool PlaybackPlayer::start(const QString &file, const QRect &geometry, QString *error,
                           double startSeconds, double durationSeconds) {
    stop();
    if (file.isEmpty() || !QFileInfo::exists(file)) {
        if (error) {
            *error = QStringLiteral("playback clip not found: %1").arg(file);
        }
        return false;
    }
    QStringList args;
    args << QStringLiteral("-autoexit") << QStringLiteral("-loglevel")
         << QStringLiteral("error") << QStringLiteral("-noborder")
         << QStringLiteral("-window_title") << QStringLiteral("wide.video preview")
         << QStringLiteral("-volume") << QString::number(m_muted ? 0 : m_volume);
    if (geometry.isValid() && geometry.width() >= 32 && geometry.height() >= 32) {
        args << QStringLiteral("-left") << QString::number(geometry.left())
             << QStringLiteral("-top") << QString::number(geometry.top())
             << QStringLiteral("-x") << QString::number(geometry.width())
             << QStringLiteral("-y") << QString::number(geometry.height());
    }
    if (startSeconds > 0.0) {
        args << QStringLiteral("-ss") << QString::number(startSeconds, 'f', 3);
    }
    if (durationSeconds > 0.0) {
        args << QStringLiteral("-t") << QString::number(durationSeconds, 'f', 3);
    }
    args << QStringLiteral("-i") << QDir::toNativeSeparators(file);
    m_lastArgs = args;

    if (m_dryRun) {
        m_program = resolveFfplay();
        if (m_program.isEmpty()) {
            m_program = QStringLiteral("ffplay.exe");
        }
        m_dryRunning = true;
        return true;
    }
    m_program = resolveFfplay();
    if (m_program.isEmpty()) {
        if (error) {
            *error = QStringLiteral("ffplay was not found (use the portable package, install Kdenlive or set WIDEVIDEO_FFPLAY)");
        }
        return false;
    }
    if (!m_process) {
        m_process = new QProcess();
        ProcessUtil::hideChildWindow(*m_process);
        m_process->setProgram(m_program);
    }
    m_process->setProgram(m_program);
    m_process->setArguments(args);
    m_process->setStandardOutputFile(QProcess::nullDevice());
    m_process->setStandardErrorFile(QProcess::nullDevice());
    m_process->start();
    if (!m_process->waitForStarted(4000)) {
        if (error) {
            *error = QStringLiteral("could not start ffplay: %1").arg(m_process->errorString());
        }
        return false;
    }
    return true;
}

void PlaybackPlayer::stop() {
    m_dryRunning = false;
    if (m_process && m_process->state() != QProcess::NotRunning) {
        m_process->kill();
        m_process->waitForFinished(1500);
    }
}
