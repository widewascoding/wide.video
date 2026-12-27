#include "modalscrim.h"

#include "motion.h"
#include "theme.h"

#include <QAbstractAnimation>
#include <QApplication>
#include <QDialog>
#include <QEasingCurve>
#include <QEvent>
#include <QPainter>
#include <QVariantAnimation>
#include <QWidget>

namespace {

// A solid translucent layer painted directly so it works the same under both
// themes and does not disturb the host window's stylesheet.
class ScrimWidget : public QWidget {
public:
    explicit ScrimWidget(QWidget *host) : QWidget(host) {
        setObjectName(QStringLiteral("modalScrim"));
        setAttribute(Qt::WA_TransparentForMouseEvents, true);
        setAttribute(Qt::WA_NoSystemBackground, true);
        setFocusPolicy(Qt::NoFocus);
        setGeometry(host->rect());
        hide();
    }

    void setAlpha(qreal alpha) {
        const qreal clamped = qBound<qreal>(0.0, alpha, 1.0);
        if (qAbs(clamped - m_alpha) < 0.001) {
            return;
        }
        m_alpha = clamped;
        update();
    }

protected:
    void paintEvent(QPaintEvent *) override {
        QPainter painter(this);
        const bool dark = Theme::isDark();
        QColor tint = dark ? QColor(0, 0, 0) : QColor(22, 22, 30);
        tint.setAlphaF(m_alpha * (dark ? 0.46 : 0.32));
        painter.fillRect(rect(), tint);
    }

private:
    qreal m_alpha = 1.0;
};

// One controller per host window. Reference-counted by open modal dialogs on
// that host so stacked or sequential dialogs keep a single dim layer.
class HostScrim : public QObject {
public:
    explicit HostScrim(QWidget *host)
        : QObject(host), m_host(host), m_scrim(new ScrimWidget(host)) {
        host->installEventFilter(this);
    }

    void acquire() {
        if (m_depth++ > 0) {
            m_scrim->raise();
            return;
        }
        stopFade();
        m_scrim->setGeometry(m_host->rect());
        m_scrim->raise();
        m_scrim->show();
        const int ms = Motion::duration(170);
        if (ms <= 0) {
            m_scrim->setAlpha(1.0);
            return;
        }
        m_scrim->setAlpha(0.0);
        auto *fade = new QVariantAnimation(m_scrim);
        fade->setDuration(ms);
        fade->setStartValue(0.0);
        fade->setEndValue(1.0);
        fade->setEasingCurve(QEasingCurve::OutCubic);
        ScrimWidget *scrim = m_scrim;
        QObject::connect(fade, &QVariantAnimation::valueChanged, scrim,
                         [scrim](const QVariant &value) { scrim->setAlpha(value.toDouble()); });
        fade->start(QAbstractAnimation::DeleteWhenStopped);
        m_fade = fade;
    }

    void release() {
        if (m_depth <= 0) {
            return;
        }
        if (--m_depth > 0) {
            return;
        }
        stopFade();
        m_scrim->hide();
    }

protected:
    bool eventFilter(QObject *watched, QEvent *event) override {
        if (watched == m_host && event->type() == QEvent::Resize && m_depth > 0) {
            m_scrim->setGeometry(m_host->rect());
            m_scrim->raise();
        }
        return false;
    }

private:
    void stopFade() {
        if (QPointer<QVariantAnimation> fade = m_fade) {
            fade->stop();
            fade->deleteLater();
        }
        m_fade.clear();
    }

    QPointer<QWidget> m_host;
    ScrimWidget *m_scrim = nullptr;
    QPointer<QVariantAnimation> m_fade;
    int m_depth = 0;
};

} // namespace

void ModalScrim::install(QApplication &app) {
    if (!app.findChildren<QObject *>(QStringLiteral("modalScrimFilter")).isEmpty()) {
        return;
    }
    auto *filter = new ModalScrim();
    filter->setObjectName(QStringLiteral("modalScrimFilter"));
    filter->setParent(&app);
    app.installEventFilter(filter);
}

void ModalScrim::attach(QDialog *dialog) {
    if (!dialog || m_attached.contains(dialog) || !dialog->isModal()) {
        return;
    }
    QWidget *parent = dialog->parentWidget();
    QWidget *host = parent ? parent->window() : nullptr;
    if (!host || host == dialog || !host->isVisible()) {
        return;
    }
    auto *controller = static_cast<HostScrim *>(m_hosts.value(host).data());
    if (!controller) {
        controller = new HostScrim(host);
        m_hosts.insert(host, controller);
    }
    controller->acquire();
    m_attached.insert(dialog, controller);
}

void ModalScrim::detach(QDialog *dialog) {
    auto it = m_attached.find(dialog);
    if (it == m_attached.end()) {
        return;
    }
    auto *controller = static_cast<HostScrim *>(it.value().data());
    m_attached.erase(it);
    if (controller) {
        controller->release();
    }
}

bool ModalScrim::eventFilter(QObject *watched, QEvent *event) {
    if (auto *dialog = qobject_cast<QDialog *>(watched)) {
        switch (event->type()) {
        case QEvent::Show:
            attach(dialog);
            break;
        case QEvent::Hide:
        case QEvent::Destroy:
            detach(dialog);
            break;
        default:
            break;
        }
    }
    return false;
}
