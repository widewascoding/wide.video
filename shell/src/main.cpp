#include "launcher.h"
#include "mainwindow.h"
#include "modalscrim.h"
#include "sessionhost.h"

#include <QApplication>
#include <QCommandLineParser>
#include <QFileInfo>
#include <QIcon>
#include <QTextStream>
#include <QTimer>

#include <memory>

int main(int argc, char *argv[]) {
    QApplication app(argc, argv);
    QApplication::setApplicationName(QStringLiteral("wide.video Shell"));
    QApplication::setOrganizationName(QStringLiteral("wide.video"));
    QApplication::setApplicationVersion(QStringLiteral("0.1.0"));
    QApplication::setWindowIcon(QIcon(QStringLiteral(":/app.png")));
    ModalScrim::install(app);

    QCommandLineParser parser;
    parser.setApplicationDescription(
        QStringLiteral("wide.video desktop shell (Qt 6) - launcher, bin, project monitor and timeline over the widevideo host"));
    parser.addHelpOption();
    parser.addVersionOption();
    // Note: "session" is reserved by Qt's own generic command-line options.
    const QCommandLineOption sessionOption(
        QStringLiteral("session-dir"), QStringLiteral("Open an existing session directory without showing the launcher."),
        QStringLiteral("dir"));
    const QCommandLineOption projectOption(
        QStringLiteral("project"), QStringLiteral("Create a session from a .kdenlive file and open it without showing the launcher."),
        QStringLiteral("file"));
    const QCommandLineOption widevideoOption(
        QStringLiteral("widevideo"), QStringLiteral("Path to widevideo.exe (overrides the launcher setting, a nearby build and WIDEVIDEO_EXE)."),
        QStringLiteral("path"));
    const QCommandLineOption smokeOption(
        QStringLiteral("smoke"), QStringLiteral("Run a scripted editor smoke test and save a window screenshot."),
        QStringLiteral("png"));
    const QCommandLineOption launcherOption(
        QStringLiteral("launcher"), QStringLiteral("Show the start launcher even when it is configured to be skipped."));
    const QCommandLineOption noLauncherOption(
        QStringLiteral("no-launcher"), QStringLiteral("Skip the start launcher and open the editor directly."));
    const QCommandLineOption launcherSmokeOption(
        QStringLiteral("launcher-smoke"), QStringLiteral("Run the scripted launcher smoke test and save a window screenshot."),
        QStringLiteral("png"));
    parser.addOption(sessionOption);
    parser.addOption(projectOption);
    parser.addOption(widevideoOption);
    parser.addOption(smokeOption);
    parser.addOption(launcherOption);
    parser.addOption(noLauncherOption);
    parser.addOption(launcherSmokeOption);
    parser.process(app);

    auto resolveWidevideo = [&]() {
        if (parser.isSet(widevideoOption)) {
            return parser.value(widevideoOption);
        }
        const QString saved = Launcher::savedWidevideoPath();
        if (!saved.isEmpty() && QFileInfo::exists(saved)) {
            return saved;
        }
        return SessionHost::defaultWidevideoPath();
    };
    QString widevideo = resolveWidevideo();

    // Launcher smoke runs headless under the offscreen platform and never
    // touches the editor or a live session.
    if (parser.isSet(launcherSmokeOption)) {
        return Launcher::runSmoke(parser.value(launcherSmokeOption), widevideo);
    }

    // Existing automation and explicit opens always bypass the launcher.
    const bool forceDirect = parser.isSet(projectOption) || parser.isSet(sessionOption)
        || parser.isSet(smokeOption) || parser.isSet(noLauncherOption);
    if (forceDirect) {
        std::unique_ptr<MainWindow> window(new MainWindow());
        window->setWidevideoPath(widevideo);
        window->setSmokeMode(parser.isSet(smokeOption));

        bool ok = true;
        QString error;
        if (parser.isSet(projectOption)) {
            ok = window->openProject(parser.value(projectOption), &error);
        } else if (parser.isSet(sessionOption)) {
            ok = window->openSession(parser.value(sessionOption), &error);
        }
        if (!ok) {
            QTextStream(stderr) << "widevideo-shell: " << error << "\n";
            return 2;
        }

        window->fitToScreen();
        window->show();
        if (parser.isSet(smokeOption)) {
            const QString png = parser.value(smokeOption);
            QTimer::singleShot(250, window.get(), [&window, png] { window->runSmoke(png); });
        }
        return app.exec();
    }

    // "Skip this launcher on startup" or "Open Last Project on Launch": reopen
    // the newest existing recent session directly; fall back to the launcher
    // when nothing usable exists.
    QString startupError;
    if (!parser.isSet(launcherOption)
        && (Launcher::defaultSkipLauncher() || Launcher::defaultOpenLast())) {
        const QString recentDir = Launcher::lastSessionDir();
        if (!recentDir.isEmpty()) {
            std::unique_ptr<MainWindow> window(new MainWindow());
            window->setWidevideoPath(widevideo);
            QString error;
            if (window->openSession(recentDir, &error)) {
                window->fitToScreen();
                window->show();
                return app.exec();
            }
            startupError = error;
        }
    }

    std::unique_ptr<LauncherWindow> launcher(new LauncherWindow());
    launcher->setWidevideoPath(widevideo);
    if (!startupError.isEmpty()) {
        launcher->showError(QStringLiteral("Could not reopen the most recent session: %1").arg(startupError));
    }
    std::unique_ptr<MainWindow> editor;

    QObject::connect(launcher.get(), &LauncherWindow::openRequested, launcher.get(), [&]() {
        const LauncherRequest request = launcher->pendingRequest();
        QString sessionDir;
        QString projectName;
        QString kind;
        QString error;
        if (!Launcher::prepareSession(request, widevideo, &sessionDir, &projectName, &kind, &error)) {
            launcher->showError(error);
            return;
        }
        std::unique_ptr<MainWindow> window(new MainWindow());
        window->setWidevideoPath(widevideo);
        if (!window->openSession(sessionDir, &error)) {
            launcher->showError(error.isEmpty()
                                    ? QStringLiteral("The editor could not open the session.")
                                    : error);
            return;
        }
        if (!launcher->isSmokeMode()) {
            Launcher::addRecent(projectName, sessionDir, kind);
        }
        editor = std::move(window);
        QObject::connect(editor.get(), &MainWindow::closed, launcher.get(), [&]() {
            // Show the launcher again before the editor finishes closing so
            // the app keeps running with the launcher as its main window.
            // Deleting the editor waits for the event loop; it is still inside
            // closeEvent while this signal runs.
            launcher->reloadRecents();
            launcher->show();
            launcher->raise();
            launcher->activateWindow();
            QTimer::singleShot(0, &app, [&editor]() { editor.reset(); });
        });
        launcher->hide();
        editor->fitToScreen();
        editor->show();
        editor->raise();
        editor->activateWindow();
    });
    QObject::connect(launcher.get(), &LauncherWindow::settingsChanged, launcher.get(), [&]() {
        if (!parser.isSet(widevideoOption)) {
            widevideo = launcher->widevideoPath();
        }
    });

    launcher->show();
    return app.exec();
}
