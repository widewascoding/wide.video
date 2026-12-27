#include "library.h"

#include "theme.h"

#include <cmath>

#include <QDir>
#include <QFileInfo>
#include <QPainter>
#include <QPainterPath>
#include <QPixmap>

namespace {

QString extensionOf(const QJsonObject &source) {
    const QString resource = source.value(QStringLiteral("resource")).toString();
    if (resource.startsWith(QLatin1Char('<')) || resource.isEmpty()) {
        return QString();
    }
    return QFileInfo(resource).suffix().toLower();
}

bool isAudioExtension(const QString &ext) {
    return ext == QStringLiteral("wav") || ext == QStringLiteral("mp3") || ext == QStringLiteral("flac")
        || ext == QStringLiteral("m4a") || ext == QStringLiteral("ogg") || ext == QStringLiteral("aac")
        || ext == QStringLiteral("opus");
}

} // namespace

namespace Library {

Kind kindFor(const QJsonObject &source) {
    const QString service = source.value(QStringLiteral("service")).toString().toLower();
    const QString ext = extensionOf(source);
    if (service == QStringLiteral("kdenlivetitle")) {
        return Title;
    }
    if (service == QStringLiteral("blipflash") || service == QStringLiteral("colour")
        || service == QStringLiteral("color") || service == QStringLiteral("count")
        || service == QStringLiteral("tone") || service == QStringLiteral("noise")) {
        return Other;
    }
    if (isAudioExtension(ext) || service.contains(QStringLiteral("audio"))) {
        return Audio;
    }
    if (service == QStringLiteral("avformat-novalidate") || service == QStringLiteral("avformat")
        || service == QStringLiteral("qimage") || service == QStringLiteral("pixbuf")) {
        return Video;
    }
    return Other;
}

QString kindName(Kind kind) {
    switch (kind) {
    case Video:
        return QStringLiteral("Video");
    case Audio:
        return QStringLiteral("Audio");
    case Title:
        return QStringLiteral("Title");
    default:
        return QStringLiteral("Generator");
    }
}

QString durationLabel(int frames, double fps) {
    if (frames <= 0) {
        return QString();
    }
    const int rate = qMax(1, static_cast<int>(fps + 0.5));
    const int totalSeconds = frames / rate;
    if (totalSeconds < 60) {
        return QStringLiteral("0:%1").arg(totalSeconds, 2, 10, QLatin1Char('0'));
    }
    const int minutes = totalSeconds / 60;
    const int seconds = totalSeconds % 60;
    if (minutes < 60) {
        return QStringLiteral("%1:%2").arg(minutes).arg(seconds, 2, 10, QLatin1Char('0'));
    }
    return QStringLiteral("%1:%2:%3")
        .arg(minutes / 60)
        .arg(minutes % 60, 2, 10, QLatin1Char('0'))
        .arg(seconds, 2, 10, QLatin1Char('0'));
}

bool favoriteFromExtra(const QJsonObject &extra) {
    const QString value = extra.value(QStringLiteral("widevideo:favorite")).toString().trimmed();
    return value == QLatin1String("1") || value.compare(QStringLiteral("true"), Qt::CaseInsensitive) == 0;
}

QStringList parseKeywords(const QString &raw) {
    QStringList keywords;
    const QStringList parts = raw.split(QLatin1Char(','));
    for (const QString &part : parts) {
        const QString keyword = part.trimmed();
        if (keyword.isEmpty()) {
            continue;
        }
        bool duplicate = false;
        for (const QString &existing : keywords) {
            if (existing.compare(keyword, Qt::CaseInsensitive) == 0) {
                duplicate = true;
                break;
            }
        }
        if (!duplicate) {
            keywords.append(keyword);
        }
    }
    return keywords;
}

QString normalizeKeywords(const QStringList &raw, QStringList *out) {
    constexpr int kMaxKeywords = 32;
    constexpr int kMaxKeywordChars = 40;
    QStringList keywords;
    for (const QString &item : raw) {
        const QString keyword = item.trimmed();
        if (keyword.isEmpty()) {
            return QStringLiteral("Keywords must not be empty.");
        }
        if (keyword.contains(QLatin1Char(','))) {
            return QStringLiteral("A keyword must not contain a comma.");
        }
        for (const QChar ch : keyword) {
            if (ch.category() == QChar::Other_Control) {
                return QStringLiteral("A keyword contains control characters.");
            }
        }
        if (keyword.size() > kMaxKeywordChars) {
            return QStringLiteral("A keyword is longer than %1 characters.").arg(kMaxKeywordChars);
        }
        bool duplicate = false;
        for (const QString &existing : keywords) {
            if (existing.compare(keyword, Qt::CaseInsensitive) == 0) {
                duplicate = true;
                break;
            }
        }
        if (!duplicate) {
            keywords.append(keyword);
        }
        if (keywords.size() > kMaxKeywords) {
            return QStringLiteral("A source can have at most %1 keywords.").arg(kMaxKeywords);
        }
    }
    if (out) {
        *out = keywords;
    }
    return QString();
}

QString encodeKeywords(const QStringList &keywords) {
    return keywords.join(QStringLiteral(", "));
}

QDateTime addedFromExtra(const QJsonObject &extra) {
    const QString raw = extra.value(QStringLiteral("widevideo:added")).toString().trimmed();
    if (raw.isEmpty()) {
        return QDateTime();
    }
    QDateTime parsed = QDateTime::fromString(raw, Qt::ISODateWithMs);
    if (!parsed.isValid()) {
        parsed = QDateTime::fromString(raw, Qt::ISODate);
    }
    return parsed;
}

QString detailsText(const QJsonObject &source, const QJsonObject &probe, int length, double fps) {
    const QString caption = source.value(QStringLiteral("caption")).toString();
    const QString id = source.value(QStringLiteral("id")).toString();
    const QString title = caption.isEmpty() ? id : caption;
    const QString resource = source.value(QStringLiteral("resource")).toString();
    QStringList parts;
    parts << title << kindName(kindFor(source));
    const QJsonObject video = probe.value(QStringLiteral("video")).toObject();
    if (!video.isEmpty()) {
        QStringList fields;
        const QString codec = video.value(QStringLiteral("codec")).toString();
        if (!codec.isEmpty()) {
            fields << codec.toUpper();
        }
        const int width = video.value(QStringLiteral("width")).toInt(0);
        const int height = video.value(QStringLiteral("height")).toInt(0);
        if (width > 0 && height > 0) {
            fields << QStringLiteral("%1x%2").arg(width).arg(height);
        }
        double rate = probe.value(QStringLiteral("fps")).toDouble(0.0);
        const QStringList rateParts =
            video.value(QStringLiteral("avg_frame_rate")).toString().split(QLatin1Char('/'));
        if (rate <= 0.0 && rateParts.size() == 2 && rateParts.at(1).toDouble() > 0.0) {
            rate = rateParts.at(0).toDouble() / rateParts.at(1).toDouble();
        }
        if (rate <= 0.0) {
            rate = fps;
        }
        if (rate > 0.0) {
            const bool whole = qAbs(rate - qRound(rate)) < 0.01;
            fields << QStringLiteral("%1 fps").arg(QString::number(rate, 'f', whole ? 0 : 2));
        }
        if (!fields.isEmpty()) {
            parts << fields.join(QLatin1Char(' '));
        }
    }
    const QJsonObject audio = probe.value(QStringLiteral("audio")).toObject();
    if (!audio.isEmpty()) {
        QStringList fields;
        fields << QStringLiteral("audio");
        const QString codec = audio.value(QStringLiteral("codec")).toString();
        if (!codec.isEmpty()) {
            fields << codec;
        }
        const int channels = audio.value(QStringLiteral("channels")).toInt(0);
        if (channels > 0) {
            fields << QStringLiteral("%1 ch").arg(channels);
        }
        parts << fields.join(QLatin1Char(' '));
    }
    const int effectiveLength = length > 0 ? length : probe.value(QStringLiteral("length_frames")).toInt(0);
    if (effectiveLength > 0) {
        parts << QStringLiteral("%1 frames").arg(effectiveLength);
    } else if (probe.value(QStringLiteral("duration")).toDouble(0.0) > 0.0) {
        parts << QStringLiteral("%1 s").arg(
            QString::number(probe.value(QStringLiteral("duration")).toDouble(), 'f', 2));
    }
    if (!resource.isEmpty() && !resource.startsWith(QLatin1Char('<'))) {
        // Archived sessions store media-relative resources; the probe reports
        // the resolved absolute file path, which is what the strip should show.
        const QString probedPath = probe.value(QStringLiteral("path")).toString();
        parts << QDir::toNativeSeparators(probedPath.isEmpty() ? resource : probedPath);
    } else if (resource.startsWith(QLatin1Char('<'))) {
        parts << QStringLiteral("built-in generator");
    }
    return parts.join(QStringLiteral(" | "));
}

LibraryDelegate::LibraryDelegate(QObject *parent)
    : QStyledItemDelegate(parent) {}

QSize LibraryDelegate::sizeHint(const QStyleOptionViewItem &option, const QModelIndex &index) const {
    Q_UNUSED(option);
    Q_UNUSED(index);
    // Compact browser cells like the reference: a small plain thumbnail with
    // a single caption line, five columns across a typical library panel.
    return QSize(58, 62);
}

void LibraryDelegate::paint(QPainter *painter, const QStyleOptionViewItem &option,
                            const QModelIndex &index) const {
    painter->save();
    painter->setRenderHint(QPainter::Antialiasing, true);
    painter->setRenderHint(QPainter::SmoothPixmapTransform, true);
    painter->setRenderHint(QPainter::TextAntialiasing, true);
    const Theme::Colors &c = Theme::colors();
    const bool dark = Theme::isDark();

    const QRect card = option.rect.adjusted(2, 2, -2, -2);
    const bool selected = option.state & QStyle::State_Selected;
    const bool hovered = option.state & QStyle::State_MouseOver;
    const bool focused = option.state & QStyle::State_HasFocus;
    // Flat tiles on the panel surface (the reference library has no card
    // boxes): only hover/selection adds a fill, and selection adds the accent
    // outline. Focus still draws a ring around the tile.
    const QColor cardFill = selected ? c.accentSoft : (hovered ? c.hoverBg : c.panelBg);

    QPainterPath cardPath;
    cardPath.addRoundedRect(QRectF(card).adjusted(0.5, 0.5, -0.5, -0.5), 5, 5);
    QColor cardBorder = selected ? c.accent : (hovered ? c.accent : c.panelBg);
    if (hovered && !selected) {
        cardBorder.setAlpha(150);
    }
    if (focused) {
        QColor ring = c.accent;
        ring.setAlpha(selected ? 110 : 150);
        painter->setPen(QPen(ring, 1.5));
        painter->setBrush(Qt::NoBrush);
        painter->drawRoundedRect(QRectF(card).adjusted(-1.0, -1.0, 1.0, 1.0), 6.5, 6.5);
    }
    painter->setPen(QPen(cardBorder, selected ? 1.5 : 1.0));
    painter->setBrush(cardFill);
    painter->drawPath(cardPath);

    // Plain thumbnail fills the tile; only a one-line caption sits under it.
    const QRect thumbRect(card.left() + 1, card.top() + 1, card.width() - 2, card.height() - 21);
    QPainterPath thumbPath;
    thumbPath.addRoundedRect(QRectF(thumbRect).adjusted(0.5, 0.5, -0.5, -0.5), 4, 4);
    painter->save();
    painter->setClipPath(thumbPath);
    const int kind = index.data(RoleKind).toInt();
    const QImage thumb = qvariant_cast<QImage>(index.data(RoleThumbnail));
    if (!thumb.isNull()) {
        const QImage scaledImage = thumb.scaled(thumbRect.size(), Qt::KeepAspectRatioByExpanding,
                                                Qt::SmoothTransformation);
        const QRect target(thumbRect.center().x() - scaledImage.width() / 2,
                           thumbRect.center().y() - scaledImage.height() / 2,
                           scaledImage.width(), scaledImage.height());
        painter->drawImage(target, scaledImage);
        // Gentle top sheen keeps the chips readable over bright footage.
        QLinearGradient sheen(thumbRect.topLeft(), QPointF(thumbRect.left(), thumbRect.top() + 26));
        sheen.setColorAt(0.0, QColor(0, 0, 0, 70));
        sheen.setColorAt(1.0, QColor(0, 0, 0, 0));
        painter->fillRect(QRect(thumbRect.left(), thumbRect.top(), thumbRect.width(), 26), sheen);
    } else {
        // Placeholder gradient tinted by kind, with a simple glyph.
        const QColor tint = kind == Audio ? c.audio : (kind == Video ? c.video : c.purple);
        QLinearGradient gradient(thumbRect.topLeft(), thumbRect.bottomRight());
        gradient.setColorAt(0.0, tint.darker(180));
        gradient.setColorAt(1.0, tint.darker(280));
        painter->fillRect(thumbRect, gradient);
        const QPointF centre = QRectF(thumbRect).center();
        if (kind == Audio) {
            // Waveform glyph scaled to the compact thumbnail width.
            const qreal midY = centre.y();
            const qreal span = qMax(12.0, thumbRect.width() - 14.0);
            const qreal step = span / 7.0;
            painter->setPen(QPen(QColor(255, 255, 255, 150), 1.6, Qt::SolidLine, Qt::RoundCap));
            for (int i = 0; i < 8; ++i) {
                const qreal x = thumbRect.left() + 7.0 + i * step;
                const qreal half = 2.0 + ((i * 37) % qMax(3, thumbRect.height() / 4));
                painter->drawLine(QPointF(x, midY - half), QPointF(x, midY + half));
            }
        } else if (kind == Title) {
            // Titles get a "T" glyph instead of the play button.
            QFont glyph = option.font;
            glyph.setPixelSize(qMax(12, thumbRect.height() / 2));
            glyph.setWeight(QFont::Bold);
            painter->setFont(glyph);
            painter->setPen(QColor(0, 0, 0, 70));
            painter->drawText(thumbRect.translated(0, 2), Qt::AlignCenter, QStringLiteral("T"));
            painter->setPen(QColor(255, 255, 255, 185));
            painter->drawText(thumbRect, Qt::AlignCenter, QStringLiteral("T"));
        } else {
            const qreal r = qBound(8.0, thumbRect.height() * 0.34, 16.0);
            painter->setPen(QPen(QColor(255, 255, 255, 70), 1.2));
            painter->setBrush(QColor(255, 255, 255, 30));
            painter->drawEllipse(centre, r, r);
            const qreal s = r / 16.0;
            QPainterPath play;
            play.moveTo(centre.x() - 4.5 * s, centre.y() - 7.0 * s);
            play.lineTo(centre.x() + 8.0 * s, centre.y());
            play.lineTo(centre.x() - 4.5 * s, centre.y() + 7.0 * s);
            play.closeSubpath();
            painter->setPen(Qt::NoPen);
            painter->setBrush(QColor(255, 255, 255, 210));
            painter->drawPath(play);
        }
    }
    painter->restore();
    painter->setPen(QPen(dark ? QColor(255, 255, 255, 26) : QColor(0, 0, 0, 26), 1));
    painter->setBrush(Qt::NoBrush);
    painter->drawPath(thumbPath);

    // Proxy chip in the thumbnail's top-left corner: a filled accent chip when
    // an editing proxy exists, a quiet outline chip when one can be built.
    const QString proxy = index.data(RoleProxy).toString();
    if (!proxy.isEmpty()) {
        QFont chipFont = option.font;
        chipFont.setPixelSize(Theme::kMinTextPx);
        chipFont.setWeight(QFont::Bold);
        painter->setFont(chipFont);
        const bool stale = proxy == QLatin1String("stale");
        const QString chipText = stale ? QStringLiteral("STALE") : QStringLiteral("PROXY");
        const int w = painter->fontMetrics().horizontalAdvance(chipText) + 7;
        const QRect chip(thumbRect.left() + 3, thumbRect.top() + 3, w, 12);
        QPainterPath chipPath;
        chipPath.addRoundedRect(QRectF(chip), 4.5, 4.5);
        if (proxy == QLatin1String("proxied")) {
            painter->fillPath(chipPath, c.accent);
            painter->setPen(dark ? QColor(0x0b, 0x12, 0x20) : QColor(255, 255, 255));
        } else if (stale) {
            // Amber warning chip: the source media changed after the proxy was
            // built, so the proxy needs a rebuild to match it again.
            painter->fillPath(chipPath, QColor(0xf6, 0xa2, 0x1a, 245));
            painter->setPen(QColor(0x1a, 0x15, 0x08));
        } else {
            painter->fillPath(chipPath, QColor(0, 0, 0, 150));
            painter->setPen(QPen(QColor(255, 255, 255, 80), 1));
            painter->drawPath(chipPath);
            painter->setPen(QColor(255, 255, 255, 215));
        }
        painter->drawText(chip, Qt::AlignCenter, chipText);
        painter->setFont(option.font);
    }

    // Favorite star in the thumbnail's top-right corner, on a dark disc so it
    // stays legible over bright footage.
    if (index.data(RoleFavorite).toBool()) {
        const QPointF centre(thumbRect.right() - 9.5, thumbRect.top() + 9.5);
        painter->setPen(Qt::NoPen);
        painter->setBrush(QColor(0, 0, 0, 120));
        painter->drawEllipse(centre, 6.5, 6.5);
        const qreal outer = 4.6;
        const qreal inner = 2.0;
        QPainterPath star;
        for (int i = 0; i < 10; ++i) {
            const qreal radius = (i % 2 == 0) ? outer : inner;
            const qreal angle = -M_PI / 2.0 + i * M_PI / 5.0;
            const QPointF point(centre.x() + radius * std::cos(angle),
                                centre.y() + radius * std::sin(angle));
            if (i == 0) {
                star.moveTo(point);
            } else {
                star.lineTo(point);
            }
        }
        star.closeSubpath();
        painter->setPen(QPen(QColor(0, 0, 0, 130), 0.8));
        painter->setBrush(QColor(0xff, 0xd2, 0x3f));
        painter->drawPath(star);
    }

    // Duration badge in the thumbnail's bottom-right corner.
    QString duration = index.data(RoleDurationText).toString();
    if (duration.isEmpty()) {
        duration = Library::durationLabel(index.data(RoleLength).toInt(), 25.0);
    }
    if (!duration.isEmpty() && !thumb.isNull()) {
        QFont bf = option.font;
        bf.setPixelSize(Theme::kMinTextPx);
        bf.setWeight(QFont::DemiBold);
        painter->setFont(bf);
        const QFontMetrics fm(bf);
        const int w = fm.horizontalAdvance(duration) + 7;
        const QRect badge(thumbRect.right() - w - 3, thumbRect.bottom() - 15, w, 12);
        QPainterPath badgePath;
        badgePath.addRoundedRect(QRectF(badge), 3.5, 3.5);
        painter->fillPath(badgePath, QColor(0, 0, 0, 180));
        painter->setPen(QColor(255, 255, 255, 238));
        painter->drawText(badge, Qt::AlignCenter, duration);
    }

    // Timeline usage count in the thumbnail's bottom-left corner: an accent
    // chip with the number of clips that reference this source.
    const int usage = index.data(RoleUsageCount).toInt();
    if (usage > 0) {
        QFont uf = option.font;
        uf.setPixelSize(Theme::kMinTextPx);
        uf.setWeight(QFont::Bold);
        painter->setFont(uf);
        const QString usedText = usage > 99 ? QStringLiteral("99+") : QString::number(usage);
        const int w = painter->fontMetrics().horizontalAdvance(usedText) + 8;
        const QRect badge(thumbRect.left() + 3, thumbRect.bottom() - 15, w, 12);
        QPainterPath badgePath;
        badgePath.addRoundedRect(QRectF(badge), 3.5, 3.5);
        painter->fillPath(badgePath, c.accent);
        painter->setPen(dark ? QColor(0x0b, 0x12, 0x20) : QColor(255, 255, 255));
        painter->drawText(badge, Qt::AlignCenter, usedText);
        painter->setFont(option.font);
    }

    // One-line caption under the thumbnail, like the reference browser.
    QFont captionFont = option.font;
    captionFont.setPixelSize(10);
    painter->setFont(captionFont);
    painter->setPen(selected ? c.text : c.textDim);
    const QRect captionRect(card.left() + 2, thumbRect.bottom() + 2, card.width() - 4, 15);
    painter->drawText(captionRect, Qt::AlignLeft | Qt::AlignVCenter,
                      painter->fontMetrics().elidedText(index.data(Qt::DisplayRole).toString(),
                                                        Qt::ElideRight, captionRect.width()));
    painter->restore();
}

} // namespace Library
