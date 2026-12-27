#include "motion.h"

#include <QGuiApplication>
#include <QString>

#ifdef Q_OS_WIN
#include <qt_windows.h>
#endif

namespace Motion {

bool reduced() {
    if (QGuiApplication::platformName().compare(QStringLiteral("offscreen"), Qt::CaseInsensitive) == 0) {
        return true;
    }
#ifdef Q_OS_WIN
    BOOL animations = TRUE;
    if (SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &animations, 0)) {
        return animations == FALSE;
    }
#endif
    return false;
}

int duration(int ms) {
    return reduced() ? 0 : ms;
}

} // namespace Motion
