#include "keyframegraph.h"

#include <QJsonObject>
#include <QKeyEvent>
#include <QMouseEvent>
#include <QPainter>
#include <QPainterPath>
#include <QPen>
#include <QPolygonF>

#include <algorithm>
#include <cmath>

namespace {

bool sameValue(double a, double b) {
    return std::abs(a - b) < 1e-9;
}

} // namespace

KeyframeGraph::KeyframeGraph(QWidget *parent) : QWidget(parent) {
    setObjectName(QStringLiteral("keyframeGraph"));
    setFocusPolicy(Qt::StrongFocus);
    setMinimumHeight(150);
    setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Expanding);
    setToolTip(QStringLiteral("Keyframe curve: click to add a keyframe, drag to move, double-click or Delete to remove"));
}

void KeyframeGraph::setKeyframes(const QJsonArray &keyframes, int durationFrames) {
    m_points.clear();
    m_duration = std::max(1, durationFrames);
    for (const QJsonValue &value : keyframes) {
        const QJsonObject obj = value.toObject();
        const double v = obj.value(QStringLiteral("value")).toDouble();
        if (!std::isfinite(v)) {
            continue;
        }
        Point point;
        point.frame = std::clamp(obj.value(QStringLiteral("frame")).toInt(), 0, m_duration);
        point.value = v;
        const QString interpolation = obj.value(QStringLiteral("interpolation")).toString();
        point.interpolation = interpolation.isEmpty() ? QStringLiteral("linear") : interpolation;
        m_points.append(point);
    }
    std::sort(m_points.begin(), m_points.end(),
              [](const Point &a, const Point &b) { return a.frame < b.frame; });
    // Keep the first point at a duplicated frame.
    QVector<Point> unique;
    for (const Point &point : m_points) {
        if (unique.isEmpty() || unique.last().frame != point.frame) {
            unique.append(point);
        }
    }
    m_points = unique;
    m_selected = m_points.isEmpty() ? -1 : 0;
    m_autoRange = true;
    updateValueRange();
    update();
    emit selectionChanged();
}

QJsonArray KeyframeGraph::keyframes() const {
    QJsonArray array;
    for (const Point &point : m_points) {
        array.append(QJsonObject{
            {QStringLiteral("frame"), point.frame},
            {QStringLiteral("value"), point.value},
            {QStringLiteral("interpolation"), point.interpolation},
        });
    }
    return array;
}

int KeyframeGraph::selectedFrame() const {
    return (m_selected >= 0 && m_selected < m_points.size()) ? m_points.at(m_selected).frame : -1;
}

double KeyframeGraph::selectedValue() const {
    return (m_selected >= 0 && m_selected < m_points.size()) ? m_points.at(m_selected).value : 0.0;
}

void KeyframeGraph::selectIndex(int index) {
    const int next = (index >= 0 && index < m_points.size()) ? index : -1;
    if (next == m_selected) {
        return;
    }
    m_selected = next;
    update();
    emit selectionChanged();
}

bool KeyframeGraph::selectPrevious() {
    if (m_points.isEmpty()) {
        return false;
    }
    const int next = m_selected <= 0 ? m_points.size() - 1 : m_selected - 1;
    if (next == m_selected) {
        return false;
    }
    selectIndex(next);
    return true;
}

bool KeyframeGraph::selectNext() {
    if (m_points.isEmpty()) {
        return false;
    }
    const int next = m_selected < 0 || m_selected + 1 >= m_points.size() ? 0 : m_selected + 1;
    if (next == m_selected) {
        return false;
    }
    selectIndex(next);
    return true;
}

bool KeyframeGraph::addPoint(int frame, double value) {
    if (!std::isfinite(value)) {
        return false;
    }
    frame = std::clamp(frame, 0, m_duration);
    value = std::clamp(value, m_minValue, m_maxValue);
    for (int i = 0; i < m_points.size(); ++i) {
        if (m_points.at(i).frame == frame) {
            m_selected = i;
            if (!sameValue(m_points.at(i).value, value)) {
                m_points[i].value = value;
                updateValueRange();
                update();
                emit keyframesChanged();
            }
            emit selectionChanged();
            return true;
        }
    }
    Point point;
    point.frame = frame;
    point.value = value;
    int insertAt = 0;
    while (insertAt < m_points.size() && m_points.at(insertAt).frame < frame) {
        ++insertAt;
    }
    m_points.insert(insertAt, point);
    m_selected = insertAt;
    updateValueRange();
    update();
    emit keyframesChanged();
    emit selectionChanged();
    return true;
}

