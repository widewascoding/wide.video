#pragma once

#include <QJsonObject>
#include <QString>
#include <QStringList>

#include <cmath>

/// Frame <-> timecode helpers shared by the viewers, the transport strip and
/// the dialogs. Timecode is non-drop-frame HH:MM:SS:FF at the project's nominal
/// integer frame rate (fractions such as 29.97 are shown at their rounded rate).
namespace Timecode {

inline int nominalFps(double fps) {
    return qMax(1, static_cast<int>(std::lround(fps)));
}

inline QString format(int frame, double fps) {
    const int rate = nominalFps(fps);
    const int f = qMax(0, frame);
    const int totalSeconds = f / rate;
    const int ff = f % rate;
    const int ss = totalSeconds % 60;
    const int mm = (totalSeconds / 60) % 60;
    const int hh = totalSeconds / 3600;
    return QStringLiteral("%1:%2:%3:%4")
        .arg(hh, 2, 10, QLatin1Char('0'))
        .arg(mm, 2, 10, QLatin1Char('0'))
        .arg(ss, 2, 10, QLatin1Char('0'))
        .arg(ff, 2, 10, QLatin1Char('0'));
}

/// Parse `HH:MM:SS:FF`, `MM:SS:FF`, `SS:FF`, or a bare frame count. Semicolons
/// are accepted as separators. Returns false for empty or malformed input.
inline bool parse(const QString &text, double fps, int *frameOut) {
    QString cleaned = text.trimmed();
    if (cleaned.isEmpty()) {
        return false;
    }
    cleaned.replace(QLatin1Char(';'), QLatin1Char(':'));
    const QStringList parts = cleaned.split(QLatin1Char(':'));
    if (parts.size() > 4) {
        return false;
    }
    QList<int> numbers;
    for (const QString &part : parts) {
        const QString p = part.trimmed();
        if (p.isEmpty()) {
            return false;
        }
        bool ok = false;
        const int value = p.toInt(&ok);
        if (!ok || value < 0) {
            return false;
        }
        numbers.append(value);
    }
    const int rate = nominalFps(fps);
    int frames = 0;
    if (numbers.size() == 1) {
        frames = numbers.at(0);
    } else if (numbers.size() == 2) {
        frames = numbers.at(0) * rate + numbers.at(1);
    } else if (numbers.size() == 3) {
        frames = (numbers.at(0) * 60 + numbers.at(1)) * rate + numbers.at(2);
    } else {
        frames = ((numbers.at(0) * 60 + numbers.at(1)) * 60 + numbers.at(2)) * rate + numbers.at(3);
    }
    if (frameOut) {
        *frameOut = frames;
    }
    return true;
}

/// Parse an offset relative to the current playhead: `+10f` or `-10f` frames,
/// `-2s` seconds (fractions allowed), `+25` bare frames, or a signed timecode
/// such as `+0:12` / `-00:00:02:00`. `offsetFrames` receives the signed delta.
inline bool parseRelative(const QString &text, double fps, int *offsetFrames) {
    const QString cleaned = text.trimmed();
    if (cleaned.size() < 2) {
        return false;
    }
    const QChar sign = cleaned.at(0);
    if (sign != QLatin1Char('+') && sign != QLatin1Char('-')) {
        return false;
    }
    const QString body = cleaned.mid(1).trimmed();
    if (body.isEmpty()) {
        return false;
    }
    int frames = 0;
    const int rate = nominalFps(fps);
    if (body.endsWith(QLatin1Char('f'), Qt::CaseInsensitive)) {
        bool ok = false;
        const int value = body.left(body.size() - 1).trimmed().toInt(&ok);
        if (!ok || value < 0) {
            return false;
        }
        frames = value;
    } else if (body.endsWith(QLatin1Char('s'), Qt::CaseInsensitive)) {
        bool ok = false;
        const double value = body.left(body.size() - 1).trimmed().toDouble(&ok);
        if (!ok || value < 0.0) {
            return false;
        }
        frames = static_cast<int>(std::lround(value * rate));
    } else if (body.contains(QLatin1Char(':'))) {
        if (!parse(body, fps, &frames)) {
            return false;
        }
    } else {
        bool ok = false;
        const int value = body.toInt(&ok);
        if (!ok || value < 0) {
            return false;
        }
        frames = value;
    }
    if (offsetFrames) {
        *offsetFrames = sign == QLatin1Char('-') ? -frames : frames;
    }
    return true;
}

inline double profileFps(const QJsonObject &profile) {
    const QJsonObject rate = profile.value(QStringLiteral("frame_rate")).toObject();
    const double num = rate.value(QStringLiteral("num")).toDouble(25.0);
    const double den = rate.value(QStringLiteral("den")).toDouble(1.0);
    return den > 0.0 ? num / den : 25.0;
}

} // namespace Timecode
