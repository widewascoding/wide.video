#pragma once

#include <QElapsedTimer>
#include <QImage>
#include <QPointF>
#include <QRect>
#include <QString>
#include <QTimer>
#include <QWidget>

/// Viewer surface: shows a still frame rendered through the host (`melt`) in
/// the project viewer, or a thumbnail/message in the source viewer. Also owns
/// the viewer-only overlays (zoom and pan, safe areas, buffering, error banner).
class PreviewWidget : public QWidget {
    Q_OBJECT
public:
    enum ZoomMode {
        ZoomFit = 0,
        ZoomActual = 1,
        ZoomDouble = 2,
    };

    explicit PreviewWidget(QWidget *parent = nullptr);

    void showStill(const QImage &image, int frame);
    void showMessage(const QString &message);
    /// Overlay a "rendering..." hint without clearing the frame currently on
    /// screen (previews render asynchronously on slow footage).
    void setPendingMessage(const QString &message);
    /// Footer prefix shown before "| frame N | ..." (e.g. "Project monitor").
    void setFooterLabel(const QString &label);
    /// Hide the footer entirely (used by the compact source viewer).
    void setCompact(bool compact);
    bool hasImage() const { return !m_image.isNull(); }
    int frame() const { return m_frame; }

    /// Fit, 100% (one image pixel per widget pixel) or 200%. Zoomed views can
    /// be dragged to pan; Fit resets the pan to the centre.
    void setZoomMode(ZoomMode mode);
    ZoomMode zoomMode() const { return m_zoomMode; }
    int zoomPercent() const;
    QString zoomLabel() const;
    void setPan(const QPointF &pan);
    void panBy(const QPointF &delta);
    QPointF pan() const { return m_pan; }
    void resetPan();

    void setSafeAreaVisible(bool visible);
    bool safeAreaVisible() const { return m_safeArea; }
    void setCenterCrossVisible(bool visible);
    bool centerCrossVisible() const { return m_centerCross; }

    /// Buffering chip shown while the first playback chunk renders. The chip
    /// includes elapsed time so a slow host is visible rather than silent.
    void setBuffering(bool buffering);
    bool isBuffering() const { return m_buffering; }
    qint64 bufferingElapsedMs() const;

    /// Inline error banner with a Retry button (mid-playback chunk failures).
    void setErrorBanner(const QString &message);
    void clearErrorBanner();
    QString errorBanner() const { return m_errorBanner; }
    bool hasErrorBanner() const { return !m_errorBanner.isEmpty(); }
    QRect retryButtonRect() const;

    /// Direct action button shown on an empty viewer (e.g. "Import Media").
    void setEmptyAction(const QString &text);
    QString emptyAction() const { return m_emptyAction; }
    QRect actionButtonRect() const;

signals:
    void zoomChanged(int mode);
    void retryRequested();
    void emptyActionRequested();

protected:
    void paintEvent(QPaintEvent *event) override;
    void mousePressEvent(QMouseEvent *event) override;
    void mouseMoveEvent(QMouseEvent *event) override;
    void mouseReleaseEvent(QMouseEvent *event) override;
    void leaveEvent(QEvent *event) override;

private:
    QRect contentArea() const;
    QSizeF displaySize(const QSize &areaSize) const;
    QRectF targetRect(const QRect &area) const;
    void clampPan();
    void updateCursor();

    QImage m_image;
    QString m_message = QStringLiteral("Open a .kdenlive project to start a session");
    QString m_pending;
    QString m_footerLabel = QStringLiteral("Project monitor");
    int m_frame = 0;
    bool m_compact = false;

    ZoomMode m_zoomMode = ZoomFit;
    QPointF m_pan;
    bool m_dragging = false;
    QPoint m_dragStart;
    QPointF m_dragPanStart;

    bool m_safeArea = false;
    bool m_centerCross = false;

    QTimer m_bufferTimer;
    QElapsedTimer m_bufferClock;
    qint64 m_bufferElapsedMs = 0;
    bool m_buffering = false;

    QString m_errorBanner;
    QString m_emptyAction;
};
