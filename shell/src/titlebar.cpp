#include "titlebar.h"

#include "theme.h"

#include <QAccessible>
#include <QCursor>
#include <QEvent>
#include <QFontMetrics>
#include <QHBoxLayout>
#include <QHelpEvent>
#include <QLayout>
#include <QMenuBar>
#include <QMouseEvent>
#include <QPainter>
#include <QPainterPath>
#include <QResizeEvent>
#include <QShowEvent>
#include <QToolBar>
#include <QToolButton>
#include <QToolTip>
#include <QWindow>

#ifdef Q_OS_WIN
#include <qt_windows.h>
#endif

namespace {

constexpr int kTitleBarHeight = 38;
constexpr qreal kLightRadius = 6.0;
constexpr qreal kLightFirstX = 18.0;
constexpr qreal kLightSpacing = 20.0;
constexpr qreal kLightHitRadius = 10.0;
constexpr int kLightButtonSize = 20;

const QColor kCloseColor(0xe5, 0x61, 0x4e);
const QColor kMinimizeColor(0xf1, 0xb7, 0x00);
const QColor kZoomColor(0x54, 0xc1, 0x00);

} // namespace

WindowTitleBar::WindowTitleBar(QMenuBar *menuBar, QWidget *parent, bool fixedWindow)
    : QWidget(parent)
    , m_menuBar(menuBar)
    , m_fixedWindow(fixedWindow) {
    setObjectName(QStringLiteral("windowTitleBar"));
    setMouseTracking(true);
    setFixedHeight(kTitleBarHeight);
    setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Fixed);
    setAccessibleName(QStringLiteral("Window title bar"));
    setAccessibleDescription(m_fixedWindow
        ? QStringLiteral("Fixed window controls: close and minimize. The window always fills the display.")
        : QStringLiteral("Traffic-light window controls: close, minimize and zoom. Drag the bar to move the window."));

    const int count = lightCount();
    const QString objectNames[3] = {
        QStringLiteral("titleBarClose"),
        QStringLiteral("titleBarMinimize"),
        QStringLiteral("titleBarZoom"),
    };
    for (int i = 0; i < count; ++i) {
        auto *button = new QToolButton(this);
        button->setObjectName(objectNames[i]);
        button->setProperty("titleBarLight", true);
        button->setFocusPolicy(Qt::TabFocus);
        button->setAttribute(Qt::WA_TransparentForMouseEvents, true);
        button->setFixedSize(kLightButtonSize, kLightButtonSize);
        button->installEventFilter(this);
        connect(button, &QToolButton::clicked, this, [this, i] { activateButton(i); });
        m_lightButtons[i] = button;
    }
    if (count > 1) {
        setTabOrder(m_lightButtons[0], m_lightButtons[1]);
    }
    if (count > 2) {
        setTabOrder(m_lightButtons[1], m_lightButtons[2]);
    }

    if (m_menuBar) {
        m_menuBar->setParent(this);
        m_menuBar->setNativeMenuBar(false);
        m_menuBar->setSizePolicy(QSizePolicy::Maximum, QSizePolicy::Preferred);
    }

    m_layout = new QHBoxLayout(this);
    // The left margin clears the traffic-light strip: three lights end at
    // x=74 (margin 82), two lights end at x=54 (margin 62).
    m_layout->setContentsMargins(count > 2 ? 82 : 62, 4, 8, 4);
    m_layout->setSpacing(6);
    if (m_menuBar) {
        m_layout->addWidget(m_menuBar, 0, Qt::AlignVCenter);
        setTabOrder(m_lightButtons[count - 1], m_menuBar);
    }
    m_layout->addStretch(1);
    layoutLightButtons();
    syncLightAccessibility();
}