bool KeyframeGraph::moveSelected(int frame, double value) {
    if (m_selected < 0 || m_selected >= m_points.size() || !std::isfinite(value)) {
        return false;
    }
    frame = std::clamp(frame, 0, m_duration);
    if (m_selected > 0) {
        frame = std::max(frame, m_points.at(m_selected - 1).frame + 1);
    }
    if (m_selected + 1 < m_points.size()) {
        frame = std::min(frame, m_points.at(m_selected + 1).frame - 1);
    }
    frame = std::clamp(frame, 0, m_duration);
    value = std::clamp(value, m_minValue, m_maxValue);
    Point &point = m_points[m_selected];
    if (point.frame == frame && sameValue(point.value, value)) {
        return false;
    }
    point.frame = frame;
    point.value = value;
    update();
    emit keyframesChanged();
    return true;
}

bool KeyframeGraph::removeSelected() {
    if (m_selected < 0 || m_selected >= m_points.size() || m_points.size() <= 1) {
        return false;
    }
    m_points.removeAt(m_selected);
    m_selected = std::min(m_selected, static_cast<int>(m_points.size()) - 1);
    updateValueRange();
    update();
    emit keyframesChanged();
    emit selectionChanged();
    return true;
}

bool KeyframeGraph::setSelectedInterpolation(const QString &interpolation) {
    if (m_selected < 0 || m_selected >= m_points.size() || interpolation.isEmpty()) {
        return false;
    }
    if (m_points.at(m_selected).interpolation == interpolation) {
        return false;
    }
    m_points[m_selected].interpolation = interpolation;
    update();
    emit keyframesChanged();
    return true;
}

QString KeyframeGraph::selectedInterpolation() const {
    if (m_selected < 0 || m_selected >= m_points.size()) {
        return QStringLiteral("linear");
    }
    return m_points.at(m_selected).interpolation;
}

double KeyframeGraph::valueAt(int frame) const {
    if (m_points.isEmpty()) {
        return (m_minValue + m_maxValue) / 2.0;
    }
    if (frame <= m_points.first().frame) {
        return m_points.first().value;
    }
    if (frame >= m_points.last().frame) {
        return m_points.last().value;
    }
    for (int i = 0; i + 1 < m_points.size(); ++i) {
        const Point &a = m_points.at(i);
        const Point &b = m_points.at(i + 1);
        if (frame >= a.frame && frame < b.frame) {
            if (a.interpolation == QLatin1String("discrete")) {
                return a.value;
            }
            const double span = static_cast<double>(b.frame - a.frame);
            if (span <= 0.0) {
                return b.value;
            }
            const double t = static_cast<double>(frame - a.frame) / span;
            return a.value + (b.value - a.value) * t;
        }
    }
    return m_points.last().value;
}

void KeyframeGraph::setValueRange(double low, double high) {
    if (!std::isfinite(low) || !std::isfinite(high)) {
        return;
    }
    if (high - low < 1e-6) {
        high = low + 1.0;
    }
    m_autoRange = false;
    m_minValue = low;
    m_maxValue = high;
    update();
}

void KeyframeGraph::updateValueRange() {
    if (!m_autoRange) {
        return;
    }
    if (m_points.isEmpty()) {
        m_minValue = 0.0;
        m_maxValue = 1.0;
        return;
    }
    double low = m_points.first().value;
    double high = low;
    for (const Point &point : m_points) {
        low = std::min(low, point.value);
        high = std::max(high, point.value);
    }
    const double span = high - low;
    const double pad = std::max(span * 0.2, 0.25);
    m_minValue = low - pad;
    m_maxValue = high + pad;
}

QRectF KeyframeGraph::plotArea() const {
    return QRectF(rect()).adjusted(42, 10, -12, -22);
}

QPointF KeyframeGraph::toPixel(const Point &point) const {
    const QRectF area = plotArea();
    const double x = area.left()
        + (m_duration > 0 ? static_cast<double>(point.frame) / m_duration : 0.0) * area.width();
    const double span = m_maxValue - m_minValue;
    const double t = span > 0.0 ? (point.value - m_minValue) / span : 0.5;
    const double y = area.bottom() - t * area.height();
    return QPointF(x, y);
}

