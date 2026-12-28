#pragma once

#include <QDialog>
#include <QString>
#include <QWidget>

class QHBoxLayout;
class QMenuBar;
class QResizeEvent;
class QToolBar;
class QToolButton;

/// Custom window title bar used as the QMainWindow menu widget.
///
/// The editor is frameless, so this strip paints the window controls (close /
/// minimize / zoom, drawn as macOS-style traffic lights), hosts the inline
/// menu bar and main tool bar, and lets the user drag or double-click the
/// empty area to move or zoom the window. A fixed window (the editor shell)
/// only gets close and minimize: it cannot be zoomed, restored, dragged or
/// resized. On Windows a resizable window's nativeEvent supplies the outer
/// resize borders.
class WindowTitleBar : public QWidget {
    Q_OBJECT
public:
    explicit WindowTitleBar(QMenuBar *menuBar, QWidget *parent = nullptr,
                            bool fixedWindow = false);

    /// True for the fixed editor shell: close and minimize only, no zoom or
    /// restore control, and the bar does not drag the window.
    bool isFixedWindow() const { return m_fixedWindow; }
    /// Number of traffic lights painted and focusable (2 when fixed, else 3).
    int lightCount() const { return m_fixedWindow ? 2 : 3; }

    void setToolBar(QToolBar *toolBar);
    /// Add another icon group to the title bar. Left groups sit right after
    /// the menu bar, right groups are pushed against the window controls.
    void addToolBar(QToolBar *toolBar, bool alignRight = false);
    QToolBar *toolBar() const { return m_toolBar; }

    /// Optional centred caption, used by dialog title bars. The editor bar
    /// leaves this empty so it stays an icon-only strip.
    void setTitleText(const QString &text);
    QString titleText() const { return m_titleText; }

    QSize sizeHint() const override;

protected:
    void paintEvent(QPaintEvent *event) override;
    void mousePressEvent(QMouseEvent *event) override;
    void mouseMoveEvent(QMouseEvent *event) override;
    void mouseReleaseEvent(QMouseEvent *event) override;
    void mouseDoubleClickEvent(QMouseEvent *event) override;
    void leaveEvent(QEvent *event) override;
    void showEvent(QShowEvent *event) override;
    void resizeEvent(QResizeEvent *event) override;
    bool event(QEvent *event) override;
    bool eventFilter(QObject *watched, QEvent *event) override;

private:
    QPointF lightCenter(int index) const;
    int buttonAt(const QPointF &pos) const;
    QRectF buttonRect(int index) const;
    bool trafficAreaContains(const QPointF &pos) const;
    void updateHover(const QPointF &pos);
    void activateButton(int index);
    void toggleZoom();
    void closeWindow();
    void minimizeWindow();
    QString tooltipForButton(int index) const;
    QString accessibleDescriptionForButton(int index) const;
    /// Position the three transparent buttons over the painted lights and keep
    /// their names, tooltips and accessible descriptions in sync with state.
    void layoutLightButtons();
    void syncLightAccessibility();

    QHBoxLayout *m_layout = nullptr;
    QMenuBar *m_menuBar = nullptr;
    QToolBar *m_toolBar = nullptr;
    QString m_titleText;
    /// Real focusable controls layered over the painted traffic lights. They
    /// are transparent to the mouse so the parent keeps drag, hover and
    /// hit-testing behaviour, while Tab, Space and screen readers reach them.
    QToolButton *m_lightButtons[3] = {nullptr, nullptr, nullptr};

    bool m_fixedWindow = false;
    int m_hoverButton = -1;
    bool m_hoverGroup = false;
    int m_pressedButton = -1;

    bool m_dragCandidate = false;
    bool m_systemMoving = false;
    bool m_manualMoving = false;
    QPointF m_pressGlobal;
    QPoint m_manualOffset;
};

/// Frameless dialog base that carries the same traffic-light strip as the
/// editor window. The bar is overlaid across the top of the dialog, the
/// dialog's layout is inset below it, and the window title is painted in the
/// bar. On Windows the outer few pixels still answer as resize borders. Used
/// by every wide.video dialog so popups match the editor chrome.
class FramelessDialog : public QDialog {
public:
    explicit FramelessDialog(QWidget *parent = nullptr);

protected:
    void showEvent(QShowEvent *event) override;
    void resizeEvent(QResizeEvent *event) override;
    bool event(QEvent *event) override;
    bool nativeEvent(const QByteArray &eventType, void *message, qintptr *result) override;

private:
    void ensureTitleBar();

    WindowTitleBar *m_dialogBar = nullptr;
    bool m_insetApplied = false;
};
