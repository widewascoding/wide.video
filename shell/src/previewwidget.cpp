#include "previewwidget.h"

#include "theme.h"

#include <QFontMetrics>
#include <QMouseEvent>
#include <QPainter>
#include <QPainterPath>

PreviewWidget::PreviewWidget(QWidget *parent)
    : QWidget(parent) {
    setMinimumSize(240, 150);
    setAutoFillBackground(false);
    setMouseTracking(true);
    m_bufferTimer.setInterval(120);
    connect(&m_bufferTimer, &QTimer::timeout, this, [this] {
        if (m_buffering) {
            m_bufferElapsedMs = m_bufferClock.elapsed();
            update();
        }
    });
}

void PreviewWidget::showStill(const QImage &image, int frame) {
    m_image = image;
    m_frame = frame;
    m_message.clear();
    m_pending.clear();
    clampPan();
    update();
}

void PreviewWidget::showMessage(const QString &message) {
    m_image = QImage();
    m_message = message;
    m_pending.clear();
    m_pan = QPointF();
    update();
}

void PreviewWidget::setPendingMessage(const QString &message) {
    m_pending = message;
    if (!m_pending.isEmpty() && m_image.isNull()) {
        // The pending hint replaces a stale placeholder message.
        m_message.clear();
    }
    update();
}

void PreviewWidget::setFooterLabel(const QString &label) {
    m_footerLabel = label;
    update();
}

void PreviewWidget::setCompact(bool compact) {
    m_compact = compact;
    clampPan();
    update();
}

// ---------------------------------------------------------------------------
// Viewer zoom, pan and overlays

QRect PreviewWidget::contentArea() const {
    return m_compact ? rect().adjusted(10, 10, -10, -10)
                     : rect().adjusted(14, 12, -14, -36);
}

QSizeF PreviewWidget::displaySize(const QSize &areaSize) const {
    if (m_image.isNull()) {
        return QSizeF();
    }
    if (m_zoomMode == ZoomFit) {
        const QSize scaled = m_image.size().scaled(areaSize, Qt::KeepAspectRatio);
        return QSizeF(scaled);
    }
    QSizeF size(m_image.size());
    if (m_zoomMode == ZoomDouble) {
        size *= 2.0;
    }
    return size;
}

QRectF PreviewWidget::targetRect(const QRect &area) const {
    if (m_image.isNull()) {
        return QRectF();
    }
    const QSizeF scaled = displaySize(area.size());
    const double x = area.x() + (area.width() - scaled.width()) / 2.0 + m_pan.x();
    const double y = area.y() + (area.height() - scaled.height()) / 2.0 + m_pan.y();
    return QRectF(x, y, scaled.width(), scaled.height());
}

void PreviewWidget::clampPan() {
    if (m_image.isNull() || m_zoomMode == ZoomFit) {
        m_pan = QPointF();
        return;
    }
    const QRect area = contentArea();
    if (area.width() <= 0 || area.height() <= 0) {
        m_pan = QPointF();
        return;
    }
    const QSizeF scaled = displaySize(area.size());
    const double maxX = qMax(0.0, (scaled.width() - area.width()) / 2.0);
    const double maxY = qMax(0.0, (scaled.height() - area.height()) / 2.0);
    m_pan.setX(qBound(-maxX, maxX, m_pan.x()));
    m_pan.setY(qBound(-maxY, maxY, m_pan.y()));
}

void PreviewWidget::setZoomMode(ZoomMode mode) {
    if (m_zoomMode == mode) {
        return;
    }
    m_zoomMode = mode;
    if (mode == ZoomFit) {
        m_pan = QPointF();
    } else {
        clampPan();
    }
    updateCursor();
    update();
    emit zoomChanged(static_cast<int>(mode));
}

int PreviewWidget::zoomPercent() const {
    if (m_image.isNull()) {
        return m_zoomMode == ZoomDouble ? 200 : 100;
    }
    if (m_zoomMode == ZoomActual) {
        return 100;
    }
    if (m_zoomMode == ZoomDouble) {
        return 200;
    }
    const QRect area = contentArea();
    const QSizeF scaled = displaySize(area.size());
    return qMax(1, qRound(scaled.width() * 100.0 / m_image.width()));
}

