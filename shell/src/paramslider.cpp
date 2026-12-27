#include "paramslider.h"

#include <QKeyEvent>
#include <QMouseEvent>
#include <QWheelEvent>

#include <algorithm>
#include <cmath>

namespace {

double modifierScale(Qt::KeyboardModifiers mods) {
    if (mods & Qt::ShiftModifier) {
        return 0.1;
    }
    if (mods & Qt::ControlModifier) {
        return 10.0;
    }
    return 1.0;
}

bool nearlyEqual(double a, double b) {
    return std::abs(a - b) <= 1e-9 * std::max(1.0, std::max(std::abs(a), std::abs(b)));
}

} // namespace

ParamSlider::ParamSlider(QWidget *parent) : QSlider(Qt::Horizontal, parent) {
    setRange(0, kTicks);
    setSingleStep(1);
    setPageStep(10);
    setFocusPolicy(Qt::StrongFocus);
    setMinimumHeight(16);
    setToolTip(QStringLiteral("Drag to adjust (Shift fine, Ctrl coarse); double-click for numeric entry"));
    connect(this, &QSlider::valueChanged, this, [this](int ticks) {
        if (m_suppress) {
            return;
        }
        applyInteractive(valueFor(ticks));
    });
}

void ParamSlider::configure(double minimum, double maximum, double step) {
    if (maximum <= minimum) {
        maximum = minimum + 1.0;
    }
    m_minimum = minimum;
    m_maximum = maximum;
    m_step = step > 0.0 ? step : (maximum - minimum) / 100.0;
    setDoubleValue(m_value);
}

double ParamSlider::fineStep() const { return m_step * 0.1; }
double ParamSlider::coarseStep() const { return m_step * 10.0; }

double ParamSlider::snapTo(double value, double quantum) const {
    value = std::clamp(value, m_minimum, m_maximum);
    if (quantum > 0.0) {
        value = m_minimum + std::round((value - m_minimum) / quantum) * quantum;
        value = std::clamp(value, m_minimum, m_maximum);
    }
    return value;
}

double ParamSlider::snap(double value) const { return snapTo(value, m_step); }

double ParamSlider::quantumFor(Qt::KeyboardModifiers mods) const {
    const double scale = modifierScale(mods);
    return m_step * (scale < 1.0 ? scale : 1.0);
}

int ParamSlider::ticksFor(double value) const {
    const double span = m_maximum - m_minimum;
    if (span <= 0.0) {
        return 0;
    }
    const double t = (std::clamp(value, m_minimum, m_maximum) - m_minimum) / span;
    return std::clamp(static_cast<int>(std::lround(t * kTicks)), 0, kTicks);
}

double ParamSlider::valueFor(int ticks) const {
    return snap(m_minimum + (m_maximum - m_minimum) * static_cast<double>(ticks) / kTicks);
}

void ParamSlider::setDoubleValue(double value) {
    m_value = snap(value);
    const int ticks = ticksFor(m_value);
    if (this->value() != ticks) {
        m_suppress = true;
        setValue(ticks);
        m_suppress = false;
    }
}

void ParamSlider::applyInteractive(double value) {
    value = std::clamp(value, m_minimum, m_maximum);
    if (nearlyEqual(value, m_value)) {
        const int ticks = ticksFor(m_value);
        if (this->value() != ticks) {
            m_suppress = true;
            setValue(ticks);
            m_suppress = false;
        }
        return;
    }
    m_value = value;
    const int ticks = ticksFor(m_value);
    if (this->value() != ticks) {
        m_suppress = true;
        setValue(ticks);
        m_suppress = false;
    }
    emit doubleValueChanged(m_value);
}

double ParamSlider::previewDrag(double startValue, double deltaFraction,
                                Qt::KeyboardModifiers mods) const {
    const double scale = modifierScale(mods);
    const double span = (m_maximum - m_minimum) * scale;
    return snapTo(startValue + deltaFraction * span, quantumFor(mods));
}

double ParamSlider::previewStep(double startValue, int direction,
                                Qt::KeyboardModifiers mods) const {
    const double scale = modifierScale(mods);
    return snapTo(startValue + direction * m_step * scale, quantumFor(mods));
}

void ParamSlider::mousePressEvent(QMouseEvent *event) {
    if (event->button() != Qt::LeftButton) {
        QSlider::mousePressEvent(event);
        return;
    }
    setFocus(Qt::MouseFocusReason);
    m_dragging = true;
    m_dragStartValue = m_value;
    m_dragStartX = event->position().x();
    event->accept();
}

void ParamSlider::mouseMoveEvent(QMouseEvent *event) {
    if (!m_dragging) {
        QSlider::mouseMoveEvent(event);
        return;
    }
    const double fraction = (event->position().x() - m_dragStartX) / std::max(1, width());
    const double scale = modifierScale(event->modifiers());
    const double value = snapTo(m_dragStartValue + fraction * (m_maximum - m_minimum) * scale,
                                quantumFor(event->modifiers()));
    applyInteractive(value);
    event->accept();
}

void ParamSlider::mouseReleaseEvent(QMouseEvent *event) {
    if (event->button() == Qt::LeftButton && m_dragging) {
        m_dragging = false;
        event->accept();
        emit dragFinished();
        return;
    }
    QSlider::mouseReleaseEvent(event);
}

void ParamSlider::mouseDoubleClickEvent(QMouseEvent *event) {
    if (event->button() == Qt::LeftButton) {
        m_dragging = false;
        event->accept();
        emit doubleClicked();
        return;
    }
    QSlider::mouseDoubleClickEvent(event);
}

void ParamSlider::wheelEvent(QWheelEvent *event) {
    const int delta = event->angleDelta().y();
    if (delta == 0) {
        event->ignore();
        return;
    }
    const int direction = delta > 0 ? 1 : -1;
    applyInteractive(previewStep(m_value, direction, event->modifiers()));
    event->accept();
}

void ParamSlider::keyPressEvent(QKeyEvent *event) {
    int direction = 0;
    switch (event->key()) {
    case Qt::Key_Left:
    case Qt::Key_Down:
        direction = -1;
        break;
    case Qt::Key_Right:
    case Qt::Key_Up:
        direction = 1;
        break;
    case Qt::Key_Home:
        applyInteractive(m_minimum);
        event->accept();
        return;
    case Qt::Key_End:
        applyInteractive(m_maximum);
        event->accept();
        return;
    default:
        QSlider::keyPressEvent(event);
        return;
    }
    applyInteractive(previewStep(m_value, direction, event->modifiers()));
    event->accept();
}
