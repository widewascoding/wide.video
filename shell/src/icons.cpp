#include "icons.h"

#include "theme.h"

#include <QAbstractButton>
#include <QAction>
#include <QDir>
#include <QFile>
#include <QHash>
#include <QIconEngine>
#include <QPainter>
#include <QPixmap>
#include <QToolButton>
#include <QSvgRenderer>

#include <cmath>

namespace {

QString normalizeName(const QString &raw) {
    QString name = raw.trimmed();
    if (name.startsWith(QStringLiteral(":/icons/"))) {
        name = name.mid(8);
    }
    if (name.endsWith(QStringLiteral(".svg"), Qt::CaseInsensitive)) {
        name.chop(4);
    }
    const int slash = name.lastIndexOf(QLatin1Char('/'));
    if (slash >= 0) {
        name = name.mid(slash + 1);
    }
    return name;
}

QByteArray svgSource(const QString &name) {
    static QHash<QString, QByteArray> cache;
    const QString key = normalizeName(name);
    auto it = cache.constFind(key);
    if (it != cache.constEnd()) {
        return it.value();
    }
    QFile file(QStringLiteral(":/icons/%1.svg").arg(key));
    QByteArray bytes;
    if (file.open(QIODevice::ReadOnly)) {
        bytes = file.readAll();
    }
    cache.insert(key, bytes);
    return bytes;
}

// Matches the %ONACCENT% token in theme.cpp.
QColor onAccentColor() {
    return Theme::isDark() ? QColor(0x0b, 0x12, 0x20) : QColor(0xff, 0xff, 0xff);
}

QColor resolveColor(QIcon::Mode mode, QIcon::State state, const QColor &fixedColor,
                    bool onAccentWhenChecked = false) {
    const Theme::Colors &c = Theme::colors();
    if (mode == QIcon::Disabled) {
        return c.textFaint;
    }
    if (fixedColor.isValid()) {
        return fixedColor;
    }
    if (state == QIcon::On) {
        return onAccentWhenChecked ? onAccentColor() : c.accent;
    }
    if (mode == QIcon::Selected) {
        return c.accent;
    }
    if (mode == QIcon::Active) {
        return c.text;
    }
    return c.textDim;
}

QSvgRenderer *rendererFor(const QString &name, const QColor &color) {
    if (color.alpha() == 0) {
        return nullptr;
    }
    // SVG colour is part of the key; the rendered pixmaps are cached below.
    static QHash<QString, QSvgRenderer *> renderers;
    const QString key = normalizeName(name) + QLatin1Char('|') + color.name(QColor::HexRgb);
    auto it = renderers.constFind(key);
    if (it != renderers.constEnd()) {
        return it.value();
    }
    QByteArray svg = svgSource(name);
    if (svg.isEmpty()) {
        renderers.insert(key, nullptr);
        return nullptr;
    }
    svg.replace("currentColor", color.name(QColor::HexRgb).toLatin1());
    auto *renderer = new QSvgRenderer(svg);
    if (!renderer->isValid()) {
        delete renderer;
        renderer = nullptr;
    }
    renderers.insert(key, renderer);
    return renderer;
}

/// QIconEngine that resolves the icon bytes lazily and re-colours them from
/// the current Theme::colors() on every paint, so toggling dark/light updates
/// already-installed icons without rebuilding the interface.
class ThemeIconEngine : public QIconEngine {
public:
    ThemeIconEngine(const QString &name, const QColor &fixedColor,
                    bool onAccentWhenChecked = false)
        : m_name(normalizeName(name)), m_fixed(fixedColor),
          m_onAccentWhenChecked(onAccentWhenChecked) {}

    void paint(QPainter *painter, const QRect &rect, QIcon::Mode mode, QIcon::State state) override {
        if (!painter) {
            return;
        }
        QSvgRenderer *renderer =
            rendererFor(m_name, resolveColor(mode, state, m_fixed, m_onAccentWhenChecked));
        if (!renderer) {
            return;
        }
        painter->save();
        painter->setRenderHint(QPainter::Antialiasing, true);
        painter->setRenderHint(QPainter::SmoothPixmapTransform, true);
        renderer->render(painter, QRectF(rect));
        painter->restore();
    }