void WindowTitleBar::setToolBar(QToolBar *toolBar) {
    if (m_toolBar == toolBar) {
        return;
    }
    if (m_toolBar) {
        m_layout->removeWidget(m_toolBar);
    }
    m_toolBar = toolBar;
    if (m_toolBar) {
        m_toolBar->setParent(this);
        // Layout order: traffic-lights margin, menu bar, tool bar, stretch.
        m_layout->insertWidget(1, m_toolBar, 0, Qt::AlignVCenter);
    }
}

void WindowTitleBar::addToolBar(QToolBar *toolBar, bool alignRight) {
    if (!toolBar) {
        return;
    }
    toolBar->setParent(this);
    if (alignRight) {
        // Append after the stretching gap so right groups hug the window edge.
        m_layout->addWidget(toolBar, 0, Qt::AlignVCenter);
    } else {
        // Traffic lights margin, menu bar, left toolbars, ..., stretch.
        int index = 1;
        if (m_menuBar) {
            index = m_layout->indexOf(m_menuBar) + 1;
        }
        while (index < m_layout->count()) {
            QToolBar *existing = qobject_cast<QToolBar *>(m_layout->itemAt(index)->widget());
            if (!existing) {
                break;
            }
            ++index;
        }
        m_layout->insertWidget(index, toolBar, 0, Qt::AlignVCenter);
    }
    if (!m_toolBar) {
        m_toolBar = toolBar;
    }
}

void WindowTitleBar::setTitleText(const QString &text) {
    if (m_titleText == text) {
        return;
    }
    m_titleText = text;
    update();
}

QSize WindowTitleBar::sizeHint() const {
    return QSize(760, kTitleBarHeight);
}

QPointF WindowTitleBar::lightCenter(int index) const {
    return QPointF(kLightFirstX + index * kLightSpacing, height() / 2.0);
}

int WindowTitleBar::buttonAt(const QPointF &pos) const {
    for (int i = 0; i < lightCount(); ++i) {
        const QPointF delta = pos - lightCenter(i);
        if (delta.x() * delta.x() + delta.y() * delta.y() <= kLightHitRadius * kLightHitRadius) {
            return i;
        }
    }
    return -1;
}

QRectF WindowTitleBar::buttonRect(int index) const {
    const QPointF center = lightCenter(index);
    return QRectF(center.x() - kLightHitRadius, 0.0, kLightHitRadius * 2.0, height());
}

bool WindowTitleBar::trafficAreaContains(const QPointF &pos) const {
    const qreal lastCenter = kLightFirstX + (lightCount() - 1) * kLightSpacing;
    return pos.x() >= 2.0 && pos.x() <= lastCenter + 16.0 && pos.y() >= 0.0 && pos.y() <= height();
}

void WindowTitleBar::updateHover(const QPointF &pos) {
    const int button = buttonAt(pos);
    const bool group = trafficAreaContains(pos);
    if (button == m_hoverButton && group == m_hoverGroup) {
        return;
    }
    m_hoverButton = button;
    m_hoverGroup = group;
    update();
}

void WindowTitleBar::activateButton(int index) {
    switch (index) {
    case 0:
        closeWindow();
        break;
    case 1:
        minimizeWindow();
        break;
    case 2:
        if (!m_fixedWindow) {
            toggleZoom();
        }
        break;
    default:
        break;
    }
}

void WindowTitleBar::closeWindow() {
    if (QWidget *w = window()) {
        w->close();
    }
}

void WindowTitleBar::minimizeWindow() {
    if (QWidget *w = window()) {
        w->showMinimized();
    }
}

void WindowTitleBar::toggleZoom() {
    QWidget *w = window();
    if (!w) {
        return;
    }
    if (w->isMaximized() || w->isFullScreen()) {
        w->showNormal();
    } else {
        w->showMaximized();
    }
    update();
}

QString WindowTitleBar::tooltipForButton(int index) const {
    switch (index) {
    case 0:
        return QStringLiteral("Close window (Alt+F4)");
    case 1:
        return QStringLiteral("Minimize window");
    case 2: {
        if (m_fixedWindow) {
            return QString();
        }
        const QWidget *w = window();
        return (w && (w->isMaximized() || w->isFullScreen()))
            ? QStringLiteral("Restore window")
            : QStringLiteral("Zoom window");
    }
    default:
        return QString();
    }
}

