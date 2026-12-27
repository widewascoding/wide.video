#pragma once

#include <QHash>
#include <QObject>
#include <QPointer>

class QApplication;
class QDialog;
class QWidget;

/// Application-wide event filter that dims the owning window behind every
/// visible modal dialog. The dim layer fades in unless reduced motion is on,
/// follows host window resizes and hides with the dialog. It never takes
/// focus or pointer input. Modeless dialogs and dialogs without a visible
/// parent window are left alone.
class ModalScrim : public QObject {
public:
    static void install(QApplication &app);

protected:
    bool eventFilter(QObject *watched, QEvent *event) override;

private:
    void attach(QDialog *dialog);
    void detach(QDialog *dialog);

    /// Dialog -> the controller living on its host window.
    QHash<QDialog *, QPointer<QObject>> m_attached;
    /// Host window -> its controller. The controller is parented to the host
    /// so it dies with the window; the pointer clears on destruction.
    QHash<QWidget *, QPointer<QObject>> m_hosts;
};
