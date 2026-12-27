#pragma once

#include <QJsonArray>
#include <QPointF>
#include <QRectF>
#include <QSize>
#include <QString>
#include <QVector>
#include <QWidget>

/// Graphical keyframe editor for one animated effect parameter. It edits the
/// typed keyframe list of an effect (`frame`, `value`, `interpolation`) that the
/// Inspector Keyframes tab loads and commits through `update_effect`:
///   - click empty space to add a keyframe at that frame/value,
///   - drag a point to move it (frames stay strictly increasing),
///   - double-click a point (or press Delete) to remove it, keeping one,
///   - the interpolation combo applies to the selected point.
class KeyframeGraph : public QWidget {
    Q_OBJECT
public:
    explicit KeyframeGraph(QWidget *parent = nullptr);

    /// Replace the points with `keyframes` ([{frame, value, interpolation}])
    /// laid out over `durationFrames` (the owning clip's length in frames).
    void setKeyframes(const QJsonArray &keyframes, int durationFrames);
    /// The edited points, ordered by frame, as the same JSON shape.
    QJsonArray keyframes() const;
    int pointCount() const { return m_points.size(); }
    int durationFrames() const { return m_duration; }
    int selectedIndex() const { return m_selected; }
    int selectedFrame() const;
    double selectedValue() const;
    void selectIndex(int index);
    /// Move the selection to the previous/next keyframe, wrapping at the ends.
    bool selectPrevious();
    bool selectNext();
    bool addPoint(int frame, double value);
    bool moveSelected(int frame, double value);
    bool removeSelected();
    bool setSelectedInterpolation(const QString &interpolation);
    QString selectedInterpolation() const;
    /// Linear/discrete interpolated value of the curve at `frame`.
    double valueAt(int frame) const;
    /// Explicit vertical display range (disabled auto-range).
    void setValueRange(double low, double high);
    double minValue() const { return m_minValue; }
    double maxValue() const { return m_maxValue; }

    QSize sizeHint() const override { return QSize(260, 180); }

signals:
    void keyframesChanged();
    void selectionChanged();

protected:
    void paintEvent(QPaintEvent *event) override;
    void mousePressEvent(QMouseEvent *event) override;
    void mouseMoveEvent(QMouseEvent *event) override;
    void mouseReleaseEvent(QMouseEvent *event) override;
    void mouseDoubleClickEvent(QMouseEvent *event) override;
    void keyPressEvent(QKeyEvent *event) override;

private:
    struct Point {
        int frame = 0;
        double value = 0.0;
        QString interpolation = QStringLiteral("linear");
    };

    QRectF plotArea() const;
    QPointF toPixel(const Point &point) const;
    int frameFromX(double x) const;
    double valueFromY(double y) const;
    int pointAt(const QPointF &position) const;
    void updateValueRange();

    QVector<Point> m_points;
    int m_duration = 1;
    int m_selected = -1;
    double m_minValue = 0.0;
    double m_maxValue = 1.0;
    bool m_autoRange = true;
    bool m_dragging = false;
};