QString WindowTitleBar::accessibleDescriptionForButton(int index) const {
    switch (index) {
    case 0:
        return QStringLiteral("Close this window (Alt+F4)");
    case 1:
        return QStringLiteral("Minimize this window");
    case 2: {
        if (m_fixedWindow) {
            return QString();
        }
        const QWidget *w = window();
        return (w && (w->isMaximized() || w->isFullScreen()))
            ? QStringLiteral("Restore this window to its previous size")
            : QStringLiteral("Zoom this window to fill the screen");
    }
    default:
        return QString();
    }
}

void WindowTitleBar::layoutLightButtons() {
    for (int i = 0; i < 3; ++i) {
        if (!m_lightButtons[i]) {
            continue;
        }
        const QPointF center = lightCenter(i);
        const int size = kLightButtonSize;
        m_lightButtons[i]->setGeometry(QRect(qRound(center.x()) - size / 2,
                                             qRound(center.y()) - size / 2, size, size));
    }
}

void WindowTitleBar::syncLightAccessibility() {
    const QWidget *topLevel = window();
    const bool zoomed = topLevel && (topLevel->isMaximized() || topLevel->isFullScreen());
    const QString names[3] = {
        QStringLiteral("Close window"),
        QStringLiteral("Minimize window"),
        zoomed ? QStringLiteral("Restore window") : QStringLiteral("Zoom window"),
    };
    for (int i = 0; i < lightCount(); ++i) {
        QToolButton *button = m_lightButtons[i];
        if (!button) {
            continue;
        }
        const QString name = names[i];
        const QString description = accessibleDescriptionForButton(i);
        const bool nameChanged = button->accessibleName() != name;
        const bool descriptionChanged = button->accessibleDescription() != description;
        button->setAccessibleName(name);
        button->setAccessibleDescription(description);
        button->setToolTip(tooltipForButton(i));
        if (button->isVisible()) {
            if (nameChanged) {
                QAccessibleEvent event(button, QAccessible::NameChanged);
                QAccessible::updateAccessibility(&event);
            }
            if (descriptionChanged) {
                QAccessibleEvent event(button, QAccessible::DescriptionChanged);
                QAccessible::updateAccessibility(&event);
            }
        }
    }
}

