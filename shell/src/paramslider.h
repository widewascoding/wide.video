#pragma once

#include <QSlider>

/// Horizontal parameter slider for the Inspector's numeric controls.
///
/// It works in floating point values while mapping onto QSlider's integer
/// range. Dragging adjusts relative to where the drag started: Shift is fine
/// (one tenth of a step per pixel-scaled unit), Ctrl is coarse (ten times),
/// and a plain drag uses the normal step. The mouse wheel and arrow keys step
/// by the same modifier rules. Double-clicking emits `doubleClicked` so the
/// window can open a numeric entry dialog.
class ParamSlider : public QSlider {
    Q_OBJECT
public:
    explicit ParamSlider(QWidget *parent = nullptr);

    void configure(double minimum, double maximum, double step);
    double minimum() const { return m_minimum; }
    double maximum() const { return m_maximum; }
    double step() const { return m_step; }
    double fineStep() const;
    double coarseStep() const;
    double doubleValue() const { return m_value; }
    /// Set the value without emitting `doubleValueChanged`.
    void setDoubleValue(double value);
    /// Value a drag of `deltaFraction` of the slider width from `startValue`
    /// produces with the given keyboard modifiers.
    double previewDrag(double startValue, double deltaFraction, Qt::KeyboardModifiers mods) const;
    /// One keyboard or wheel step from `startValue` in `direction` (-1 or +1).
    double previewStep(double startValue, int direction, Qt::KeyboardModifiers mods) const;

signals:
    void doubleValueChanged(double value);
    void doubleClicked();
    void dragFinished();

protected:
    void mousePressEvent(QMouseEvent *event) override;
    void mouseMoveEvent(QMouseEvent *event) override;
    void mouseReleaseEvent(QMouseEvent *event) override;
    void mouseDoubleClickEvent(QMouseEvent *event) override;
    void wheelEvent(QWheelEvent *event) override;
    void keyPressEvent(QKeyEvent *event) override;

private:
    static constexpr int kTicks = 1000;
    double snap(double value) const;
    double snapTo(double value, double quantum) const;
    double quantumFor(Qt::KeyboardModifiers mods) const;
    int ticksFor(double value) const;
    double valueFor(int ticks) const;
    void applyInteractive(double value);

    double m_minimum = 0.0;
    double m_maximum = 1.0;
    double m_step = 0.01;
    double m_value = 0.0;
    bool m_dragging = false;
    double m_dragStartValue = 0.0;
    double m_dragStartX = 0.0;
    bool m_suppress = false;
};
