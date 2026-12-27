#pragma once

#include <QProcess>

#ifdef Q_OS_WIN
#include <qt_windows.h>

namespace ProcessUtil {

/// Start a console child (widevideo, ffplay) without flashing a console window.
/// GUI-subsystem parents still spawn console-subsystem children with a new
/// console unless CREATE_NO_WINDOW is set on the process creation flags.
inline void hideChildWindow(QProcess &process) {
    process.setCreateProcessArgumentsModifier([](QProcess::CreateProcessArguments *args) {
        if (args) {
            args->flags |= CREATE_NO_WINDOW;
        }
    });
}

} // namespace ProcessUtil
#else

namespace ProcessUtil {
inline void hideChildWindow(QProcess &) {}
} // namespace ProcessUtil

#endif