    QPixmap pixmap(const QSize &size, QIcon::Mode mode, QIcon::State state) override {
        return scaledPixmap(size, mode, state, 1.0);
    }

    QPixmap scaledPixmap(const QSize &size, QIcon::Mode mode, QIcon::State state, qreal scale) override {
        if (size.isEmpty()) {
            return QPixmap();
        }
        const qreal dpr = scale > 0.0 ? scale : 1.0;
        QPixmap pm(QSize(static_cast<int>(std::ceil(size.width() * dpr)),
                         static_cast<int>(std::ceil(size.height() * dpr))));
        pm.fill(Qt::transparent);
        pm.setDevicePixelRatio(dpr);
        QPainter painter(&pm);
        paint(&painter, QRect(QPoint(0, 0), size), mode, state);
        painter.end();
        return pm;
    }

    QSize actualSize(const QSize &size, QIcon::Mode, QIcon::State) override {
        return size;
    }

    QIconEngine *clone() const override {
        return new ThemeIconEngine(m_name, m_fixed, m_onAccentWhenChecked);
    }

    QString key() const override {
        return QStringLiteral("widevideo-lucide:%1:%2%3")
            .arg(m_name, m_fixed.isValid() ? m_fixed.name(QColor::HexArgb) : QStringLiteral("theme"),
                 m_onAccentWhenChecked ? QStringLiteral(":onaccent") : QString());
    }

    bool isNull() override {
        return svgSource(m_name).isEmpty();
    }

private:
    QString m_name;
    QColor m_fixed;
    bool m_onAccentWhenChecked = false;
};

QStringList resourceNames() {
    QStringList result;
    const QDir dir(QStringLiteral(":/icons"));
    const QStringList files = dir.entryList({QStringLiteral("*.svg")}, QDir::Files, QDir::Name);
    for (const QString &file : files) {
        result.append(file.left(file.size() - 4));
    }
    return result;
}

} // namespace

namespace Icons {

QIcon icon(const QString &name) {
    const QString key = normalizeName(name);
    if (!has(key)) {
        return QIcon();
    }
    return QIcon(new ThemeIconEngine(key, QColor()));
}

QIcon icon(const QString &name, const QColor &fixedColor) {
    const QString key = normalizeName(name);
    if (!has(key)) {
        return QIcon();
    }
    return QIcon(new ThemeIconEngine(key, fixedColor));
}

QIcon toggleIcon(const QString &name) {
    const QString key = normalizeName(name);
    if (!has(key)) {
        return QIcon();
    }
    return QIcon(new ThemeIconEngine(key, QColor(), true));
}

bool has(const QString &name) {
    const QString key = normalizeName(name);
    if (key.isEmpty()) {
        return false;
    }
    return QFile::exists(QStringLiteral(":/icons/%1.svg").arg(key));
}

QStringList names() {
    return resourceNames();
}

int count() {
    return resourceNames().size();
}

QString resourcePath(const QString &name) {
    return QStringLiteral(":/icons/%1.svg").arg(normalizeName(name));
}

void setButtonIcon(QAbstractButton *button, const QString &name, int size, bool textBeside,
                   const QColor &fixedColor) {
    if (!button) {
        return;
    }
    const QIcon ico = fixedColor.isValid() ? icon(name, fixedColor) : icon(name);
    if (!ico.isNull()) {
        button->setIcon(ico);
        button->setIconSize(QSize(size, size));
    }
    if (auto *tool = qobject_cast<QToolButton *>(button)) {
        tool->setToolButtonStyle(textBeside ? Qt::ToolButtonTextBesideIcon : Qt::ToolButtonIconOnly);
    }
}

void setActionIcon(QAction *action, const QString &name) {
    if (!action) {
        return;
    }
    const QIcon ico = icon(name);
    if (!ico.isNull()) {
        action->setIcon(ico);
    }
}

void setActionIcon(QAction *action, const QString &name, bool onAccentWhenChecked) {
    if (!action) {
        return;
    }
    const QIcon ico = onAccentWhenChecked ? toggleIcon(name) : icon(name);
    if (!ico.isNull()) {
        action->setIcon(ico);
    }
}

} // namespace Icons
