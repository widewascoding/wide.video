#pragma once

#include <QJsonArray>
#include <QJsonObject>
#include <QJsonValue>
#include <QPainter>
#include <QPainterPath>
#include <QSizePolicy>
#include <QWidget>

#include <algorithm>
#include <cmath>

/// Painted colour scopes for the selected project frame: RGB + luma
/// histogram, luma waveform and Cb/Cr vectorscope, drawn from a
/// `media.scopes` report (see widevideo-host `scopes.rs`).
class ScopeWidget : public QWidget {
public:
    explicit ScopeWidget(QWidget *parent = nullptr) : QWidget(parent) {
        setObjectName(QStringLiteral("scopeWidget"));
        setMinimumHeight(260);
        setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Expanding);
    }

    void setReport(const QJsonObject &report) {
        m_report = report;
        update();
    }
    const QJsonObject &report() const { return m_report; }
    QSize sizeHint() const override { return QSize(240, 320); }

protected:
    void paintEvent(QPaintEvent *) override {
        QPainter painter(this);
        painter.setRenderHint(QPainter::Antialiasing, true);
        const QRect area = rect().adjusted(4, 4, -4, -4);
        if (area.width() < 40 || area.height() < 120) {
            return;
        }
        const int gap = 6;
        const int histH = (area.height() - 2 * gap) * 30 / 100;
        const int waveH = (area.height() - 2 * gap) * 30 / 100;
        const QRect histRect(area.left(), area.top(), area.width(), histH);
        const QRect waveRect(area.left(), histRect.bottom() + gap, area.width(), waveH);
        const QRect vecRect(area.left(), waveRect.bottom() + gap, area.width(),
                            area.bottom() - (waveRect.bottom() + gap) + 1);

        if (m_report.isEmpty() || m_report.value(QStringLiteral("pixels")).toDouble() <= 0.0) {
            painter.setPen(palette().color(QPalette::Mid));
            painter.drawRect(area.adjusted(0, 0, -1, -1));
            painter.drawText(area, Qt::AlignCenter,
                             QStringLiteral("Press Refresh to measure the\nframe at the playhead"));
            return;
        }

        drawHistogram(&painter, histRect);
        drawWaveform(&painter, waveRect);
        drawVectorscope(&painter, vecRect);
    }