int KeyframeGraph::frameFromX(double x) const {
    const QRectF area = plotArea();
    if (area.width() <= 0.0) {
        return 0;
    }
    const double t = (x - area.left()) / area.width();
    return std::clamp(static_cast<int>(std::lround(t * m_duration)), 0, m_duration);
}

double KeyframeGraph::valueFromY(double y) const {
    const QRectF area = plotArea();
    if (area.height() <= 0.0) {
        return m_minValue;
    }
    const double t = (area.bottom() - y) / area.height();
    return std::clamp(m_minValue + t * (m_maxValue - m_minValue), m_minValue, m_maxValue);
}

int KeyframeGraph::pointAt(const QPointF &position) const {
    int best = -1;
    double bestDistance = 10.0;
    for (int i = 0; i < m_points.size(); ++i) {
        const QPointF pixel = toPixel(m_points.at(i));
        const double dx = pixel.x() - position.x();
        const double dy = pixel.y() - position.y();
        const double distance = std::sqrt(dx * dx + dy * dy);
        if (distance < bestDistance) {
            bestDistance = distance;
            best = i;
        }
    }
    return best;
}

void KeyframeGraph::paintEvent(QPaintEvent *) {
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);
    painter.setRenderHint(QPainter::TextAntialiasing, true);
    const QColor textColor = palette().color(QPalette::Text);
    const QColor dimColor = palette().color(QPalette::WindowText);
    const QColor gridColor = palette().color(QPalette::Mid);
    const QColor accent = palette().color(QPalette::Highlight);
    const QColor base = palette().color(QPalette::Base);
    painter.fillRect(rect(), base);
    const QRectF area = plotArea();
    if (area.width() < 20.0 || area.height() < 20.0) {
        return;
    }
    QPainterPath areaPath;
    areaPath.addRoundedRect(area, 8.0, 8.0);
    painter.setPen(QPen(gridColor, 1.0));
    painter.setBrush(base);
    painter.drawPath(areaPath);
    QFont small = font();
    small.setPixelSize(10);
    painter.setFont(small);
    const QColor labelColor = textColor;
    QColor hintColor = accent;
    hintColor.setAlpha(150);

    painter.save();
    painter.setClipPath(areaPath);
    // Horizontal value grid (five lines) with labels on the left.
    for (int i = 0; i <= 4; ++i) {
        const double t = i / 4.0;
        const double value = m_minValue + (m_maxValue - m_minValue) * t;
        const double y = area.bottom() - t * area.height();
        if (i > 0 && i < 4) {
            QPen dotPen(gridColor, 1.0, Qt::DotLine);
            painter.setPen(dotPen);
            painter.drawLine(QPointF(area.left(), y), QPointF(area.right(), y));
        }
        painter.setPen(labelColor);
        painter.drawText(QRectF(0.0, y - 8.0, area.left() - 6.0, 16.0),
                         Qt::AlignRight | Qt::AlignVCenter, QString::number(value, 'g', 3));
    }
    // Vertical frame grid at 0/25/50/75/100% with frame labels below.
    for (int i = 0; i <= 4; ++i) {
        const double t = i / 4.0;
        const double x = area.left() + t * area.width();
        if (i > 0 && i < 4) {
            QPen dotPen(gridColor, 1.0, Qt::DotLine);
            painter.setPen(dotPen);
            painter.drawLine(QPointF(x, area.top()), QPointF(x, area.bottom()));
        }
        painter.setPen(labelColor);
        painter.drawText(QRectF(x - 30.0, area.bottom() + 4.0, 60.0, 16.0), Qt::AlignHCenter | Qt::AlignTop,
                         QString::number(static_cast<int>(std::lround(m_duration * t))));
    }
    painter.restore();

    if (m_points.isEmpty()) {
        painter.setPen(hintColor);
        painter.drawText(area, Qt::AlignCenter, QStringLiteral("Click to add a keyframe"));
        return;
    }

    // Curve: sampled at each pixel so discrete (stepped) interpolation draws
    // as a staircase and linear segments stay straight.
    QPainterPath path;
    const int left = static_cast<int>(std::lround(area.left()));
    const int right = static_cast<int>(std::lround(area.right()));
    for (int px = left; px <= right; ++px) {
        const double t = area.width() > 0.0 ? (px - area.left()) / area.width() : 0.0;
        const int frame = std::clamp(static_cast<int>(std::lround(t * m_duration)), 0, m_duration);
        const double span = m_maxValue - m_minValue;
        const double vt = span > 0.0 ? (valueAt(frame) - m_minValue) / span : 0.5;
        const double y = std::clamp(area.bottom() - vt * area.height(), area.top(), area.bottom());
        if (px == left) {
            path.moveTo(px, y);
        } else {
            path.lineTo(px, y);
        }
    }
    painter.save();
    painter.setClipPath(areaPath);
    // Soft gradient wash under the curve.
    QPainterPath fillPath = path;
    if (right >= left) {
        fillPath.lineTo(right, area.bottom());
        fillPath.lineTo(left, area.bottom());
        fillPath.closeSubpath();
        QLinearGradient wash(0.0, area.top(), 0.0, area.bottom());
        QColor topTint = accent;
        topTint.setAlpha(64);
        QColor bottomTint = accent;
        bottomTint.setAlpha(0);
        wash.setColorAt(0.0, topTint);
        wash.setColorAt(1.0, bottomTint);
        painter.setPen(Qt::NoPen);
        painter.setBrush(wash);
        painter.drawPath(fillPath);
    }
    painter.setPen(QPen(accent, 2.0, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
    painter.setBrush(Qt::NoBrush);
    painter.drawPath(path);
    // Points: a halo for the selected handle, a clean outlined dot otherwise.
    for (int i = 0; i < m_points.size(); ++i) {
        const QPointF pixel = toPixel(m_points.at(i));
        const bool selected = i == m_selected;
        if (selected) {
            QColor halo = accent;
            halo.setAlpha(56);
            painter.setPen(Qt::NoPen);
            painter.setBrush(halo);
            painter.drawEllipse(pixel, 9.0, 9.0);
            painter.setPen(QPen(accent, 2.0));
            painter.setBrush(base);
            painter.drawEllipse(pixel, 5.0, 5.0);
        } else {
            painter.setPen(QPen(accent, 1.6));
            painter.setBrush(base);
            painter.drawEllipse(pixel, 4.2, 4.2);
        }
    }
    painter.restore();

    if (hasFocus()) {
        painter.setPen(QPen(accent, 2.0));
        painter.setBrush(Qt::NoBrush);
        painter.drawRoundedRect(QRectF(rect()).adjusted(1.0, 1.0, -1.0, -1.0), 8.0, 8.0);
    }
    Q_UNUSED(dimColor);
}

void KeyframeGraph::mousePressEvent(QMouseEvent *event) {
    if (event->button() != Qt::LeftButton) {
        QWidget::mousePressEvent(event);
        return;
    }
    setFocus(Qt::MouseFocusReason);
    const QPointF position = event->position();
    int index = pointAt(position);
    if (index >= 0) {
        selectIndex(index);
        m_dragging = true;
        return;
    }
    const QRectF area = plotArea();
    if (area.contains(position)) {
        addPoint(frameFromX(position.x()), valueFromY(position.y()));
        m_dragging = true;
    }
}

void KeyframeGraph::mouseMoveEvent(QMouseEvent *event) {
    if (!m_dragging || m_selected < 0) {
        QWidget::mouseMoveEvent(event);
        return;
    }
    const QPointF position = event->position();
    moveSelected(frameFromX(position.x()), valueFromY(position.y()));
}

void KeyframeGraph::mouseReleaseEvent(QMouseEvent *event) {
    if (event->button() == Qt::LeftButton) {
        m_dragging = false;
    }
    QWidget::mouseReleaseEvent(event);
}

void KeyframeGraph::mouseDoubleClickEvent(QMouseEvent *event) {
    if (event->button() == Qt::LeftButton) {
        const int index = pointAt(event->position());
        if (index >= 0) {
            selectIndex(index);
            removeSelected();
        }
        return;
    }
    QWidget::mouseDoubleClickEvent(event);
}

void KeyframeGraph::keyPressEvent(QKeyEvent *event) {
    if (event->key() == Qt::Key_Delete || event->key() == Qt::Key_Backspace) {
        removeSelected();
        return;
    }
    if (event->key() == Qt::Key_Left) {
        selectPrevious();
        return;
    }
    if (event->key() == Qt::Key_Right) {
        selectNext();
        return;
    }
    if (event->key() == Qt::Key_Home) {
        selectIndex(m_points.isEmpty() ? -1 : 0);
        return;
    }
    if (event->key() == Qt::Key_End) {
        selectIndex(m_points.isEmpty() ? -1 : m_points.size() - 1);
        return;
    }
    QWidget::keyPressEvent(event);
}