QString PreviewWidget::zoomLabel() const {
    if (m_zoomMode == ZoomFit) {
        return QStringLiteral("Fit %1%").arg(zoomPercent());
    }
    return QStringLiteral("%1%").arg(zoomPercent());
}

void PreviewWidget::setPan(const QPointF &pan) {
    m_pan = pan;
    clampPan();
    update();
}

void PreviewWidget::panBy(const QPointF &delta) {
    setPan(m_pan + delta);
}

void PreviewWidget::resetPan() {
    m_pan = QPointF();
    update();
}

void PreviewWidget::setSafeAreaVisible(bool visible) {
    if (m_safeArea == visible) {
        return;
    }
    m_safeArea = visible;
    update();
}

void PreviewWidget::setCenterCrossVisible(bool visible) {
    if (m_centerCross == visible) {
        return;
    }
    m_centerCross = visible;
    update();
}

void PreviewWidget::setBuffering(bool buffering) {
    if (m_buffering == buffering) {
        return;
    }
    m_buffering = buffering;
    if (buffering) {
        m_bufferElapsedMs = 0;
        m_bufferClock.restart();
        m_bufferTimer.start();
    } else {
        m_bufferElapsedMs = m_bufferClock.isValid() ? m_bufferClock.elapsed() : 0;
        m_bufferTimer.stop();
    }
    update();
}

qint64 PreviewWidget::bufferingElapsedMs() const {
    if (m_buffering && m_bufferClock.isValid()) {
        return m_bufferClock.elapsed();
    }
    return m_bufferElapsedMs;
}

void PreviewWidget::setErrorBanner(const QString &message) {
    m_errorBanner = message;
    update();
}

void PreviewWidget::clearErrorBanner() {
    if (m_errorBanner.isEmpty()) {
        return;
    }
    m_errorBanner.clear();
    update();
}

QRect PreviewWidget::retryButtonRect() const {
    const QRect area = contentArea();
    if (area.width() < 120 || area.height() < 70) {
        return QRect();
    }
    const int height = 24;
    const int width = 62;
    return QRect(area.right() - 10 - width, area.top() + 10 + (36 - height) / 2, width, height);
}

void PreviewWidget::setEmptyAction(const QString &text) {
    if (m_emptyAction == text) {
        return;
    }
    m_emptyAction = text;
    update();
}

QRect PreviewWidget::actionButtonRect() const {
    if (m_emptyAction.isEmpty()) {
        return QRect();
    }
    const QRect area = contentArea();
    if (area.width() < 80 || area.height() < 50) {
        return QRect();
    }
    QFont font = this->font();
    font.setPixelSize(m_compact ? 11 : 12);
    font.setWeight(QFont::DemiBold);
    const QFontMetrics metrics(font);
    const int width = qMin(area.width() - 24, metrics.horizontalAdvance(m_emptyAction) + 32);
    const int height = 28;
    const int top = qMin(area.bottom() - height - 10, area.center().y() + 16);
    return QRect(area.center().x() - width / 2, top, width, height);
}

void PreviewWidget::updateCursor() {
    if (m_dragging) {
        setCursor(Qt::ClosedHandCursor);
    } else if (!m_image.isNull() && m_zoomMode != ZoomFit) {
        setCursor(Qt::OpenHandCursor);
    } else {
        unsetCursor();
    }
}

// ---------------------------------------------------------------------------
// Painting

