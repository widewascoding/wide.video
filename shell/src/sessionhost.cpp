#include "sessionhost.h"

#include "processutil.h"

#include <QCoreApplication>
#include <QJsonDocument>
#include <QDir>
#include <QElapsedTimer>
#include <QFile>
#include <QFileInfo>
#include <QJsonObject>
#include <QMetaObject>
#include <QStandardPaths>
#include <QTemporaryFile>
#include <QThread>
#include <thread>

SessionHost::~SessionHost() {
    stop();
}

QString SessionHost::defaultWidevideoPath() {
    const QString fromEnv = qEnvironmentVariable("WIDEVIDEO_EXE");
    if (!fromEnv.isEmpty() && QFileInfo::exists(fromEnv)) {
        return fromEnv;
    }
    const QString appDir = QCoreApplication::applicationDirPath();
    const QStringList candidates{
        appDir + QStringLiteral("/widevideo.exe"),
        // Launch copy at the repository root (mirrored by tools\shell\build.ps1).
        appDir + QStringLiteral("/target/debug/widevideo.exe"),
        appDir + QStringLiteral("/target/release/widevideo.exe"),
        // Build tree copy at build\shell\widevideo-shell.exe.
        appDir + QStringLiteral("/../../target/debug/widevideo.exe"),
        appDir + QStringLiteral("/../../target/release/widevideo.exe"),
    };
    for (const QString &candidate : candidates) {
        if (QFileInfo::exists(candidate)) {
            return QDir::cleanPath(candidate);
        }
    }
    const QString onPath = QStandardPaths::findExecutable(QStringLiteral("widevideo"));
    return onPath.isEmpty() ? QStringLiteral("widevideo.exe") : onPath;
}

bool SessionHost::createSession(const QString &widevideoExe, const QString &projectFile,
                                const QString &sessionDir, QString *error) {
    QProcess process;
    ProcessUtil::hideChildWindow(process);
    process.start(widevideoExe, {QStringLiteral("session"), QStringLiteral("init"),
                            projectFile, sessionDir});
    if (!process.waitForStarted(5000)) {
        if (error) {
            *error = QStringLiteral("cannot start %1: %2").arg(widevideoExe, process.errorString());
        }
        return false;
    }
    if (!process.waitForFinished(30000)) {
        process.kill();
        if (error) {
            *error = QStringLiteral("widevideo session init timed out");
        }
        return false;
    }
    if (process.exitStatus() != QProcess::NormalExit || process.exitCode() != 0) {
        if (error) {
            *error = QString::fromUtf8(process.readAllStandardError()).trimmed();
        }
        return false;
    }
    return true;
}

bool SessionHost::createSessionFromTemplate(const QString &widevideoExe, const QString &templateId,
                                            const QString &projectName, const QString &sessionDir,
                                            QString *error) {
    QProcess process;
    ProcessUtil::hideChildWindow(process);
    process.start(widevideoExe, {QStringLiteral("session"), QStringLiteral("new"), sessionDir,
                               QStringLiteral("--template"), templateId, QStringLiteral("--name"),
                               projectName});
    if (!process.waitForStarted(5000)) {
        if (error) {
            *error = QStringLiteral("cannot start %1: %2").arg(widevideoExe, process.errorString());
        }
        return false;
    }
    if (!process.waitForFinished(30000)) {
        process.kill();
        if (error) {
            *error = QStringLiteral("widevideo session new timed out");
        }
        return false;
    }
    if (process.exitStatus() != QProcess::NormalExit || process.exitCode() != 0) {
        if (error) {
            *error = QString::fromUtf8(process.readAllStandardError()).trimmed();
        }
        return false;
    }
    return true;
}

bool SessionHost::createSessionFromTemplateFile(const QString &widevideoExe,
                                                const QString &templateJson,
                                                const QString &projectName,
                                                const QString &sessionDir, QString *error) {
    QTemporaryFile templateFile(QDir(QDir::tempPath()).filePath(
        QStringLiteral("widevideo-template-XXXXXX.json")));
    if (!templateFile.open()) {
        if (error) {
            *error = QStringLiteral("cannot write the temporary project template");
        }
        return false;
    }
    templateFile.write(templateJson.toUtf8());
    templateFile.close();
    QProcess process;
    ProcessUtil::hideChildWindow(process);
    process.start(widevideoExe, {QStringLiteral("session"), QStringLiteral("new"), sessionDir,
                               QStringLiteral("--template-file"), templateFile.fileName(),
                               QStringLiteral("--name"), projectName});
    if (!process.waitForStarted(5000)) {
        if (error) {
            *error = QStringLiteral("cannot start %1: %2").arg(widevideoExe, process.errorString());
        }
        return false;
    }
    if (!process.waitForFinished(30000)) {
        process.kill();
        if (error) {
            *error = QStringLiteral("widevideo session new timed out");
        }
        return false;
    }
    if (process.exitStatus() != QProcess::NormalExit || process.exitCode() != 0) {
        if (error) {
            const QString stderrText = QString::fromUtf8(process.readAllStandardError()).trimmed();
            const QString stdoutText = QString::fromUtf8(process.readAllStandardOutput()).trimmed();
            *error = stderrText.isEmpty() ? stdoutText : stderrText;
        }
        return false;
    }
    return true;
}

