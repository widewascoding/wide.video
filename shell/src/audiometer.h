#pragma once

#include <QSize>
#include <QWidget>

/// Compact stereo audio meter for the transport strip. The shell feeds it the
/// peak/RMS bucket of the preview clip that is currently playing (from
/// `preview.playback`'s `audio_levels`), so it shows what is actually audible.
/// Stepped playback has no audio and therefore leaves the meter at rest.
class AudioMeterWidget : public QWidget {
    Q_OBJECT
public:
    explicit AudioMeterWidget(QWidget *parent = nullptr);

    /// Linear amplitudes (0..=1) for the current bucket.
    void setLevels(float peakLeft, float peakRight, float rmsLeft, float rmsRight);
    void clearLevels();

    float peakLeft() const { return m_peakLeft; }
    float peakRight() const { return m_peakRight; }
    float rmsLeft() const { return m_rmsLeft; }
    float rmsRight() const { return m_rmsRight; }
    /// Highest of the two peak amplitudes currently shown.
    float currentPeak() const;
    bool hasSignal() const { return currentPeak() > 0.001f; }

    QSize sizeHint() const override;

protected:
    void paintEvent(QPaintEvent *event) override;

private:
    float m_peakLeft = 0.0f;
    float m_peakRight = 0.0f;
    float m_rmsLeft = 0.0f;
    float m_rmsRight = 0.0f;
};