void PreviewWidget::paintEvent(QPaintEvent *event) {
    Q_UNUSED(event);
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);
    painter.setRenderHint(QPainter::TextAntialiasing, true);
    const Theme::Colors &c = Theme::colors();
    const QFont baseFont = painter.font();
    const bool dark = Theme::isDark();
    painter.fillRect(rect(), c.viewerBg);

    const QRect area = contentArea();
    const bool hasFrame = !m_image.isNull();
    const bool showPlaceholder = !hasFrame
        && (!m_message.isEmpty() || !m_pending.isEmpty() || !m_emptyAction.isEmpty());
    const QString placeholderText = m_message.isEmpty() ? m_pending : m_message;
    if (hasFrame) {
        clampPan();
    }

    // Empty viewers get a calm, rounded "screen" panel so the dock never looks
    // like a hole in the layout.
    if (showPlaceholder && area.width() > 40 && area.height() > 40) {
        const QRectF panel = QRectF(area).adjusted(0.5, 0.5, -0.5, -0.5);
        QColor fill = dark ? c.viewerBg.lighter(126) : QColor(0x24, 0x29, 0x32);
        painter.setPen(QPen(dark ? c.line : QColor(255, 255, 255, 30), 1, Qt::DashLine));
        painter.setBrush(fill);
        painter.drawRoundedRect(panel, 10, 10);
    }

    if (hasFrame) {
        const QRectF frame = targetRect(area);
        painter.save();
        QPainterPath areaClip;
        areaClip.addRoundedRect(QRectF(area), 6.0, 6.0);
        painter.setClipPath(areaClip);
        painter.setRenderHint(QPainter::SmoothPixmapTransform, true);
        if (m_zoomMode == ZoomFit) {
            const QRectF backdrop = frame.adjusted(-4.0, -4.0, 4.0, 4.0);
            // Soft drop shadow: stacked translucent rounded rects behind the frame.
            painter.setPen(Qt::NoPen);
            for (int i = 4; i >= 1; --i) {
                painter.setBrush(QColor(0, 0, 0, 16));
                painter.drawRoundedRect(backdrop.adjusted(-i, -i + 1, i, i + 1), 8.0 + i, 8.0 + i);
            }
            // Cinema matte behind the picture, then the picture itself clipped to a
            // rounded rectangle so the framing reads as one object.
            painter.setPen(Qt::NoPen);
            painter.setBrush(QColor(0, 0, 0, dark ? 168 : 130));
            painter.drawRoundedRect(backdrop, 8.0, 8.0);
            QPainterPath clip;
            clip.addRoundedRect(frame, 5.0, 5.0);
            painter.save();
            painter.setClipPath(clip);
            painter.drawImage(frame, m_image);
            painter.restore();
            painter.setPen(QPen(dark ? QColor(255, 255, 255, 30) : QColor(255, 255, 255, 46), 1));
            painter.setBrush(Qt::NoBrush);
            painter.drawRoundedRect(frame.adjusted(1.0, 1.0, -1.0, -1.0), 4.0, 4.0);
        } else {
            painter.setPen(Qt::NoPen);
            painter.setBrush(QColor(0, 0, 0, dark ? 168 : 130));
            painter.drawRect(QRectF(area));
            painter.drawImage(frame, m_image);
            painter.setPen(QPen(QColor(255, 255, 255, 34), 1));
            painter.setBrush(Qt::NoBrush);
            painter.drawRect(frame.adjusted(0.5, 0.5, -0.5, -0.5));
        }
        painter.restore();
    }

    if (hasFrame && (m_safeArea || m_centerCross)) {
        painter.save();
        painter.setClipRect(area);
        const QColor guide = dark ? QColor(255, 255, 255, 128) : QColor(18, 22, 30, 118);
        if (m_safeArea) {
            QPen pen(guide, 1, Qt::DashLine);
            painter.setPen(pen);
            painter.setBrush(Qt::NoBrush);
            QRectF action(area);
            action.adjust(area.width() * 0.05, area.height() * 0.05,
                          -area.width() * 0.05, -area.height() * 0.05);
            QRectF title(area);
            title.adjust(area.width() * 0.10, area.height() * 0.10,
                         -area.width() * 0.10, -area.height() * 0.10);
            painter.drawRect(action);
            painter.drawRect(title);
        }
        if (m_centerCross) {
            QPen pen(guide, 1, Qt::DashDotLine);
            painter.setPen(pen);
            const QPointF centre = QRectF(area).center();
            painter.drawLine(QPointF(area.left(), centre.y()), QPointF(area.right(), centre.y()));
            painter.drawLine(QPointF(centre.x(), area.top()), QPointF(centre.x(), area.bottom()));
        }
        painter.restore();
    }

    if (showPlaceholder) {
        QFont font = baseFont;
        font.setPixelSize(m_compact ? 11 : 12);
        painter.setFont(font);
        painter.setPen(dark ? c.textDim : QColor(0xcf, 0xd7, 0xe3));
        QRect textRect = area.adjusted(18, 14, -18, -14);
        if (!m_emptyAction.isEmpty()) {
            textRect.setBottom(textRect.bottom() - 38);
        }
        if (!placeholderText.isEmpty()) {
            painter.drawText(textRect, Qt::AlignCenter | Qt::TextWordWrap, placeholderText);
        }
    }

    if (!m_emptyAction.isEmpty() && !hasFrame) {
        const QRect button = actionButtonRect();
        if (button.isValid()) {
            QFont font = baseFont;
            font.setPixelSize(m_compact ? 11 : 12);
            font.setWeight(QFont::DemiBold);
            painter.setFont(font);
            painter.setPen(Qt::NoPen);
            painter.setBrush(c.accent);
            painter.drawRoundedRect(QRectF(button), 7.0, 7.0);
            painter.setPen(dark ? QColor(0x0b, 0x12, 0x20) : QColor(0xff, 0xff, 0xff));
            painter.drawText(button, Qt::AlignCenter, m_emptyAction);
        }
    }

    if (!m_pending.isEmpty() && hasFrame) {
        // Keep the previous frame visible and show a small busy chip over its
        // lower-left corner so scrubbing still gives instant feedback.
        QFont font = baseFont;
        font.setPixelSize(10);
        font.setWeight(QFont::DemiBold);
        painter.setFont(font);
        const QFontMetrics metrics(font);
        const QSize textSize = metrics.size(Qt::TextSingleLine, m_pending);
        const QRect chip(area.left() + 12, area.bottom() - textSize.height() - 22,
                         textSize.width() + 30, textSize.height() + 12);
        painter.setPen(QPen(QColor(255, 255, 255, 38), 1));
        painter.setBrush(QColor(0, 0, 0, 190));
        painter.drawRoundedRect(QRectF(chip), 7, 7);
        // Small accent dot marks the busy state without an animated spinner.
        painter.setPen(Qt::NoPen);
        painter.setBrush(c.accent);
        painter.drawEllipse(QPointF(chip.left() + 10.0, chip.center().y() + 0.5), 2.6, 2.6);
        painter.setPen(QColor(0xf4, 0xf6, 0xfa));
        painter.drawText(chip.adjusted(18, 0, -6, 0), Qt::AlignVCenter | Qt::AlignLeft, m_pending);
    }

    if (m_buffering) {
        QFont font = baseFont;
        font.setPixelSize(11);
        font.setWeight(QFont::DemiBold);
        painter.setFont(font);
        const QFontMetrics metrics(font);
        const QString text = QStringLiteral("Buffering preview  %1 s")
                                 .arg(bufferingElapsedMs() / 1000.0, 0, 'f', 1);
        const QSize textSize = metrics.size(Qt::TextSingleLine, text);
        const int width = textSize.width() + 34;
        const int height = textSize.height() + 16;
        const QRect chip(area.center().x() - width / 2,
                         area.center().y() - height / 2 + (hasFrame ? 0 : -4),
                         width, height);
        painter.setPen(QPen(QColor(255, 255, 255, 44), 1));
        painter.setBrush(QColor(0x0c, 0x11, 0x18, 225));
        painter.drawRoundedRect(QRectF(chip), 9, 9);
        painter.setPen(Qt::NoPen);
        painter.setBrush(c.accent);
        painter.drawEllipse(QPointF(chip.left() + 13.0, chip.center().y() + 0.5), 3.0, 3.0);
        painter.setPen(QColor(0xf4, 0xf6, 0xfa));
        painter.drawText(chip.adjusted(22, 0, -8, 0), Qt::AlignVCenter | Qt::AlignLeft, text);
    }

    if (!m_errorBanner.isEmpty() && area.width() > 120 && area.height() > 70) {
        const QRect banner(area.left() + 10, area.top() + 10, area.width() - 20, 36);
        painter.setPen(QPen(QColor(0xf8, 0x71, 0x71, 190), 1));
        painter.setBrush(dark ? QColor(0x3a, 0x14, 0x18, 238) : QColor(0xfd, 0xec, 0xec, 245));
        painter.drawRoundedRect(QRectF(banner), 8, 8);
        QFont font = baseFont;
        font.setPixelSize(11);
        font.setWeight(QFont::DemiBold);
        painter.setFont(font);
        const QFontMetrics metrics(font);
        const QRect retry = retryButtonRect();
        const QRect textRect = banner.adjusted(12, 0, -(retry.width() + 18), 0);
        const QString text = metrics.elidedText(m_errorBanner, Qt::ElideRight, textRect.width());
        painter.setPen(dark ? QColor(0xfe, 0xe2, 0xe2) : QColor(0x7f, 0x1d, 0x1d));
        painter.drawText(textRect, Qt::AlignVCenter | Qt::AlignLeft, text);
        if (retry.isValid()) {
            painter.setPen(Qt::NoPen);
            painter.setBrush(QColor(0xdc, 0x26, 0x26));
            painter.drawRoundedRect(QRectF(retry), 6, 6);
            painter.setPen(QColor(0xff, 0xff, 0xff));
            painter.drawText(retry, Qt::AlignCenter, QStringLiteral("Retry"));
        }
    }

    if (!m_compact && !m_footerLabel.isEmpty()) {
        // Footer: quiet caption under the picture, only when one was set.
        const QRect footer(16, height() - 27, width() - 32, 18);
        QFont footerFont = baseFont;
        footerFont.setPixelSize(11);
        painter.setFont(footerFont);
        painter.setPen(c.textDim);
        painter.drawText(footer, Qt::AlignLeft | Qt::AlignVCenter,
                         painter.fontMetrics().elidedText(m_footerLabel, Qt::ElideRight, footer.width()));
    }
}