bool SessionHost::restoreArchive(const QString &widevideoExe, const QString &archiveFile,
                                 const QString &outDir, QString *error) {
    QProcess process;
    ProcessUtil::hideChildWindow(process);
    process.start(widevideoExe, {QStringLiteral("session"), QStringLiteral("restore-archive"),
                               archiveFile, QStringLiteral("--out"), outDir,
                               QStringLiteral("--json")});
    if (!process.waitForStarted(5000)) {
        if (error) {
            *error = QStringLiteral("cannot start %1: %2").arg(widevideoExe, process.errorString());
        }
        return false;
    }
    if (!process.waitForFinished(60000)) {
        process.kill();
        if (error) {
            *error = QStringLiteral("widevideo session restore-archive timed out");
        }
        return false;
    }
    if (process.exitStatus() != QProcess::NormalExit || process.exitCode() != 0) {
        if (error) {
            const QString stderrText = QString::fromUtf8(process.readAllStandardError()).trimmed();
            const QString stdoutText = QString::fromUtf8(process.readAllStandardOutput()).trimmed();
            *error = stderrText.isEmpty() ? stdoutText : stderrText;
        }
        return false;
    }
    return true;
}

bool SessionHost::start(const QString &widevideoExe, const QString &sessionDir, QString *error) {
    stop();
    m_widevideoExe = widevideoExe;
    m_sessionDir = sessionDir;
    QFile::remove(sessionDir + QStringLiteral("/server.json"));

    m_process = new QProcess();
    ProcessUtil::hideChildWindow(*m_process);
    m_process->setProcessChannelMode(QProcess::ForwardedErrorChannel);
    m_process->start(widevideoExe, {QStringLiteral("serve"), sessionDir});
    if (!m_process->waitForStarted(5000)) {
        if (error) {
            *error = QStringLiteral("cannot start %1: %2").arg(widevideoExe, m_process->errorString());
        }
        stop();
        return false;
    }

    QElapsedTimer timer;
    timer.start();
    QString lastError;
    while (timer.elapsed() < 10000) {
        if (m_process->state() == QProcess::NotRunning) {
            lastError = QString::fromUtf8(m_process->readAllStandardError()).trimmed();
            break;
        }
        if (QFile::exists(sessionDir + QStringLiteral("/server.json"))) {
            if (m_rpc.attach(sessionDir, &lastError)) {
                return true;
            }
        }
        QThread::msleep(50);
    }
    if (error) {
        *error = QStringLiteral("could not attach to widevideo serve for %1: %2")
                     .arg(sessionDir, lastError.isEmpty() ? QStringLiteral("timed out") : lastError);
    }
    stop();
    return false;
}

void SessionHost::stop() {
    m_rpc.detach();
    if (m_process) {
        if (m_process->state() != QProcess::NotRunning) {
            m_process->terminate();
            if (!m_process->waitForFinished(1500)) {
                m_process->kill();
                m_process->waitForFinished(1500);
            }
        }
        delete m_process;
        m_process = nullptr;
    }
    if (!m_sessionDir.isEmpty()) {
        QFile::remove(m_sessionDir + QStringLiteral("/server.json"));
    }
}

void AsyncRpc::call(const QString &sessionDir, const QString &method, const QJsonObject &params,
                    QObject *context, Callback done) {
    QPointer<QObject> guard(context);
    std::thread worker([sessionDir, method, params, guard, done = std::move(done)]() mutable {
        RpcReply reply;
        if (sessionDir.isEmpty()) {
            reply.error = QStringLiteral("no session");
        } else {
            RpcClient client;
            QString error;
            if (!client.attach(sessionDir, &error)) {
                reply.error = error;
            } else {
                reply = client.call(method, params);
                client.detach();
            }
        }
        QObject *app = QCoreApplication::instance();
        if (!app || guard.isNull()) {
            return;
        }
        QMetaObject::invokeMethod(
            app,
            [guard, done = std::move(done), reply]() mutable {
                if (guard && done) {
                    done(reply);
                }
            },
            Qt::QueuedConnection);
    });
    worker.detach();
}
