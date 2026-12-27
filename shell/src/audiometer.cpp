#include "audiometer.h"

#include "theme.h"

#include <QFont>
#include <QPainter>
#include <QPainterPath>

#include <algorithm>
#include <cmath>

namespace {

/// Map linear amplitude to a 0..1 bar position over a -60..0 dB range.
float meterNorm(float linear) {
    const float value = std::clamp(linear, 0.0f, 1.0f);
    if (value <= 0.0001f) {
        return 0.0f;
    }
    const float db = 20.0f * std::log10(value);
    return std::clamp((db + 60.0f) / 60.0f, 0.0f, 1.0f);
}

QColor levelColor(const Theme::Colors &c, float peak) {
    if (peak >= 0.708f) { // -3 dBFS and above
        return c.red;
    }
    if (peak >= 0.251f) { // -12 dBFS and above
        return c.amber;
    }
    return c.green;
}

} // namespace

AudioMeterWidget::AudioMeterWidget(QWidget *parent)
    : QWidget(parent) {
    setObjectName(QStringLiteral("audioMeter"));
    setFixedHeight(26);
    setMinimumWidth(170);
    setSizePolicy(QSizePolicy::Fixed, QSizePolicy::Fixed);
    setToolTip(QStringLiteral(
        "Project audio meter (peak / RMS) read from the rendered preview clip that is playing. "
        "Stepped playback has no audio."));
}

void AudioMeterWidget::setLevels(float peakLeft, float peakRight, float rmsLeft, float rmsRight) {
    m_peakLeft = std::clamp(peakLeft, 0.0f, 1.0f);
    m_peakRight = std::clamp(peakRight, 0.0f, 1.0f);
    m_rmsLeft = std::clamp(rmsLeft, 0.0f, 1.0f);
    m_rmsRight = std::clamp(rmsRight, 0.0f, 1.0f);
    update();
}

void AudioMeterWidget::clearLevels() {
    m_peakLeft = 0.0f;
    m_peakRight = 0.0f;
    m_rmsLeft = 0.0f;
    m_rmsRight = 0.0f;
    update();
}

float AudioMeterWidget::currentPeak() const {
    return std::max(m_peakLeft, m_peakRight);
}

QSize AudioMeterWidget::sizeHint() const {
    return QSize(190, 26);
}

void AudioMeterWidget::paintEvent(QPaintEvent *event) {
    Q_UNUSED(event);
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);
    painter.setRenderHint(QPainter::TextAntialiasing, true);
    const Theme::Colors &c = Theme::colors();
    const QFont baseFont = painter.font();

    QFont font = baseFont;
    font.setPixelSize(Theme::kMinTextPx);
    font.setBold(true);
    font.setLetterSpacing(QFont::AbsoluteSpacing, 0.4);
    const int textWidth = 46;
    const int labelWidth = 11;
    const int x0 = 5 + labelWidth;
    const int barWidth = qMax(24, width() - x0 - textWidth - 8);
    const int laneHeight = 6;
    const int gap = 3;
    const int top = (height() - (laneHeight * 2 + gap)) / 2;

    const float peaks[2] = {m_peakLeft, m_peakRight};
    const float rms[2] = {m_rmsLeft, m_rmsRight};
    const QString labels[2] = {QStringLiteral("L"), QStringLiteral("R")};

    for (int lane = 0; lane < 2; ++lane) {
        const int y = top + lane * (laneHeight + gap);
        const QRectF track(x0 + 0.5, y + 0.5, barWidth - 1.0, laneHeight - 1.0);

        // Inset lane: dark well with a hairline rim, like a hardware meter.
        painter.setPen(QPen(c.line, 1));
        painter.setBrush(c.inputBg);
        painter.drawRoundedRect(track, 3, 3);

        // -24 / -12 / -6 dB reference ticks.
        const float ticks[3] = {meterNorm(0.063f), meterNorm(0.251f), meterNorm(0.501f)};
        QColor tickColor = c.textFaint;
        tickColor.setAlpha(150);
        painter.setPen(QPen(tickColor, 1));
        for (float tick : ticks) {
            const int tx = x0 + qRound(tick * barWidth);
            painter.drawLine(tx, y + 1, tx, y + laneHeight - 2);
        }

        const QColor color = levelColor(c, peaks[lane]);
        const int peakX = x0 + qRound(meterNorm(peaks[lane]) * qMax(0, barWidth - 1));
        const int rmsX = x0 + qRound(meterNorm(rms[lane]) * qMax(0, barWidth - 1));
        // Peak body is translucent; RMS is the solid inner bar; the peak tip
        // is a bright marker so short transients stay readable.
        painter.save();
        QPainterPath clip;
        clip.addRoundedRect(track.adjusted(1.0, 1.0, -1.0, -1.0), 2, 2);
        painter.setClipPath(clip);
        painter.setPen(Qt::NoPen);
        QColor peakFill = color;
        peakFill.setAlpha(100);
        painter.setBrush(peakFill);
        painter.drawRect(QRect(x0, y, qMax(0, peakX - x0), laneHeight));
        if (rmsX > x0) {
            painter.setBrush(color);
            painter.drawRect(QRect(x0, y, rmsX - x0, laneHeight));
        }
        painter.restore();
        if (peakX > x0) {
            painter.setPen(QPen(color.lighter(145), 2));
            painter.drawLine(peakX, y + 1, peakX, y + laneHeight - 1);
        }

        painter.setFont(font);
        painter.setPen(c.textDim);
        painter.drawText(QRect(5, y - 2, labelWidth, laneHeight + 4), Qt::AlignLeft | Qt::AlignVCenter,
                         labels[lane]);
    }

    const float peak = currentPeak();
    QString dbText;
    if (peak <= 0.0001f) {
        dbText = QStringLiteral("-inf dB");
    } else {
        const double db = 20.0 * std::log10(static_cast<double>(peak));
        dbText = QStringLiteral("%1 dB").arg(db, 0, 'f', 1);
    }
    QFont dbFont = baseFont;
    dbFont.setPixelSize(10);
    dbFont.setBold(peak >= 0.708f);
    painter.setFont(dbFont);
    painter.setPen(peak >= 0.708f ? c.red : c.textDim);
    painter.drawText(QRect(x0 + barWidth + 4, 0, textWidth, height()),
                     Qt::AlignRight | Qt::AlignVCenter, dbText);
}