void WindowTitleBar::paintEvent(QPaintEvent *event) {
    Q_UNUSED(event);
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);
    painter.setRenderHint(QPainter::TextAntialiasing, true);
    const Theme::Colors &c = Theme::colors();

    painter.fillRect(rect(), c.windowBg);
    // Hairline under the chrome separates the top bar from the panels below.
    QColor rule = c.line;
    rule.setAlpha(190);
    painter.setPen(QPen(rule, 1));
    painter.drawLine(0, height() - 1, width(), height() - 1);

    // The editor top bar is all icons: no window title text is painted. Dialog
    // bars pass a title and draw it centred, the way macOS captions sit over
    // the traffic lights.
    if (!m_titleText.isEmpty()) {
        QFont titleFont = font();
        titleFont.setPixelSize(13);
        titleFont.setWeight(QFont::DemiBold);
        painter.setFont(titleFont);
        painter.setPen(c.textDim);
        const QString elided = painter.fontMetrics().elidedText(
            m_titleText, Qt::ElideRight, qMax(0, width() - 160));
        painter.drawText(rect(), Qt::AlignCenter, elided);
    }

    // Traffic lights: close (red), minimize (yellow), zoom/restore (green).
    // The fixed editor window stops after minimize; dialogs keep the green
    // zoom/restore light because they stay resizable.
    const QColor fills[3] = {kCloseColor, kMinimizeColor, kZoomColor};
    const QWidget *topLevel = window();
    const bool zoomed = topLevel && (topLevel->isMaximized() || topLevel->isFullScreen());
    for (int i = 0; i < lightCount(); ++i) {
        const QPointF center = lightCenter(i);
        QColor fill = fills[i];
        if (m_pressedButton == i) {
            fill = fill.darker(116);
        } else if (m_hoverButton == i) {
            fill = fill.lighter(108);
        }
        painter.setPen(Qt::NoPen);
        painter.setBrush(fill);
        painter.drawEllipse(center, kLightRadius, kLightRadius);
        painter.setPen(QPen(QColor(0, 0, 0, 50), 0.8));
        painter.setBrush(Qt::NoBrush);
        painter.drawEllipse(center, kLightRadius, kLightRadius);

        // Keyboard focus ring for the transparent QToolButton layered over
        // this light. Drawn around the light so every light shares one shape.
        if (m_lightButtons[i] && m_lightButtons[i]->hasFocus()) {
            painter.setPen(QPen(c.accent, 2.0));
            painter.setBrush(Qt::NoBrush);
            painter.drawEllipse(center, kLightRadius + 3.0, kLightRadius + 3.0);
        }

        if (!(m_hoverGroup || m_hoverButton == i)) {
            continue;
        }
        QColor ink(0x1c, 0x1c, 0x1e, 170);
        if (i == 0) {
            // Close: small cross.
            painter.setPen(QPen(ink, 1.5, Qt::SolidLine, Qt::RoundCap));
            painter.drawLine(center + QPointF(-2.3, -2.3), center + QPointF(2.3, 2.3));
            painter.drawLine(center + QPointF(2.3, -2.3), center + QPointF(-2.3, 2.3));
        } else if (i == 1) {
            // Minimize: minus.
            painter.setPen(QPen(ink, 1.6, Qt::SolidLine, Qt::RoundCap));
            painter.drawLine(center + QPointF(-3.0, 0.0), center + QPointF(3.0, 0.0));
        } else if (zoomed) {
            // Restore: two overlapping frames.
            painter.setPen(QPen(ink, 1.2));
            painter.setBrush(Qt::NoBrush);
            painter.drawRect(QRectF(center.x() - 3.3, center.y() - 1.3, 4.3, 4.0));
            painter.drawRect(QRectF(center.x() - 1.0, center.y() - 2.9, 4.3, 4.0));
        } else {
            // Zoom: opposing triangles.
            painter.setPen(Qt::NoPen);
            painter.setBrush(ink);
            QPainterPath left;
            left.moveTo(center.x() - 3.1, center.y());
            left.lineTo(center.x() + 0.1, center.y() - 2.8);
            left.lineTo(center.x() + 0.1, center.y() + 2.8);
            left.closeSubpath();
            QPainterPath right;
            right.moveTo(center.x() + 3.1, center.y());
            right.lineTo(center.x() - 0.1, center.y() - 2.8);
            right.lineTo(center.x() - 0.1, center.y() + 2.8);
            right.closeSubpath();
            painter.drawPath(left);
            painter.drawPath(right);
        }
    }
}

void WindowTitleBar::mousePressEvent(QMouseEvent *event) {
    if (event->button() == Qt::LeftButton) {
        const int button = buttonAt(event->position());
        if (button >= 0) {
            m_pressedButton = button;
            update();
            event->accept();
            return;
        }
        if (m_fixedWindow) {
            // The fixed editor window fills the display and never moves.
            event->accept();
            return;
        }
        // Empty bar area: arm a drag; the actual move starts after a small
        // threshold so a double-click can still toggle maximize/restore.
        m_dragCandidate = true;
        m_pressGlobal = event->globalPosition();
        event->accept();
        return;
    }
    QWidget::mousePressEvent(event);
}