private:
    static QVector<double> numbers(const QJsonValue &value) {
        QVector<double> out;
        for (const QJsonValue &entry : value.toArray()) {
            out.push_back(entry.toDouble());
        }
        return out;
    }

    void drawPanel(QPainter *painter, const QRect &rect, const QString &title) const {
        const QColor base = palette().color(QPalette::Base);
        painter->fillRect(rect, base.darker(160));
        painter->setPen(palette().color(QPalette::Mid));
        painter->drawRect(rect.adjusted(0, 0, -1, -1));
        painter->setPen(palette().color(QPalette::Text));
        painter->drawText(rect.adjusted(4, 2, -4, -2), Qt::AlignLeft | Qt::AlignTop, title);
    }

    void drawHistogram(QPainter *painter, const QRect &rect) const {
        drawPanel(painter, rect, QStringLiteral("Histogram"));
        const QRect plot = rect.adjusted(4, 16, -4, -4);
        if (plot.width() < 8 || plot.height() < 8) {
            return;
        }
        const QJsonObject histogram = m_report.value(QStringLiteral("histogram")).toObject();
        const QVector<double> r = numbers(histogram.value(QStringLiteral("r")));
        const QVector<double> g = numbers(histogram.value(QStringLiteral("g")));
        const QVector<double> b = numbers(histogram.value(QStringLiteral("b")));
        const QVector<double> luma = numbers(histogram.value(QStringLiteral("luma")));
        double maxCount = 1.0;
        for (const QVector<double> *channel : {&r, &g, &b, &luma}) {
            for (double count : *channel) {
                maxCount = std::max(maxCount, count);
            }
        }
        painter->save();
        painter->setClipRect(plot);
        const struct {
            const QVector<double> *values;
            QColor colour;
        } channels[] = {
            {&r, QColor(235, 70, 70, 150)},
            {&g, QColor(70, 210, 90, 150)},
            {&b, QColor(80, 130, 245, 150)},
            {&luma, QColor(235, 235, 235, 200)},
        };
        for (const auto &channel : channels) {
            const int n = channel.values->size();
            if (n == 0) {
                continue;
            }
            QPainterPath path;
            path.moveTo(plot.left(), plot.bottom());
            for (int i = 0; i < n; ++i) {
                const double x = plot.left() + (plot.width() - 1) * double(i) / double(n - 1 > 0 ? n - 1 : 1);
                const double y = plot.bottom() - plot.height() * std::min(1.0, channel.values->at(i) / maxCount);
                path.lineTo(x, y);
            }
            path.lineTo(plot.right(), plot.bottom());
            painter->setPen(QPen(channel.colour, 1.2));
            painter->drawPath(path);
        }
        painter->restore();
    }

    void drawWaveform(QPainter *painter, const QRect &rect) const {
        drawPanel(painter, rect, QStringLiteral("Waveform"));
        const QRect plot = rect.adjusted(4, 16, -4, -4);
        if (plot.width() < 8 || plot.height() < 8) {
            return;
        }
        const QJsonObject waveform = m_report.value(QStringLiteral("waveform")).toObject();
        const int columns = std::max(1, waveform.value(QStringLiteral("columns")).toInt());
        const int levels = std::max(1, waveform.value(QStringLiteral("levels")).toInt());
        const QVector<double> counts = numbers(waveform.value(QStringLiteral("counts")));
        if (counts.size() != columns * levels) {
            return;
        }
        double maxCount = 1.0;
        for (double count : counts) {
            maxCount = std::max(maxCount, count);
        }
        const double cellW = double(plot.width()) / double(columns);
        const double cellH = double(plot.height()) / double(levels);
        painter->save();
        painter->setClipRect(plot);
        for (int level = 0; level < levels; ++level) {
            for (int column = 0; column < columns; ++column) {
                const double count = counts.at(level * columns + column);
                if (count <= 0.0) {
                    continue;
                }
                const double intensity = std::sqrt(count / maxCount);
                QColor colour(235, 235, 235);
                colour.setAlpha(int(24 + 220 * intensity));
                painter->fillRect(QRectF(plot.left() + column * cellW,
                                         plot.bottom() - (level + 1) * cellH + 0.5,
                                         cellW + 0.4, cellH + 0.4),
                                  colour);
            }
        }
        painter->restore();
    }

    void drawVectorscope(QPainter *painter, const QRect &rect) const {
        drawPanel(painter, rect, QStringLiteral("Vectorscope"));
        const QJsonObject vectorscope = m_report.value(QStringLiteral("vectorscope")).toObject();
        const int grid = std::max(1, vectorscope.value(QStringLiteral("grid")).toInt());
        const QVector<double> counts = numbers(vectorscope.value(QStringLiteral("counts")));
        if (counts.size() != grid * grid) {
            return;
        }
        const QRect plot = rect.adjusted(4, 16, -4, -4);
        const int side = std::min(plot.width(), plot.height());
        if (side < 16) {
            return;
        }
        const QRect square(plot.left() + (plot.width() - side) / 2,
                           plot.top() + (plot.height() - side) / 2, side, side);
        const double maxCount = std::max(1.0, vectorscope.value(QStringLiteral("max")).toDouble());
        const double cell = double(side) / double(grid);
        painter->fillRect(square, QColor(20, 20, 24));
        painter->setPen(QPen(palette().color(QPalette::Mid), 1, Qt::DotLine));
        painter->drawLine(square.left() + side / 2, square.top(), square.left() + side / 2, square.bottom());
        painter->drawLine(square.left(), square.top() + side / 2, square.right(), square.top() + side / 2);
        for (int cy = 0; cy < grid; ++cy) {
            for (int cx = 0; cx < grid; ++cx) {
                const double count = counts.at(cy * grid + cx);
                if (count <= 0.0) {
                    continue;
                }
                // Approximate the colour of this Cb/Cr cell at neutral luma.
                const double cb = (cx + 0.5) / grid * 256.0 - 128.0;
                const double cr = (cy + 0.5) / grid * 256.0 - 128.0;
                const auto clamp8 = [](double v) {
                    return int(std::clamp(v, 0.0, 255.0));
                };
                QColor colour(clamp8(1.402 * cr),
                              clamp8(-0.344136 * cb - 0.714136 * cr),
                              clamp8(1.772 * cb));
                colour.setAlpha(int(40 + 215 * std::sqrt(count / maxCount)));
                const int row = grid - 1 - cy;
                painter->fillRect(QRectF(square.left() + cx * cell, square.top() + row * cell,
                                         cell + 0.4, cell + 0.4),
                                  colour);
            }
        }
        painter->setPen(palette().color(QPalette::Mid));
        painter->drawRect(square.adjusted(0, 0, -1, -1));
    }

    QJsonObject m_report;
};