// ---------------------------------------------------------------------------
// Interaction: Retry banner, empty-state button, drag-to-pan

void PreviewWidget::mousePressEvent(QMouseEvent *event) {
    const QPoint pos = event->position().toPoint();
    if (event->button() == Qt::LeftButton) {
        if (hasErrorBanner() && retryButtonRect().contains(pos)) {
            emit retryRequested();
            event->accept();
            return;
        }
        if (m_image.isNull() && !m_emptyAction.isEmpty() && actionButtonRect().contains(pos)) {
            emit emptyActionRequested();
            event->accept();
            return;
        }
        if (!m_image.isNull() && m_zoomMode != ZoomFit) {
            m_dragging = true;
            m_dragStart = pos;
            m_dragPanStart = m_pan;
            updateCursor();
            event->accept();
            return;
        }
    }
    QWidget::mousePressEvent(event);
}

void PreviewWidget::mouseMoveEvent(QMouseEvent *event) {
    const QPoint pos = event->position().toPoint();
    if (m_dragging) {
        const QPoint delta = pos - m_dragStart;
        setPan(m_dragPanStart + QPointF(delta.x(), delta.y()));
        event->accept();
        return;
    }
    if ((hasErrorBanner() && retryButtonRect().contains(pos))
        || (m_image.isNull() && !m_emptyAction.isEmpty() && actionButtonRect().contains(pos))) {
        setCursor(Qt::PointingHandCursor);
    } else {
        updateCursor();
    }
    QWidget::mouseMoveEvent(event);
}

void PreviewWidget::mouseReleaseEvent(QMouseEvent *event) {
    if (m_dragging && event->button() == Qt::LeftButton) {
        m_dragging = false;
        updateCursor();
        event->accept();
        return;
    }
    QWidget::mouseReleaseEvent(event);
}

void PreviewWidget::leaveEvent(QEvent *event) {
    if (!m_dragging) {
        updateCursor();
    }
    QWidget::leaveEvent(event);
}