void WindowTitleBar::mouseMoveEvent(QMouseEvent *event) {
    updateHover(event->position());
    if (m_pressedButton >= 0 || !(event->buttons() & Qt::LeftButton)) {
        QWidget::mouseMoveEvent(event);
        return;
    }
    if (m_dragCandidate && !m_systemMoving && !m_manualMoving) {
        const QPointF delta = event->globalPosition() - m_pressGlobal;
        if (qAbs(delta.x()) + qAbs(delta.y()) > 4.0) {
            m_dragCandidate = false;
            QWidget *w = window();
            QWindow *handle = w ? w->windowHandle() : nullptr;
            if (handle && handle->startSystemMove()) {
                m_systemMoving = true;
            } else if (w) {
                m_manualMoving = true;
                m_manualOffset = event->globalPosition().toPoint() - w->frameGeometry().topLeft();
            }
        }
    }
    if (m_manualMoving) {
        if (QWidget *w = window()) {
            w->move(event->globalPosition().toPoint() - m_manualOffset);
        }
    }
    event->accept();
}

void WindowTitleBar::mouseReleaseEvent(QMouseEvent *event) {
    if (event->button() == Qt::LeftButton) {
        if (m_pressedButton >= 0) {
            const int pressed = m_pressedButton;
            m_pressedButton = -1;
            updateHover(event->position());
            update();
            if (buttonAt(event->position()) == pressed) {
                activateButton(pressed);
            }
            event->accept();
            return;
        }
        m_dragCandidate = false;
        m_systemMoving = false;
        m_manualMoving = false;
    }
    QWidget::mouseReleaseEvent(event);
}

void WindowTitleBar::mouseDoubleClickEvent(QMouseEvent *event) {
    if (m_fixedWindow) {
        QWidget::mouseDoubleClickEvent(event);
        return;
    }
    if (event->button() == Qt::LeftButton && buttonAt(event->position()) < 0) {
        m_dragCandidate = false;
        m_manualMoving = false;
        toggleZoom();
        event->accept();
        return;
    }
    QWidget::mouseDoubleClickEvent(event);
}

void WindowTitleBar::leaveEvent(QEvent *event) {
    if (m_hoverButton != -1 || m_hoverGroup) {
        m_hoverButton = -1;
        m_hoverGroup = false;
        update();
    }
    QWidget::leaveEvent(event);
}

void WindowTitleBar::showEvent(QShowEvent *event) {
    QWidget::showEvent(event);
    if (QWidget *w = window()) {
        w->installEventFilter(this);
    }
    layoutLightButtons();
    syncLightAccessibility();
    update();
}

void WindowTitleBar::resizeEvent(QResizeEvent *event) {
    QWidget::resizeEvent(event);
    layoutLightButtons();
}

bool WindowTitleBar::event(QEvent *event) {
    if (event->type() == QEvent::Enter) {
        updateHover(mapFromGlobal(QCursor::pos()));
    } else if (event->type() == QEvent::ToolTip) {
        auto *help = static_cast<QHelpEvent *>(event);
        const int button = buttonAt(help->pos());
        if (button >= 0) {
            QToolTip::showText(help->globalPos(), tooltipForButton(button), this,
                               buttonRect(button).toRect());
        } else {
            QToolTip::hideText();
        }
        return true;
    }
    return QWidget::event(event);
}

bool WindowTitleBar::eventFilter(QObject *watched, QEvent *event) {
    for (QToolButton *button : m_lightButtons) {
        if (button && watched == button
            && (event->type() == QEvent::FocusIn || event->type() == QEvent::FocusOut)) {
            update();
            break;
        }
    }
    if (watched == window() && event->type() == QEvent::WindowStateChange) {
        m_hoverButton = -1;
        m_hoverGroup = false;
        syncLightAccessibility();
        update();
    }
    return QWidget::eventFilter(watched, event);
}

FramelessDialog::FramelessDialog(QWidget *parent)
    : QDialog(parent) {
    setWindowFlag(Qt::FramelessWindowHint, true);
    m_dialogBar = new WindowTitleBar(nullptr, this);
    m_dialogBar->setObjectName(QStringLiteral("dialogTitleBar"));
    m_dialogBar->setAccessibleName(QStringLiteral("Dialog title bar"));
    m_dialogBar->hide();
}

void FramelessDialog::ensureTitleBar() {
    if (!m_dialogBar) {
        return;
    }
    if (!m_insetApplied) {
        if (QLayout *lay = layout()) {
            const QMargins margins = lay->contentsMargins();
            lay->setContentsMargins(margins.left(), margins.top() + kTitleBarHeight,
                                    margins.right(), margins.bottom());
            m_insetApplied = true;
        }
    }
    m_dialogBar->setGeometry(0, 0, width(), kTitleBarHeight);
    m_dialogBar->setTitleText(windowTitle());
    m_dialogBar->show();
    m_dialogBar->raise();
}

void FramelessDialog::showEvent(QShowEvent *event) {
    ensureTitleBar();
    QDialog::showEvent(event);
    if (m_dialogBar) {
        m_dialogBar->raise();
        // The traffic lights are first in the focus chain because the title
        // bar is built before the dialog's own controls. When nothing more
        // specific claimed focus, hand it to the first real control so Enter
        // and Space do not land on Close.
        QWidget *fw = focusWidget();
        if (!fw || fw == this || fw == m_dialogBar || m_dialogBar->isAncestorOf(fw)) {
            QWidget *candidate = nextInFocusChain();
            for (int guard = 0; candidate && candidate != this && guard < 2000; ++guard) {
                if (candidate != m_dialogBar && !m_dialogBar->isAncestorOf(candidate)
                    && (candidate->focusPolicy() & Qt::TabFocus) != 0
                    && candidate->isEnabled() && candidate->isVisibleTo(this)) {
                    candidate->setFocus(Qt::OtherFocusReason);
                    break;
                }
                candidate = candidate->nextInFocusChain();
            }
        }
    }
}

void FramelessDialog::resizeEvent(QResizeEvent *event) {
    QDialog::resizeEvent(event);
    if (m_dialogBar) {
        m_dialogBar->setGeometry(0, 0, width(), kTitleBarHeight);
        m_dialogBar->raise();
    }
}

bool FramelessDialog::event(QEvent *event) {
    if (event->type() == QEvent::WindowTitleChange && m_dialogBar) {
        m_dialogBar->setTitleText(windowTitle());
    }
    return QDialog::event(event);
}

bool FramelessDialog::nativeEvent(const QByteArray &eventType, void *message, qintptr *result) {
#ifdef Q_OS_WIN
    // Match the editor's frameless border handling: answer WM_NCHITTEST on the
    // outer few pixels so dialogs stay resizable and show the resize cursor.
    if (eventType == "windows_generic_MSG" || eventType == "windows_dispatcher_MSG") {
        MSG *msg = static_cast<MSG *>(message);
        if (msg && msg->message == WM_NCHITTEST && !isMaximized() && !isFullScreen()) {
            const int x = static_cast<short>(LOWORD(msg->lParam));
            const int y = static_cast<short>(HIWORD(msg->lParam));
            const QPoint local = mapFromGlobal(QPoint(x, y));
            if (local.x() >= 0 && local.y() >= 0 && local.x() < width() && local.y() < height()) {
                const int border = 6;
                const bool left = local.x() < border;
                const bool right = local.x() >= width() - border;
                const bool top = local.y() < border;
                const bool bottom = local.y() >= height() - border;
                if (top || bottom || left || right) {
                    if (top && left) {
                        *result = HTTOPLEFT;
                    } else if (top && right) {
                        *result = HTTOPRIGHT;
                    } else if (bottom && left) {
                        *result = HTBOTTOMLEFT;
                    } else if (bottom && right) {
                        *result = HTBOTTOMRIGHT;
                    } else if (left) {
                        *result = HTLEFT;
                    } else if (right) {
                        *result = HTRIGHT;
                    } else if (top) {
                        *result = HTTOP;
                    } else {
                        *result = HTBOTTOM;
                    }
                    return true;
                }
            }
        }
    }
#endif
    return QDialog::nativeEvent(eventType, message, result);
}
