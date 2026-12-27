#include "timelinewidget.h"

#include "theme.h"
#include "timecode.h"

#include <QAccessible>
#include <QDragEnterEvent>
#include <QDragLeaveEvent>
#include <QDragMoveEvent>
#include <QDropEvent>
#include <QJsonArray>
#include <QKeyEvent>
#include <QMimeData>
#include <QMouseEvent>
#include <QPainter>
#include <QPainterPath>
#include <QUrl>
#include <QWheelEvent>

#include <algorithm>
#include <cmath>

namespace {

QString clipKey(const QString &trackId, const QString &clipId) {
    return trackId + QChar(0x1f) + clipId;
}

int niceStep(int durationFrames) {
    static const int steps[] = {1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 5000};
    for (int step : steps) {
        if (durationFrames / step <= 12) {
            return step;
        }
    }
    return 10000;
}

const char *const kChipFlags[] = {"muted", "hidden", "locked"};
const int kChipSize = 17;
const int kChipGap = 2;

} // namespace

TimelineWidget::TimelineWidget(QWidget *parent)
    : QWidget(parent) {
    if (Theme::compactDensity()) {
        m_trackHeight = 36;
        m_rulerHeight = 32;
    }
    setMinimumHeight(m_rulerHeight + 3 * m_trackHeight + m_pad);
    setMouseTracking(true);
    setAcceptDrops(true);
    setFocusPolicy(Qt::StrongFocus);
    setCursor(Qt::PointingHandCursor);
    setAccessibleName(QStringLiteral("Timeline"));
    refreshAccessibleDescription();

    m_frameTipTimer.setSingleShot(true);
    m_frameTipTimer.setInterval(900);
    connect(&m_frameTipTimer, &QTimer::timeout, this, [this] {
        m_frameTipVisible = false;
        update();
    });
    m_autoScrollTimer.setInterval(16);
    connect(&m_autoScrollTimer, &QTimer::timeout, this, &TimelineWidget::applyEdgeAutoScroll);
}

QSize TimelineWidget::sizeHint() const {
    const int rows = qMax(3, static_cast<int>(m_tracks.size()));
    return QSize(960, m_rulerHeight + rows * m_trackHeight + m_pad);
}

QSize TimelineWidget::minimumSizeHint() const {
    return QSize(400, m_rulerHeight + 3 * m_trackHeight + m_pad);
}

void TimelineWidget::setCompactDensity(bool compact) {
    const int nextTrack = compact ? 36 : 52;
    const int nextRuler = compact ? 32 : 40;
    if (m_trackHeight == nextTrack && m_rulerHeight == nextRuler) {
        return;
    }
    m_trackHeight = nextTrack;
    m_rulerHeight = nextRuler;
    setMinimumHeight(m_rulerHeight + 3 * m_trackHeight + m_pad);
    updateGeometry();
    update();
}

void TimelineWidget::setTimeline(const QJsonObject &status) {
    m_tracks.clear();
    m_markers.clear();
    m_markerCategories.clear();
    m_snapPoints.clear();
    m_sourceLengths.clear();
    m_dragMode = DragMode::None;
    m_snapLineFrame = -1;
    m_trackOrigRow = -1;
    m_trackDropRow = -1;
    m_wheelScrubRemainder = 0.0;
    stopEdgeAutoScroll();
    m_frameTipVisible = false;
    if (!m_gestureReadout.isEmpty()) {
        m_gestureReadout.clear();
        emit gestureInfoChanged(QString());
    }
    m_duration = qMax(0, status.value(QStringLiteral("duration_frames")).toInt());
    const QJsonArray categories = status.value(QStringLiteral("marker_categories")).toArray();
    for (const QJsonValue &value : categories) {
        m_markerCategories.append(value.toObject());
    }
    const QJsonArray markers = status.value(QStringLiteral("markers")).toArray();
    for (const QJsonValue &value : markers) {
        m_markers.append(value.toObject());
    }
    // Snap points come from the host's `timeline.inspect` (clip edges, zone
    // and markers when a playhead is supplied). The shell only ever displays
    // and snaps to points the core computed.
    const QJsonArray snapPoints = status.value(QStringLiteral("snap_points")).toArray();
    for (const QJsonValue &value : snapPoints) {
        const QJsonObject point = value.toObject();
        SnapPoint snap;
        snap.frame = point.value(QStringLiteral("frame")).toDouble();
        snap.clipId = point.value(QStringLiteral("clip_id")).toString();
        m_snapPoints.append(snap);
    }
    const QJsonArray sources = status.value(QStringLiteral("sources")).toArray();
    for (const QJsonValue &value : sources) {
        const QJsonObject source = value.toObject();
        const QJsonValue length = source.value(QStringLiteral("length"));
        if (length.isDouble()) {
            m_sourceLengths.insert(source.value(QStringLiteral("id")).toString(), length.toInt());
        }
    }
    const QJsonArray tracks = status.value(QStringLiteral("tracks")).toArray();
    QVector<Track> videos;
    QVector<Track> audios;
    for (const QJsonValue &value : tracks) {
        const QJsonObject trackObject = value.toObject();
        Track track;
        track.id = trackObject.value(QStringLiteral("id")).toString();
        track.name = trackObject.value(QStringLiteral("name")).toString();
        track.audio = trackObject.value(QStringLiteral("kind")).toString() == QStringLiteral("audio");
        track.muted = trackObject.value(QStringLiteral("muted")).toBool();
        track.hidden = trackObject.value(QStringLiteral("hidden")).toBool();
        track.locked = trackObject.value(QStringLiteral("locked")).toBool();
        const QJsonArray clips = trackObject.value(QStringLiteral("clips")).toArray();
        for (const QJsonValue &clip : clips) {
            track.clips.append(clip.toObject());
        }
        (track.audio ? audios : videos).append(track);
    }
    // Kdenlive-like layout: higher video tracks on top, audio tracks below.
    for (int i = videos.size() - 1; i >= 0; --i) {
        m_tracks.append(videos[i]);
    }
    for (int i = audios.size() - 1; i >= 0; --i) {
        m_tracks.append(audios[i]);
    }
    if (m_playhead > m_duration) {
        m_playhead = m_duration;
    }
    // Drop selections/active track that no longer exist after undo or edits.
    if (!m_activeTrack.isEmpty() && rowForTrack(m_activeTrack) < 0) {
        m_activeTrack.clear();
    }
    QSet<QString> surviving;
    for (const QString &key : m_selected) {
        const int sep = key.indexOf(QChar(0x1f));
        if (sep <= 0) {
            continue;
        }
        const QString trackId = key.left(sep);
        const QString clipId = key.mid(sep + 1);
        if (rowForTrack(trackId) >= 0 && !clipById(trackId, clipId).isEmpty()) {
            surviving.insert(key);
        }
    }
    m_selected = surviving;
    if (!m_selected.contains(clipKey(m_selectedTrack, m_selectedClip))) {
        const QVector<ClipRef> ordered = selectedClipsFor(m_selected);
        if (ordered.isEmpty()) {
            m_selectedTrack.clear();
            m_selectedClip.clear();
        } else {
            m_selectedTrack = ordered.first().first;
            m_selectedClip = ordered.first().second;
        }
    }
    // A gesture in progress refers to pre-refresh geometry: drop it.
    m_dragMode = DragMode::None;
    m_dragClips.clear();
    m_collapseOnClick = false;
    m_boxAdd = false;
    m_boxActive = false;
    clampView();
    setMinimumHeight(m_rulerHeight + qMax(3, static_cast<int>(m_tracks.size())) * m_trackHeight + m_pad);
    refreshAccessibleDescription();
    update();
}

void TimelineWidget::setPlayhead(int frame) {
    const int clamped = m_duration > 0 ? qBound(0, frame, m_duration) : 0;
    if (clamped == m_playhead) {
        update();
        return;
    }
    m_playhead = clamped;
    if (isZoomed() && m_followPlayhead) {
        // Keep the playhead inside the zoomed window while following. A
        // manual pan pauses following, so the view is left alone then.
        if (clamped < viewStart() || clamped >= viewStart() + viewFrames()) {
            const bool wasAuto = m_autoPanning;
            m_autoPanning = true;
            setViewStart(clamped - viewFrames() * 0.5);
            m_autoPanning = wasAuto;
        }
    }
    update();
}

QJsonObject TimelineWidget::clipById(const QString &trackId, const QString &clipId) const {
    for (const Track &track : m_tracks) {
        if (track.id != trackId) {
            continue;
        }
        for (const QJsonObject &clip : track.clips) {
            if (clip.value(QStringLiteral("id")).toString() == clipId) {
                return clip;
            }
        }
    }
    return QJsonObject();
}

QVector<TimelineWidget::ClipRef> TimelineWidget::selectedClipsFor(const QSet<QString> &selection) const {
    QVector<ClipRef> ordered;
    if (selection.isEmpty()) {
        return ordered;
    }
    for (const Track &track : m_tracks) {
        QVector<QPair<int, QString>> hits;
        for (const QJsonObject &clip : track.clips) {
            const QString clipId = clip.value(QStringLiteral("id")).toString();
            if (selection.contains(clipKey(track.id, clipId))) {
                hits.append(qMakePair(clip.value(QStringLiteral("start")).toInt(), clipId));
            }
        }
        std::sort(hits.begin(), hits.end(), [](const QPair<int, QString> &a, const QPair<int, QString> &b) {
            return a.first < b.first;
        });
        for (const QPair<int, QString> &hit : hits) {
            ordered.append(ClipRef(track.id, hit.second));
        }
    }
    return ordered;
}

QVector<TimelineWidget::ClipRef> TimelineWidget::selectedClips() const {
    return selectedClipsFor(m_selected);
}

bool TimelineWidget::isClipSelected(const QString &trackId, const QString &clipId) const {
    return m_selected.contains(clipKey(trackId, clipId));
}

void TimelineWidget::applySelection(const QSet<QString> &selection, const QString &primaryTrack,
                                    const QString &primaryClip, bool notify) {
    const bool changed = selection != m_selected || primaryTrack != m_selectedTrack
        || primaryClip != m_selectedClip;
    m_selected = selection;
    m_selectedTrack = primaryTrack;
    m_selectedClip = primaryClip;
    bool activeChanged = false;
    if (!m_selectedTrack.isEmpty() && m_selectedTrack != m_activeTrack && rowForTrack(m_selectedTrack) >= 0) {
        m_activeTrack = m_selectedTrack;
        activeChanged = true;
    }
    if (changed) {
        refreshAccessibleDescription();
    }
    update();
    if (notify) {
        // Selection first so the window's primary clip is current before the
        // active-track handler refreshes the Inspector.
        if (changed) {
            emit selectionChanged();
        }
        if (activeChanged) {
            emit activeTrackChanged(m_activeTrack);
        }
    }
}

void TimelineWidget::setSelection(const QVector<ClipRef> &clips, const QString &primaryTrack,
                                  const QString &primaryClip, bool notify) {
    QSet<QString> next;
    for (const ClipRef &ref : clips) {
        if (rowForTrack(ref.first) >= 0 && !clipById(ref.first, ref.second).isEmpty()) {
            next.insert(clipKey(ref.first, ref.second));
        }
    }
    QString pt = primaryTrack;
    QString pc = primaryClip;
    if (!next.contains(clipKey(pt, pc))) {
        const QVector<ClipRef> ordered = selectedClipsFor(next);
        if (ordered.isEmpty()) {
            pt.clear();
            pc.clear();
        } else {
            pt = ordered.first().first;
            pc = ordered.first().second;
        }
    }
    applySelection(next, pt, pc, notify);
}

void TimelineWidget::clearSelection(bool notify) {
    applySelection(QSet<QString>(), QString(), QString(), notify);
}

QString TimelineWidget::accessibleDescriptionText() const {
    if (m_tracks.isEmpty()) {
        return QStringLiteral("No tracks loaded. Open a project or import media to start editing.");
    }
    int clipCount = 0;
    for (const Track &track : m_tracks) {
        clipCount += track.clips.size();
    }
    QString text = QStringLiteral("%1 %2 across %3 %4.")
                       .arg(clipCount)
                       .arg(clipCount == 1 ? QStringLiteral("clip") : QStringLiteral("clips"))
                       .arg(m_tracks.size())
                       .arg(m_tracks.size() == 1 ? QStringLiteral("track") : QStringLiteral("tracks"));
    auto trackLabel = [this](const QString &trackId) {
        for (const Track &track : m_tracks) {
            if (track.id == trackId) {
                return track.name.isEmpty() ? track.id : track.name;
            }
        }
        return trackId;
    };
    if (m_selected.isEmpty() || m_selectedClip.isEmpty()) {
        text += QStringLiteral(" No clip selected.");
    } else {
        const QJsonObject clip = selectedClipObject();
        const QString placement = QStringLiteral("%1 on %2, start frame %3, duration %4 frames.")
                                      .arg(m_selectedClip, trackLabel(m_selectedTrack))
                                      .arg(clip.value(QStringLiteral("start")).toInt())
                                      .arg(clip.value(QStringLiteral("duration")).toInt());
        if (m_selected.size() == 1) {
            text += QStringLiteral(" 1 clip selected: ") + placement;
        } else {
            text += QStringLiteral(" %1 clips selected. Primary clip %2")
                        .arg(m_selected.size())
                        .arg(placement);
        }
    }
    text += QStringLiteral(
        " Control plus Alt plus Left or Right nudges the selection by one frame."
        " Control plus Alt plus Up or Down moves it between tracks.");
    return text;
}

void TimelineWidget::refreshAccessibleDescription() {
    const QString next = accessibleDescriptionText();
    if (next == accessibleDescription()) {
        return;
    }
    setAccessibleDescription(next);
    if (isVisible()) {
        QAccessibleEvent event(this, QAccessible::DescriptionChanged);
        QAccessible::updateAccessibility(&event);
    }
}

bool TimelineWidget::nudgeSelectedClips(int deltaFrames, int deltaRows, QString *reason) {
    if (reason) {
        reason->clear();
    }
    if (deltaFrames == 0 && deltaRows == 0) {
        return false;
    }
    auto fail = [reason](const QString &message) {
        if (reason) {
            *reason = message;
        }
        return false;
    };
    const QVector<ClipRef> selected = selectedClipsFor(m_selected);
    if (selected.isEmpty()) {
        return fail(QStringLiteral("Select a clip before moving it."));
    }
    QJsonArray moves;
    for (const ClipRef &ref : selected) {
        const int sourceRow = rowForTrack(ref.first);
        const QJsonObject clip = clipById(ref.first, ref.second);
        if (sourceRow < 0 || clip.isEmpty()) {
            continue;
        }
        const Track &source = m_tracks[sourceRow];
        if (source.locked) {
            return fail(QStringLiteral("Unlock the selected clip's track before moving it."));
        }
        const int targetRow = sourceRow + deltaRows;
        if (targetRow < 0 || targetRow >= m_tracks.size()
            || m_tracks[targetRow].audio != source.audio) {
            return fail(QStringLiteral(
                "Clips can only move to another unlocked track of the same kind."));
        }
        if (m_tracks[targetRow].locked) {
            return fail(QStringLiteral("Unlock the destination track before moving clips onto it."));
        }
        const int nextStart = clip.value(QStringLiteral("start")).toInt() + deltaFrames;
        if (nextStart < 0) {
            return fail(QStringLiteral("The selection is already at the start of the timeline."));
        }
        moves.append(QJsonObject{
            {QStringLiteral("from_track"), ref.first},
            {QStringLiteral("clip_id"), ref.second},
            {QStringLiteral("to_track"), m_tracks[targetRow].id},
            {QStringLiteral("start"), nextStart},
        });
    }
    if (moves.isEmpty()) {
        return false;
    }
    emit clipsMoveRequested(moves);
    return true;
}

void TimelineWidget::selectClip(const QString &trackId, const QString &clipId, bool notify) {
    QSet<QString> next;
    QString pt;
    QString pc;
    if (!trackId.isEmpty() && !clipId.isEmpty() && rowForTrack(trackId) >= 0
        && !clipById(trackId, clipId).isEmpty()) {
        next.insert(clipKey(trackId, clipId));
        pt = trackId;
        pc = clipId;
    }
    applySelection(next, pt, pc, notify);
}

void TimelineWidget::toggleClipSelection(const QString &trackId, const QString &clipId) {
    const QString key = clipKey(trackId, clipId);
    QSet<QString> next = m_selected;
    QString pt = m_selectedTrack;
    QString pc = m_selectedClip;
    if (next.contains(key)) {
        next.remove(key);
        if (pt == trackId && pc == clipId) {
            const QVector<ClipRef> ordered = selectedClipsFor(next);
            if (ordered.isEmpty()) {
                pt.clear();
                pc.clear();
            } else {
                pt = ordered.last().first;
                pc = ordered.last().second;
            }
        }
    } else {
        next.insert(key);
        pt = trackId;
        pc = clipId;
    }
    applySelection(next, pt, pc, true);
}

void TimelineWidget::selectClipRange(const QString &trackId, const QString &clipId) {
    const int row = rowForTrack(trackId);
    if (row < 0) {
        return;
    }
    // Clips on the clicked track ordered by start frame.
    QVector<QPair<int, QString>> items;
    for (const QJsonObject &clip : m_tracks[row].clips) {
        items.append(qMakePair(clip.value(QStringLiteral("start")).toInt(),
                               clip.value(QStringLiteral("id")).toString()));
    }
    std::sort(items.begin(), items.end(), [](const QPair<int, QString> &a, const QPair<int, QString> &b) {
        return a.first < b.first;
    });
    int anchorIndex = -1;
    int clickedIndex = -1;
    for (int i = 0; i < items.size(); ++i) {
        if (items[i].second == clipId) {
            clickedIndex = i;
        }
        if (m_selectedTrack == trackId && items[i].second == m_selectedClip) {
            anchorIndex = i;
        }
    }
    if (clickedIndex < 0) {
        return;
    }
    if (anchorIndex < 0) {
        // No anchor on this track yet: the Shift+click starts a new selection.
        QSet<QString> next;
        next.insert(clipKey(trackId, clipId));
        applySelection(next, trackId, clipId, true);
        return;
    }
    QSet<QString> next;
    const int lo = qMin(anchorIndex, clickedIndex);
    const int hi = qMax(anchorIndex, clickedIndex);
    for (int i = lo; i <= hi; ++i) {
        next.insert(clipKey(trackId, items[i].second));
    }
    applySelection(next, trackId, m_selectedClip, true);
}

void TimelineWidget::setApprovalHighlight(const QVector<ClipRef> &clips,
                                          const QStringList &tracks, int firstFrame) {
    m_approvalClips.clear();
    m_approvalTracks.clear();
    for (const ClipRef &ref : clips) {
        if (!ref.first.isEmpty() && !ref.second.isEmpty()) {
            m_approvalClips.insert(clipKey(ref.first, ref.second));
        }
    }
    for (const QString &track : tracks) {
        if (!track.isEmpty()) {
            m_approvalTracks.insert(track);
        }
    }
    m_approvalFrame = firstFrame;
    update();
}

void TimelineWidget::clearApprovalHighlight() {
    if (m_approvalClips.isEmpty() && m_approvalTracks.isEmpty() && m_approvalFrame < 0) {
        return;
    }
    m_approvalClips.clear();
    m_approvalTracks.clear();
    m_approvalFrame = -1;
    update();
}

QJsonObject TimelineWidget::selectedClipObject() const {
    for (const Track &track : m_tracks) {
        if (track.id != m_selectedTrack) {
            continue;
        }
        for (const QJsonObject &clip : track.clips) {
            if (clip.value(QStringLiteral("id")).toString() == m_selectedClip) {
                return clip;
            }
        }
    }
    return QJsonObject();
}

QString TimelineWidget::activeTrack() const {
    if (!m_activeTrack.isEmpty() && rowForTrack(m_activeTrack) >= 0) {
        return m_activeTrack;
    }
    // No active track yet: use the lowest video track (v1 in Kdenlive layout).
    for (int row = m_tracks.size() - 1; row >= 0; --row) {
        if (!m_tracks[row].audio) {
            return m_tracks[row].id;
        }
    }
    for (int row = m_tracks.size() - 1; row >= 0; --row) {
        return m_tracks[row].id;
    }
    return QString();
}

void TimelineWidget::setActiveTrack(const QString &trackId) {
    if (trackId.isEmpty() || rowForTrack(trackId) < 0 || m_activeTrack == trackId) {
        return;
    }
    m_activeTrack = trackId;
    update();
    emit activeTrackChanged(m_activeTrack);
}

void TimelineWidget::setSnapEnabled(bool enabled) {
    m_snapEnabled = enabled;
    update();
}

// ---------------------------------------------------------------------------
// View (fit or zoomed window)

bool TimelineWidget::isZoomed() const {
    return m_duration > 0 && m_viewFrames > 0 && m_viewFrames < static_cast<double>(m_duration) - 0.001;
}

double TimelineWidget::viewFrames() const {
    if (m_duration <= 0) {
        return 0.0;
    }
    if (m_viewFrames > 0) {
        return qMin(m_viewFrames, static_cast<double>(m_duration));
    }
    return static_cast<double>(m_duration);
}

double TimelineWidget::viewStart() const {
    if (!isZoomed()) {
        return 0.0;
    }
    return qBound(0.0, m_viewStart, qMax(0.0, static_cast<double>(m_duration) - m_viewFrames));
}

void TimelineWidget::clampView() {
    if (m_duration <= 0) {
        m_viewFrames = 0.0;
        m_viewStart = 0.0;
        return;
    }
    if (m_viewFrames > 0) {
        if (m_viewFrames >= static_cast<double>(m_duration) - 0.001) {
            m_viewFrames = 0.0;
            m_viewStart = 0.0;
        } else {
            m_viewFrames = qMax(1.0, m_viewFrames);
            m_viewStart = qBound(0.0, m_viewStart, static_cast<double>(m_duration) - m_viewFrames);
        }
    } else {
        m_viewStart = 0.0;
    }
}

void TimelineWidget::zoomBy(double factor) {
    zoomByAt(factor, -1.0);
}

void TimelineWidget::zoomByAt(double factor, double anchorFrame) {
    if (m_duration <= 0 || factor <= 0.0) {
        return;
    }
    const double current = viewFrames();
    const double anchor = anchorFrame >= 0.0
        ? anchorFrame
        : qBound(viewStart(), static_cast<double>(m_playhead), viewStart() + current);
    const double fraction = current > 0.0 ? qBound(0.0, (anchor - viewStart()) / current, 1.0) : 0.0;
    const double minFrames = qMin(static_cast<double>(m_duration), 20.0);
    double next = qBound(minFrames, current / factor, static_cast<double>(m_duration));
    if (next >= static_cast<double>(m_duration) - 0.001) {
        const bool changed = isZoomed();
        m_viewFrames = 0.0;
        m_viewStart = 0.0;
        update();
        if (changed) {
            emit viewChanged();
        }
        return;
    }
    m_viewFrames = next;
    m_viewStart = qBound(0.0, anchor - fraction * next, static_cast<double>(m_duration) - next);
    update();
    emit viewChanged();
}

void TimelineWidget::resetZoom() {
    const bool changed = isZoomed() || m_viewStart != 0.0;
    m_viewFrames = 0.0;
    m_viewStart = 0.0;
    update();
    if (changed) {
        emit viewChanged();
    }
}

void TimelineWidget::setViewStart(double start) {
    if (!isZoomed()) {
        return;
    }
    const double clamped = qBound(0.0, start, static_cast<double>(m_duration) - m_viewFrames);
    if (qAbs(clamped - m_viewStart) < 0.0001) {
        return;
    }
    m_viewStart = clamped;
    if (!m_autoPanning && m_followPlayhead) {
        // A wheel, scrollbar or drag pan is an explicit manual view choice;
        // stop the view from snapping back during playback until toggled on.
        m_followPlayhead = false;
        emit followPlayheadChanged(false);
    }
    update();
    emit viewChanged();
}

void TimelineWidget::setFollowPlayhead(bool follow) {
    if (m_followPlayhead == follow) {
        return;
    }
    m_followPlayhead = follow;
    if (follow && isZoomed() && (m_playhead < viewStart()
                                 || m_playhead >= viewStart() + viewFrames())) {
        centerOnPlayhead();
    }
    emit followPlayheadChanged(follow);
}

void TimelineWidget::centerOnPlayhead() {
    if (!isZoomed()) {
        return;
    }
    const bool wasAuto = m_autoPanning;
    m_autoPanning = true;
    setViewStart(static_cast<double>(m_playhead) - m_viewFrames * 0.5);
    m_autoPanning = wasAuto;
}

// ---------------------------------------------------------------------------
// Geometry

QColor TimelineWidget::markerColor(const QJsonObject &marker) const {
    QColor color(marker.value(QStringLiteral("color")).toString());
    if (!color.isValid()) {
        const QString category = marker.value(QStringLiteral("category")).toString();
        for (const QJsonObject &cat : m_markerCategories) {
            if (!category.isEmpty() && cat.value(QStringLiteral("name")).toString() == category) {
                color = QColor(cat.value(QStringLiteral("color")).toString());
                break;
            }
        }
    }
    return color.isValid() ? color : QColor(0x9b, 0x59, 0xb6);
}

int TimelineWidget::markerAtX(int x) const {
    if (x < m_labelWidth || m_duration <= 0) {
        return -1;
    }
    int best = -1;
    int bestDistance = 7;
    for (int i = 0; i < m_markers.size(); ++i) {
        const int frame = m_markers[i].value(QStringLiteral("frame")).toInt();
        const int mx = qRound(frameToX(frame));
        if (mx < timelineLeft() - 2 || mx > timelineRight() + 2) {
            continue;
        }
        const int distance = qAbs(x - mx);
        if (distance <= bestDistance) {
            bestDistance = distance;
            best = i;
        }
    }
    return best;
}

QPoint TimelineWidget::markerFlagPoint(const QString &markerId) const {
    for (const QJsonObject &marker : m_markers) {
        if (marker.value(QStringLiteral("id")).toString() != markerId) {
            continue;
        }
        int frame = marker.value(QStringLiteral("frame")).toInt();
        if (m_dragMode == DragMode::Marker && markerId == m_dragMarkerId) {
            frame = m_previewMarkerFrame;
        }
        return QPoint(qRound(frameToX(frame)) + 3, m_rulerHeight - 8);
    }
    return QPoint();
}

QStringList TimelineWidget::rowTrackIds() const {
    QStringList ids;
    for (const Track &track : m_tracks) {
        ids.append(track.id);
    }
    return ids;
}

QPoint TimelineWidget::pointForFrame(int row, double frame) const {
    if (row < 0 || row >= m_tracks.size()) {
        return QPoint();
    }
    const QRect rowRect = trackRowRect(row);
    return QPoint(qRound(frameToX(frame)), rowRect.center().y());
}

QPoint TimelineWidget::headerCenterPoint(int row) const {
    if (row < 0 || row >= m_tracks.size()) {
        return QPoint();
    }
    const QRect rowRect = trackRowRect(row);
    return QPoint(24, rowRect.center().y());
}

QRect TimelineWidget::headerChipRect(int row, int chip) const {
    // The mute/hide/lock chips sit on their own caption line under the track
    // name, so the name gets the full header width instead of a 40 px column.
    const int total = 3 * kChipSize + 2 * kChipGap;
    const int x0 = m_labelWidth - 6 - total;
    const int y = m_rulerHeight + row * m_trackHeight + m_trackHeight - kChipSize - 3;
    return QRect(x0 + chip * (kChipSize + kChipGap), y, kChipSize, kChipSize);
}

QPoint TimelineWidget::headerChipPoint(int row, int chip) const {
    if (row < 0 || row >= m_tracks.size() || chip < 0 || chip > 2) {
        return QPoint();
    }
    return headerChipRect(row, chip).center();
}

int TimelineWidget::headerChipAt(const QPoint &pos) const {
    const int row = rowAt(pos.y());
    if (row < 0 || pos.x() >= m_labelWidth) {
        return -1;
    }
    for (int chip = 0; chip < 3; ++chip) {
        if (headerChipRect(row, chip).contains(pos)) {
            return chip;
        }
    }
    return -1;
}

int TimelineWidget::clampTrackRowToKind(int row, int origRow) const {
    if (origRow < 0 || origRow >= m_tracks.size()) {
        return -1;
    }
    const bool audio = m_tracks[origRow].audio;
    int first = origRow;
    int last = origRow;
    while (first > 0 && m_tracks[first - 1].audio == audio) {
        --first;
    }
    while (last + 1 < m_tracks.size() && m_tracks[last + 1].audio == audio) {
        ++last;
    }
    const int clamped = row < 0 ? first : row;
    return qBound(first, clamped, last);
}

double TimelineWidget::pixelsPerFrame() const {
    const double span = timelineRight() - timelineLeft();
    const double frames = viewFrames();
    if (span <= 0.0 || frames <= 0.0) {
        return 0.0;
    }
    return span / frames;
}

void TimelineWidget::setFrameRate(double fps) {
    const double next = fps > 0.0 ? fps : 25.0;
    if (qFuzzyCompare(m_fps, next)) {
        return;
    }
    m_fps = next;
    update();
}

void TimelineWidget::setWaveforms(const QHash<QString, QVector<double>> &waveforms) {
    m_waveforms = waveforms;
    update();
}

int TimelineWidget::waveformPeakCount(const QString &sourceId) const {
    return m_waveforms.value(sourceId).size();
}

int TimelineWidget::waveformClipCount() const {
    int count = 0;
    for (const Track &track : m_tracks) {
        if (!track.audio) {
            continue;
        }
        for (const QJsonObject &clip : track.clips) {
            const QString sourceId = clip.value(QStringLiteral("source_id")).toString();
            if (!m_waveforms.value(sourceId).isEmpty() && sourceLength(sourceId) > 0) {
                ++count;
            }
        }
    }
    return count;
}

int TimelineWidget::totalClipCount() const {
    int count = 0;
    for (const Track &track : m_tracks) {
        count += track.clips.size();
    }
    return count;
}

QString TimelineWidget::emptyActionText() const {
    if (m_tracks.isEmpty()) {
        return QStringLiteral("Open Project");
    }
    if (totalClipCount() == 0) {
        return QStringLiteral("Import Media");
    }
    return QString();
}

QRect TimelineWidget::emptyActionRect() const {
    if (emptyActionText().isEmpty()) {
        return QRect();
    }
    const QRect emptyArea(m_labelWidth, m_rulerHeight,
                          qMax(0, width() - m_labelWidth), qMax(0, height() - m_rulerHeight));
    const int buttonWidth = 140;
    const int buttonHeight = 30;
    const QRect button(emptyArea.center().x() - buttonWidth / 2,
                       emptyArea.center().y() + 22, buttonWidth, buttonHeight);
    return button.intersects(emptyArea) ? button : QRect();
}

double TimelineWidget::frameToX(double frame) const {
    const double left = timelineLeft();
    const double span = timelineRight() - left;
    const double frames = viewFrames();
    if (m_duration <= 0 || span <= 0 || frames <= 0) {
        return left;
    }
    return left + ((frame - viewStart()) / frames) * span;
}

double TimelineWidget::xToFrame(double x) const {
    const double left = timelineLeft();
    const double span = timelineRight() - left;
    const double frames = viewFrames();
    if (m_duration <= 0 || span <= 0 || frames <= 0) {
        return 0;
    }
    const double frame = viewStart() + ((x - left) / span) * frames;
    return qBound(0.0, frame, static_cast<double>(m_duration));
}

int TimelineWidget::rowAt(int y) const {
    if (y < m_rulerHeight) {
        return -1;
    }
    const int row = (y - m_rulerHeight) / m_trackHeight;
    return (row >= 0 && row < m_tracks.size()) ? row : -1;
}

int TimelineWidget::rowForTrack(const QString &trackId) const {
    for (int row = 0; row < m_tracks.size(); ++row) {
        if (m_tracks[row].id == trackId) {
            return row;
        }
    }
    return -1;
}

QRect TimelineWidget::trackRowRect(int row) const {
    return QRect(0, m_rulerHeight + row * m_trackHeight, width(), m_trackHeight);
}

QRect TimelineWidget::plotRect() const {
    return QRect(timelineLeft(), m_rulerHeight, qMax(0, timelineRight() - timelineLeft()),
                 qMax(0, height() - m_rulerHeight));
}

QRect TimelineWidget::rectForGeometry(int row, int start, int duration) const {
    const double x1 = frameToX(start);
    const double x2 = frameToX(start + duration);
    const QRect rowRect = trackRowRect(row);
    const int top = rowRect.top() + 7;
    const int height = m_trackHeight - 14;
    const double left = qMax(static_cast<double>(timelineLeft()) - 2.0, x1);
    const double right = qMin(static_cast<double>(timelineRight()) + 2.0, x2);
    const int widthPx = qMax(3, static_cast<int>(right - left));
    return QRect(static_cast<int>(left), top, widthPx, height);
}

QRect TimelineWidget::clipRect(int row, const QJsonObject &clip) const {
    return rectForGeometry(row,
                           clip.value(QStringLiteral("start")).toInt(),
                           clip.value(QStringLiteral("duration")).toInt());
}

int TimelineWidget::sourceLength(const QString &clipSourceId) const {
    return m_sourceLengths.value(clipSourceId, -1);
}

// ---------------------------------------------------------------------------
// Painting

void TimelineWidget::paintEvent(QPaintEvent *event) {
    Q_UNUSED(event);
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);
    painter.setRenderHint(QPainter::TextAntialiasing, true);
    const Theme::Colors &c = Theme::colors();
    const QFont baseFont = painter.font();
    const bool dark = Theme::isDark();
    painter.fillRect(rect(), c.trackBg);

    // Clip colour by lane: video is blue, audio alternates teal and green so
    // stacked dialogue/music tracks read apart at a glance.
    auto trackBaseColor = [this](int row) -> QColor {
        const Theme::Colors &pal = Theme::colors();
        if (row < 0 || row >= m_tracks.size()) {
            return pal.video;
        }
        if (!m_tracks.at(row).audio) {
            return pal.video;
        }
        int audioOrdinal = 0;
        for (int i = 0; i < row; ++i) {
            if (m_tracks.at(i).audio) {
                ++audioOrdinal;
            }
        }
        return audioOrdinal % 2 == 0 ? pal.audio : pal.green;
    };

    const bool trimmingClip = m_dragMode == DragMode::TrimLeft || m_dragMode == DragMode::TrimRight;
    const bool movingClips = m_dragMode == DragMode::MoveClip;
    auto isMovedClip = [this](const QString &trackId, const QString &clipId) {
        for (const DragClip &dc : m_dragClips) {
            if (dc.trackId == trackId && dc.clipId == clipId) {
                return true;
            }
        }
        return false;
    };

    // Track headers and row backgrounds.
    for (int row = 0; row < m_tracks.size(); ++row) {
        const Track &track = m_tracks[row];
        const QRect rowRect = trackRowRect(row);
        const bool active = track.id == activeTrack();
        painter.fillRect(rowRect, row % 2 == 0 ? c.rowEven : c.rowOdd);
        // A faint lane rule at the top of each track keeps rows legible without
        // heavy separators between them.
        QColor laneRule = c.line;
        laneRule.setAlpha(dark ? 110 : 130);
        painter.fillRect(QRect(m_labelWidth, rowRect.top(), width() - m_labelWidth, 1), laneRule);

        const QRect header(0, rowRect.top(), m_labelWidth, rowRect.height());
        QLinearGradient headerGradient(header.topLeft(), header.bottomLeft());
        if (active) {
            headerGradient.setColorAt(0.0, c.headerActive.lighter(108));
            headerGradient.setColorAt(1.0, c.headerActive.darker(106));
        } else if (dark) {
            // Narrow, near-black track headers like the reference.
            headerGradient.setColorAt(0.0, c.headerBg.darker(140));
            headerGradient.setColorAt(1.0, c.headerBg.darker(165));
        } else {
            headerGradient.setColorAt(0.0, c.headerBg.lighter(104));
            headerGradient.setColorAt(1.0, c.headerBg);
        }
        painter.fillRect(header, headerGradient);
        if (active) {
            QPainterPath marker;
            marker.addRoundedRect(QRectF(2.0, header.top() + 7.0, 3.0, header.height() - 14.0), 1.5, 1.5);
            painter.fillPath(marker, c.accent);
        }
        if (m_approvalTracks.contains(track.id)) {
            QColor tint = c.purple;
            tint.setAlpha(64);
            painter.fillRect(header, tint);
            painter.setPen(QPen(c.purple, 2));
            painter.setBrush(Qt::NoBrush);
            painter.drawRoundedRect(QRectF(header).adjusted(2.5, 3.5, -2.5, -3.5), 6, 6);
        }
        const bool dropTarget = m_dragMode == DragMode::TrackHeader && m_dragMoved
            && m_trackDropRow >= 0 && m_trackDropRow != m_trackOrigRow && row == m_trackDropRow;
        if (dropTarget) {
            QColor tint = c.accent;
            tint.setAlpha(64);
            painter.fillRect(header, tint);
            painter.setPen(QPen(c.accent, 2));
            painter.setBrush(Qt::NoBrush);
            painter.drawRoundedRect(QRectF(header).adjusted(2.5, 3.5, -2.5, -3.5), 6, 6);
        }

        // Row rule (soft) and column edge (crisp, accent while active).
        QColor rowRule = c.line;
        rowRule.setAlpha(dark ? 180 : 210);
        painter.setPen(QPen(rowRule, 1));
        painter.drawLine(m_labelWidth, rowRect.bottom(), width(), rowRect.bottom());
        painter.setPen(QPen(c.line, 1));
        painter.drawLine(m_labelWidth, rowRect.top(), m_labelWidth, rowRect.bottom());
        if (active) {
            painter.setPen(QPen(c.accent, 1));
            painter.drawLine(m_labelWidth, rowRect.top() + 1, m_labelWidth, rowRect.bottom() - 1);
        }

        // Id + name use the full header width; chips sit on the caption line.
        const int textWidth = m_labelWidth - 8 - 6;
        QFont trackFont = baseFont;
        trackFont.setPixelSize(11);
        trackFont.setBold(true);
        painter.setFont(trackFont);
        painter.setPen(track.audio ? trackBaseColor(row).lighter(160) : c.accent);
        painter.drawText(QRect(8, rowRect.top() + 4, textWidth, 17),
                         Qt::AlignLeft | Qt::AlignVCenter, track.id);
        QFont nameFont = baseFont;
        nameFont.setPixelSize(10);
        nameFont.setBold(false);
        painter.setFont(nameFont);
        painter.setPen(active ? c.text : c.textDim);
        painter.drawText(QRect(8, rowRect.top() + 20, textWidth, 14),
                         Qt::AlignLeft | Qt::AlignVCenter,
                         painter.fontMetrics().elidedText(track.name, Qt::ElideRight, textWidth));

        // Mute / hide / lock chips: quiet outline when off, filled when engaged.
        const bool states[3] = {track.muted, track.hidden, track.locked};
        const QColor activeFills[3] = {c.amber, c.purple, c.red};
        const QColor activeTexts[3] = {QColor(0x14, 0x18, 0x1f), QColor(0xff, 0xff, 0xff),
                                       QColor(0xff, 0xff, 0xff)};
        QFont chipFont = baseFont;
        chipFont.setPixelSize(10);
        chipFont.setBold(true);
        painter.setFont(chipFont);
        for (int chip = 0; chip < 3; ++chip) {
            const QRect rect = headerChipRect(row, chip);
            const QRectF chipRect = QRectF(rect).adjusted(0.5, 0.5, -0.5, -0.5);
            if (states[chip]) {
                painter.setPen(Qt::NoPen);
                painter.setBrush(activeFills[chip]);
            } else {
                painter.setPen(QPen(c.chipBorder, 1));
                painter.setBrush(c.chipBg);
            }
            painter.drawRoundedRect(chipRect, 4, 4);
            painter.setPen(states[chip] ? activeTexts[chip] : c.textDim);
            painter.drawText(rect, Qt::AlignCenter, QStringLiteral("MHL").mid(chip, 1));
        }
    }
    painter.setFont(baseFont);

    // Clips (clipped to the plot area so a zoomed view never paints over the
    // header column or the ruler).
    painter.save();
    painter.setClipRect(plotRect());
    const double visibleBegin = viewStart();
    const double visibleEnd = viewStart() + viewFrames();
    for (int row = 0; row < m_tracks.size(); ++row) {
        const Track &track = m_tracks[row];
        const bool dimmed = track.muted || track.hidden;
        for (const QJsonObject &clip : track.clips) {
            const int start = clip.value(QStringLiteral("start")).toInt();
            const int duration = clip.value(QStringLiteral("duration")).toInt();
            if (start + duration < visibleBegin || start > visibleEnd) {
                continue;
            }
            const QString clipId = clip.value(QStringLiteral("id")).toString();
            const bool isDragged = trimmingClip
                ? (track.id == m_dragTrackId && clipId == m_dragClipId)
                : (movingClips && isMovedClip(track.id, clipId));
            const bool selected = m_selected.contains(clipKey(track.id, clipId));
            const bool approvalClip = m_approvalClips.contains(clipKey(track.id, clipId));
            QColor base = trackBaseColor(row);
            // Titles get the purple lane colour from the reference timeline.
            const QString clipService = clip.value(QStringLiteral("service")).toString();
            const QString clipResource = clip.value(QStringLiteral("resource")).toString();
            const bool isTitleClip = !track.audio
                && (clipId.contains(QStringLiteral("title"), Qt::CaseInsensitive)
                    || clipService.contains(QStringLiteral("title"), Qt::CaseInsensitive)
                    || clipResource.contains(QStringLiteral("title"), Qt::CaseInsensitive));
            if (isTitleClip) {
                base = c.purple;
            }
            if (dimmed) {
                base = base.darker(165);
                base.setAlpha(140);
            }

            if (isDragged) {
                // Faint outline at the committed position while the preview is
                // drawn at the optimistic geometry below.
                const QRect original = clipRect(row, clip);
                QColor ghost = c.textDim;
                ghost.setAlpha(160);
                painter.setPen(QPen(ghost, 1, Qt::DashLine));
                painter.setBrush(Qt::NoBrush);
                painter.drawRoundedRect(QRectF(original).adjusted(0.5, 0.5, -0.5, -0.5), 6, 6);
                continue;
            }
            const QRect rect = clipRect(row, clip);
            const QRectF body = QRectF(rect).adjusted(0.5, 0.5, -0.5, -0.5);
            const qreal radius = 5.0;

            // Soft shadow so clips lift off the lane (stronger on light paper).
            if (!dark && !dimmed) {
                painter.setPen(Qt::NoPen);
                painter.setBrush(QColor(0, 0, 0, 22));
                painter.drawRoundedRect(body.adjusted(0.0, 1.5, 0.0, 1.5), radius, radius);
            }
            // Body: gentle top-to-bottom gradient with a glossy upper edge.
            QLinearGradient bodyGradient(body.topLeft(), body.bottomLeft());
            bodyGradient.setColorAt(0.0, selected ? base.lighter(128) : base.lighter(112));
            bodyGradient.setColorAt(0.55, selected ? base.lighter(116) : base);
            bodyGradient.setColorAt(1.0, selected ? base.lighter(104) : base.darker(112));
            painter.setPen(QPen(base.darker(155), 1));
            painter.setBrush(bodyGradient);
            painter.drawRoundedRect(body, radius, radius);

            // Strip-style caption bands: a darker title strip on top and a
            // quieter detail strip along the bottom, clipped to the body.
            QPainterPath bodyPath;
            bodyPath.addRoundedRect(body, radius, radius);
            const qreal topBand = qMin(16.0, body.height() * 0.34);
            const qreal bottomBand = qMin(14.0, body.height() * 0.30);
            if (rect.width() > 12) {
                painter.save();
                painter.setClipPath(bodyPath);
                painter.fillRect(QRectF(body.left(), body.top(), body.width(), topBand),
                                 QColor(0, 0, 0, dark ? 74 : 54));
                painter.fillRect(QRectF(body.left(), body.bottom() - bottomBand, body.width(), bottomBand),
                                 QColor(0, 0, 0, dark ? 52 : 38));
                QPainterPath gloss;
                gloss.addRoundedRect(QRectF(body.left() + 3.0, body.top() + 1.0,
                                            qMax(0.0, body.width() - 6.0), 1.2), 0.6, 0.6);
                painter.fillPath(gloss, QColor(255, 255, 255, selected ? 62 : 34));
                painter.restore();
            }
            if (track.audio && rect.width() > 8) {
                const double interiorTop = body.top() + topBand + 1.0;
                const double interiorBottom = body.bottom() - bottomBand - 1.0;
                const double centerY = (interiorTop + interiorBottom) / 2.0;
                painter.setPen(QPen(QColor(255, 255, 255, 40), 1.0));
                painter.drawLine(QPointF(rect.left() + 3.0, centerY), QPointF(rect.right() - 2.0, centerY));
                const QString sourceId = clip.value(QStringLiteral("source_id")).toString();
                const auto peaksIt = m_waveforms.constFind(sourceId);
                const int srcLen = sourceLength(sourceId);
                if (peaksIt != m_waveforms.constEnd() && !peaksIt->isEmpty() && srcLen > 0) {
                    const QVector<double> &peaks = *peaksIt;
                    const int clipIn = clip.value(QStringLiteral("source_in")).toInt();
                    const double amp = qMax(1.5, (interiorBottom - interiorTop) / 2.0);
                    const double left = rect.left() + 2.5;
                    const double right = rect.right() - 1.5;
                    QVector<QLineF> bars;
                    bars.reserve(qMax(1, rect.width()));
                    for (double x = left; x <= right; x += 1.0) {
                        const double frac = (x - rect.left()) / qMax(1, rect.width());
                        const double srcFrame = clipIn + frac * duration;
                        int idx = static_cast<int>(srcFrame / double(srcLen) * peaks.size());
                        idx = qBound(0, idx, peaks.size() - 1);
                        const double half = qBound(0.0, peaks.at(idx), 1.0) * amp;
                        if (half >= 0.4) {
                            bars.append(QLineF(x, centerY - half, x, centerY + half));
                        }
                    }
                    if (!bars.isEmpty()) {
                        QColor wave = base.lighter(dark ? 175 : 150);
                        wave.setAlpha(dark ? 200 : 220);
                        painter.save();
                        painter.setClipRect(body.adjusted(2.0, 2.0, -2.0, -2.0));
                        painter.setPen(QPen(wave, 1.0));
                        painter.drawLines(bars);
                        painter.restore();
                    }
                }
            }
            if (approvalClip) {
                QColor glow = c.purple;
                glow.setAlpha(90);
                painter.setPen(QPen(glow, 5.0));
                painter.setBrush(Qt::NoBrush);
                painter.drawRoundedRect(body.adjusted(-2.0, -2.0, 2.0, 2.0),
                                        radius + 2.0, radius + 2.0);
                QColor tint = c.purple;
                tint.setAlpha(46);
                painter.setPen(Qt::NoPen);
                painter.setBrush(tint);
                painter.drawRoundedRect(body.adjusted(1.0, 1.0, -1.0, -1.0),
                                        radius - 1.0, radius - 1.0);
                painter.setPen(QPen(c.purple, 2.0));
                painter.setBrush(Qt::NoBrush);
                painter.drawRoundedRect(body.adjusted(0.5, 0.5, -0.5, -0.5), radius, radius);
            }
            if (selected) {
                const bool primary = track.id == m_selectedTrack && clipId == m_selectedClip;
                if (primary) {
                    QColor glow = c.amber;
                    glow.setAlpha(60);
                    painter.setPen(QPen(glow, 3.5));
                    painter.setBrush(Qt::NoBrush);
                    painter.drawRoundedRect(body.adjusted(-1.5, -1.5, 1.5, 1.5), radius + 1.5, radius + 1.5);
                }
                QColor outline = c.amber;
                if (!primary) {
                    outline.setAlpha(170);
                }
                painter.setPen(QPen(outline, primary ? 2.0 : 1.25));
                painter.setBrush(Qt::NoBrush);
                if (primary) {
                    painter.drawRoundedRect(body.adjusted(1.0, 1.0, -1.0, -1.0), radius - 1.0, radius - 1.0);
                } else {
                    painter.drawRoundedRect(body.adjusted(0.5, 0.5, -0.5, -0.5), radius, radius);
                }
            }
            if (rect.width() > 38) {
                // Title in the top strip, duration tucked into the bottom strip.
                const QRectF titleRect(body.left() + 7.0, body.top() + 1.0,
                                       qMax(0.0, body.width() - 14.0), topBand - 1.0);
                const QRectF durationRect(body.left() + 7.0, body.bottom() - bottomBand,
                                          qMax(0.0, body.width() - 14.0), bottomBand);
                QFont clipFont = baseFont;
                clipFont.setPixelSize(10);
                clipFont.setBold(true);
                painter.setFont(clipFont);
                const QString title = painter.fontMetrics().elidedText(
                    clipId, Qt::ElideRight, static_cast<int>(titleRect.width()));
                painter.setPen(QColor(0, 0, 0, 110));
                painter.drawText(titleRect.translated(0, 1), Qt::AlignLeft | Qt::AlignVCenter, title);
                painter.setPen(QColor(0xf7, 0xf9, 0xff));
                painter.drawText(titleRect, Qt::AlignLeft | Qt::AlignVCenter, title);
                if (durationRect.width() > 22) {
                    QFont durationFont = clipFont;
                    durationFont.setPixelSize(Theme::kMinTextPx);
                    durationFont.setBold(false);
                    painter.setFont(durationFont);
                    painter.setPen(QColor(0xe6, 0xef, 0xff, 215));
                    painter.drawText(durationRect, Qt::AlignRight | Qt::AlignVCenter,
                                     QStringLiteral("%1f").arg(duration));
                }
            }
        }
    }
    painter.setFont(baseFont);

    // Optimistic preview of the dragged clip / trim.
    auto paintPreviewClip = [&](int previewRow, int start, int duration, const QString &title,
                                const QString &detail) {
        if (previewRow < 0 || previewRow >= m_tracks.size()) {
            return;
        }
        const QColor base = trackBaseColor(previewRow);
        const QRect rect = rectForGeometry(previewRow, start, duration);
        const QRectF body = QRectF(rect).adjusted(1.0, 1.0, -1.0, -1.0);
        // Lifted preview: brighter face, warm outline and a soft glow.
        QColor glow = c.amber;
        glow.setAlpha(56);
        painter.setPen(QPen(glow, 4.0));
        painter.setBrush(Qt::NoBrush);
        painter.drawRoundedRect(body.adjusted(-1.5, -1.5, 1.5, 1.5), 7.5, 7.5);
        QLinearGradient gradient(body.topLeft(), body.bottomLeft());
        gradient.setColorAt(0.0, base.lighter(150));
        gradient.setColorAt(0.55, base.lighter(124));
        gradient.setColorAt(1.0, base.lighter(104));
        painter.setPen(QPen(c.amber, 2.0));
        painter.setBrush(gradient);
        painter.drawRoundedRect(body, 6.0, 6.0);
        if (rect.width() > 38) {
            const QRect textRect = rect.adjusted(9, 5, -9, -5);
            QFont titleFont = baseFont;
            titleFont.setPixelSize(11);
            titleFont.setBold(true);
            painter.setFont(titleFont);
            painter.setPen(QColor(0, 0, 0, 96));
            const QString shownTitle = painter.fontMetrics().elidedText(title, Qt::ElideRight, textRect.width());
            painter.drawText(textRect.translated(0, 1), Qt::AlignLeft | Qt::AlignTop, shownTitle);
            painter.setPen(QColor(0xff, 0xff, 0xff));
            painter.drawText(textRect, Qt::AlignLeft | Qt::AlignTop, shownTitle);
            if (!detail.isEmpty()) {
                QFont detailFont = titleFont;
                detailFont.setPixelSize(10);
                detailFont.setBold(false);
                painter.setFont(detailFont);
                painter.setPen(QColor(0xff, 0xf6, 0xdf));
                painter.drawText(textRect, Qt::AlignLeft | Qt::AlignBottom,
                                 painter.fontMetrics().elidedText(detail, Qt::ElideRight, textRect.width()));
            }
        }
    };
    if (trimmingClip) {
        paintPreviewClip(rowForTrack(m_previewTrackId), m_previewStart, m_previewDuration,
                         m_dragClipId, dragLabel());
    } else if (movingClips) {
        // Every clip of the group is lifted and previewed at its offset.
        for (const DragClip &dc : m_dragClips) {
            const bool lead = dc.trackId == m_dragTrackId && dc.clipId == m_dragClipId;
            paintPreviewClip(rowForTrack(dc.previewTrackId), dc.previewStart, dc.origDuration,
                             dc.clipId, lead ? dragLabel() : QString());
        }
    }
    painter.setFont(baseFont);

    // Box-select marquee (only once the pointer moved past the click slop).
    if (m_dragMode == DragMode::BoxSelect && m_boxActive) {
        const QRect box = QRect(m_pressPos, m_boxPos).normalized();
        QColor fill = c.amber;
        fill.setAlpha(44);
        QColor edge = c.amber;
        edge.setAlpha(220);
        painter.setPen(QPen(edge, 1.25, Qt::DashLine));
        painter.setBrush(fill);
        painter.drawRoundedRect(QRectF(box).adjusted(0.5, 0.5, -0.5, -0.5), 5, 5);
    }
    painter.restore();

    // Snap indicator: an amber line at the snap point the preview is attached to.
    if ((trimmingClip || movingClips || m_dragMode == DragMode::Marker) && m_snapLineFrame >= 0.0) {
        const double sx = frameToX(m_snapLineFrame);
        if (sx >= timelineLeft() - 1 && sx <= timelineRight() + 1) {
            QColor halo = c.amber;
            halo.setAlpha(56);
            painter.setPen(QPen(halo, 4));
            painter.drawLine(QPointF(sx, m_rulerHeight), QPointF(sx, height() - m_pad));
            painter.setPen(QPen(c.amber, 1.5, Qt::DashLine));
            painter.drawLine(QPointF(sx, m_rulerHeight), QPointF(sx, height() - m_pad));
        }
    }

    // Ruler: the top part holds tick labels, the bottom strip holds markers.
    const int stripTop = m_rulerHeight - 14;
    const QRect ruler(0, 0, width(), m_rulerHeight);
    QLinearGradient rulerGradient(ruler.topLeft(), ruler.bottomLeft());
    rulerGradient.setColorAt(0.0, c.rulerBg.lighter(108));
    rulerGradient.setColorAt(1.0, c.rulerBg);
    painter.fillRect(ruler, rulerGradient);
    painter.setPen(QPen(c.line, 1));
    painter.drawLine(0, m_rulerHeight, width(), m_rulerHeight);
    painter.drawLine(m_labelWidth, 0, m_labelWidth, m_rulerHeight);
    QColor stripRule = c.line;
    stripRule.setAlpha(170);
    painter.setPen(QPen(stripRule, 1));
    painter.drawLine(m_labelWidth, stripTop, width(), stripTop);

    // Left cell: no title text (the reference shows only the timing area);
    // a small zoom pill appears only while the timeline is zoomed in.
    if (isZoomed()) {
        const QString zoomText = QStringLiteral("%1x").arg(
            viewFrames() > 0 ? static_cast<double>(m_duration) / viewFrames() : 1.0, 0, 'f', 1);
        QFont zoomFont = baseFont;
        zoomFont.setPixelSize(10);
        zoomFont.setBold(true);
        painter.setFont(zoomFont);
        const int pillWidth = painter.fontMetrics().horizontalAdvance(zoomText) + 12;
        const QRectF pill((m_labelWidth - pillWidth) / 2.0, (stripTop - 17.0) / 2.0, pillWidth, 17.0);
        painter.setPen(Qt::NoPen);
        painter.setBrush(c.accentSoft);
        painter.drawRoundedRect(pill, 5, 5);
        painter.setPen(c.accent);
        painter.drawText(pill, Qt::AlignCenter, zoomText);
    }
    if (m_markers.isEmpty() && m_duration > 0) {
        QFont stripFont = baseFont;
        stripFont.setPixelSize(10);
        painter.setFont(stripFont);
        painter.setPen(c.textFaint);
        painter.drawText(QRect(m_labelWidth + 10, stripTop, 240, m_rulerHeight - stripTop),
                         Qt::AlignLeft | Qt::AlignVCenter, QStringLiteral("no markers"));
    }
    if (m_duration > 0) {
        const double frames = viewFrames();
        const double begin = viewStart();
        const double end = begin + frames;
        const int step = niceStep(qMax(1, static_cast<int>(std::ceil(frames))));
        QFont small = baseFont;
        small.setPixelSize(10);
        painter.setFont(small);
        double first = std::floor(begin / step) * step;
        if (first < 0.0) {
            first = 0.0;
        }
        // Ruler labels are timecodes (00:00:00:00) as in the reference; a label
        // is skipped when it would collide with the previous one.
        const int labelWidth = qMax(64, painter.fontMetrics().horizontalAdvance(
                                           QStringLiteral("00:00:00:00")) + 2);
        int lastLabelRight = -10000;
        for (double frame = first; frame <= end + 0.5; frame += step) {
            const double x = frameToX(frame);
            if (x < timelineLeft() - 0.5 || x > timelineRight() + 0.5) {
                continue;
            }
            const int ix = static_cast<int>(qRound(x));
            QColor tick = c.chipBorder;
            tick.setAlpha(200);
            painter.setPen(QPen(tick, 1));
            painter.drawLine(ix, stripTop - 6, ix, stripTop);
            if (ix + 4 < lastLabelRight + 8) {
                continue;
            }
            painter.setPen(c.textDim);
            painter.drawText(QRect(ix + 4, 2, labelWidth, stripTop - 8),
                             Qt::AlignLeft | Qt::AlignVCenter,
                             Timecode::format(static_cast<int>(qRound(frame)), m_fps));
            lastLabelRight = ix + 4 + labelWidth;
        }
        // Markers: range bar across the strip, flag at the start frame, and
        // an elided comment up to the next marker. The marker at the playhead
        // gets a light outline so "Remove Marker at Playhead" is predictable.
        for (int i = 0; i < m_markers.size(); ++i) {
            const QJsonObject &marker = m_markers[i];
            const bool isDraggedMarker = m_dragMode == DragMode::Marker
                && marker.value(QStringLiteral("id")).toString() == m_dragMarkerId;
            const int frame = isDraggedMarker
                ? m_previewMarkerFrame
                : marker.value(QStringLiteral("frame")).toInt();
            const QJsonValue durationValue = marker.value(QStringLiteral("duration"));
            const int range = durationValue.isDouble() ? durationValue.toInt() : 0;
            const double rawFlagX = frameToX(frame);
            const double rawEndX = frameToX(qMin(m_duration, frame + range));
            if (range > 0) {
                if (rawEndX <= timelineLeft() || rawFlagX >= timelineRight()) {
                    continue;
                }
            } else if (rawFlagX < timelineLeft() - 2 || rawFlagX > timelineRight() + 2) {
                continue;
            }
            const QColor color = markerColor(marker);
            const int flagX = qRound(rawFlagX);
            const bool flagVisible = rawFlagX >= timelineLeft() && rawFlagX <= width() - 10;
            const bool active = frame == m_playhead || isDraggedMarker;

            if (range > 0) {
                const int barLeft = qMax(timelineLeft(), flagX);
                const int barRight = qMin(width() - 10, qRound(rawEndX));
                if (barRight > barLeft) {
                    const QRectF bar(barLeft, stripTop + 2.5, barRight - barLeft,
                                     m_rulerHeight - stripTop - 5);
                    QColor fill = color;
                    fill.setAlpha(active ? 110 : 62);
                    painter.setPen(QPen(color, 1));
                    painter.setBrush(fill);
                    painter.drawRoundedRect(bar, 3, 3);
                }
            }
            if (!flagVisible) {
                continue;
            }

            // Little pennant with a soft shadow; the active marker gets a
            // bright hairline so it reads against any marker colour.
            QPainterPath flag;
            flag.moveTo(flagX, stripTop + 1);
            flag.lineTo(flagX + 9, stripTop + 1);
            flag.lineTo(flagX + 9, stripTop + 8);
            flag.lineTo(flagX + 4.5, stripTop + 13);
            flag.lineTo(flagX, stripTop + 8);
            flag.closeSubpath();
            painter.setPen(Qt::NoPen);
            painter.setBrush(QColor(0, 0, 0, 70));
            painter.drawPath(flag.translated(0, 1));
            painter.setPen(active ? QPen(QColor(0xfa, 0xfb, 0xfd), 1.5) : QPen(color.darker(140), 0.8));
            painter.setBrush(active ? color.lighter(112) : color);
            painter.drawPath(flag);

            int limit = qRound(frameToX(m_duration));
            for (int j = 0; j < m_markers.size(); ++j) {
                const int other = m_markers[j].value(QStringLiteral("frame")).toInt();
                if (other > frame) {
                    limit = qMin(limit, qRound(frameToX(other)) - 4);
                }
            }
            limit = qMin(limit, width() - 6);
            const int labelWidth = limit - (flagX + 13);
            if (labelWidth > 18 && flagX + 13 < timelineRight()) {
                const QString text = marker.value(QStringLiteral("text")).toString().isEmpty()
                    ? marker.value(QStringLiteral("id")).toString()
                    : marker.value(QStringLiteral("text")).toString();
                QFont markerFont = baseFont;
                markerFont.setPixelSize(10);
                markerFont.setBold(active);
                painter.setFont(markerFont);
                painter.setPen(active ? QColor(0xfa, 0xfb, 0xfd) : color.lighter(140));
                const QRect labelRect(flagX + 13, stripTop, labelWidth, m_rulerHeight - stripTop);
                painter.drawText(labelRect, Qt::AlignLeft | Qt::AlignVCenter,
                                 painter.fontMetrics().elidedText(text, Qt::ElideRight, labelWidth));
            }
        }
        // Restore the widget font for the "no session" hint and playhead.
        painter.setFont(baseFont);
    }
    painter.setFont(baseFont);

    const int totalClips = totalClipCount();
    if (m_tracks.isEmpty() || totalClips == 0) {
        // Empty state: a quiet title, one line of guidance and a direct action.
        const QRect emptyArea(m_labelWidth, m_rulerHeight, width() - m_labelWidth, height() - m_rulerHeight);
        const bool noSession = m_tracks.isEmpty();
        QFont emptyTitle = baseFont;
        emptyTitle.setPixelSize(14);
        emptyTitle.setBold(true);
        painter.setFont(emptyTitle);
        painter.setPen(c.textDim);
        painter.drawText(emptyArea.adjusted(0, -10, 0, -10), Qt::AlignCenter,
                         noSession ? QStringLiteral("No session loaded")
                                   : QStringLiteral("Timeline is empty"));
        QFont emptyHint = baseFont;
        emptyHint.setPixelSize(11);
        painter.setFont(emptyHint);
        painter.setPen(c.textFaint);
        painter.drawText(
            emptyArea.adjusted(0, 12, 0, 12), Qt::AlignCenter,
            painter.fontMetrics().elidedText(
                noSession ? QStringLiteral("Open a project or start from a template to begin editing")
                          : QStringLiteral("Import media or drag files here to add clips"),
                Qt::ElideRight, qMax(40, emptyArea.width() - 32)));
        painter.setFont(baseFont);
        const QRect button = emptyActionRect();
        if (button.isValid()) {
            QFont buttonFont = baseFont;
            buttonFont.setPixelSize(12);
            buttonFont.setWeight(QFont::DemiBold);
            painter.setFont(buttonFont);
            painter.setPen(Qt::NoPen);
            painter.setBrush(c.accent);
            painter.drawRoundedRect(QRectF(button), 7.0, 7.0);
            painter.setPen(dark ? QColor(0x0b, 0x12, 0x20) : QColor(0xff, 0xff, 0xff));
            painter.drawText(button, Qt::AlignCenter, emptyActionText());
            painter.setFont(baseFont);
        }
    }

    // Playhead: white on the dark timeline (dark ink on light paper), with a
    // soft halo, a crisp stem and a small rounded pennant at the ruler.
    if (m_duration > 0) {
        const double x = frameToX(m_playhead);
        if (x >= timelineLeft() - 1 && x <= width() - 1) {
            const QColor playheadColor = dark ? QColor(0xf2, 0xf2, 0xf2) : QColor(0x1c, 0x1c, 0x1e);
            QColor glow = playheadColor;
            glow.setAlpha(dark ? 40 : 28);
            painter.setPen(QPen(glow, 5.0, Qt::SolidLine, Qt::RoundCap));
            painter.drawLine(QPointF(x, 13), QPointF(x, height() - m_pad));
            painter.setPen(QPen(playheadColor, 1.6, Qt::SolidLine, Qt::RoundCap));
            painter.drawLine(QPointF(x, 13), QPointF(x, height() - m_pad));
            QPainterPath head;
            head.moveTo(x - 5.0, 3.0);
            head.lineTo(x + 5.0, 3.0);
            head.lineTo(x + 5.0, 7.0);
            head.lineTo(x, 12.5);
            head.lineTo(x - 5.0, 7.0);
            head.closeSubpath();
            painter.setPen(QPen(playheadColor.darker(130), 0.8));
            painter.setBrush(playheadColor);
            painter.drawPath(head);

            // Frame-number chip beside the playhead while ruler-dragging or
            // wheel-scrubbing, so the landing frame is readable before release.
            if (m_dragMode == DragMode::Playhead || m_frameTipVisible) {
                QFont tipFont = baseFont;
                tipFont.setPixelSize(11);
                tipFont.setBold(true);
                painter.setFont(tipFont);
                const QString tipText = QStringLiteral("F %1").arg(m_playhead);
                const int tipWidth = painter.fontMetrics().horizontalAdvance(tipText) + 18;
                const int tipHeight = 22;
                int tipX = qRound(x) + 9;
                if (tipX + tipWidth > width() - 4) {
                    tipX = qRound(x) - tipWidth - 9;
                }
                tipX = qBound(timelineLeft(), tipX, qMax(timelineLeft(), width() - tipWidth - 4));
                const int tipY = qBound(m_rulerHeight + 4, m_rulerHeight + 4, height() - tipHeight - 4);
                const QRectF tip(tipX, tipY, tipWidth, tipHeight);
                QColor tipFill = dark ? QColor(0x14, 0x18, 0x20, 238) : QColor(0xfa, 0xfb, 0xfd, 242);
                QColor tipInk = dark ? QColor(0xf4, 0xf6, 0xfa) : QColor(0x14, 0x18, 0x20);
                painter.setPen(QPen(c.accent, 1));
                painter.setBrush(tipFill);
                painter.drawRoundedRect(tip, 6, 6);
                painter.setPen(tipInk);
                painter.drawText(tip, Qt::AlignCenter, tipText);
                painter.setFont(baseFont);
            }
        }
    }

    // File drop indicator: an accent line at the landing frame with a small
    // frame chip so the drop position is readable before release.
    if (m_dropFrame >= 0) {
        const double dx = frameToX(m_dropFrame);
        painter.setPen(QPen(c.accent, 2, Qt::SolidLine, Qt::RoundCap));
        painter.drawLine(QPointF(dx, m_rulerHeight), QPointF(dx, height() - m_pad));
        QFont dropFont = baseFont;
        dropFont.setPixelSize(11);
        dropFont.setBold(true);
        painter.setFont(dropFont);
        const QString dropText = QStringLiteral("Drop F %1").arg(m_dropFrame);
        const int dropWidth = painter.fontMetrics().horizontalAdvance(dropText) + 16;
        const int dropHeight = 20;
        int dropX = qRound(dx) + 8;
        if (dropX + dropWidth > width() - 4) {
            dropX = qRound(dx) - dropWidth - 8;
        }
        dropX = qBound(timelineLeft(), dropX, qMax(timelineLeft(), width() - dropWidth - 4));
        const QRectF dropChip(dropX, m_rulerHeight + 4, dropWidth, dropHeight);
        painter.setPen(QPen(c.accent, 1));
        painter.setBrush(dark ? QColor(0x14, 0x18, 0x20, 238) : QColor(0xfa, 0xfb, 0xfd, 242));
        painter.drawRoundedRect(dropChip, 6, 6);
        painter.setPen(dark ? QColor(0xf4, 0xf6, 0xfa) : QColor(0x14, 0x18, 0x20));
        painter.drawText(dropChip, Qt::AlignCenter, dropText);
        painter.setFont(baseFont);
    }

    // Keyboard focus marker: a quiet accent hairline along the top edge rather
    // than a box around the whole timeline (the reference has no such outline).
    if (hasFocus()) {
        painter.setPen(QPen(c.accent, 2));
        painter.drawLine(QPointF(0, 1), QPointF(width(), 1));
    }
}

QString TimelineWidget::dragLabel() const {
    QString label;
    switch (m_dragMode) {
    case DragMode::MoveClip:
        label = QStringLiteral("%1  @%2").arg(m_previewTrackId).arg(m_previewStart);
        break;
    case DragMode::TrimLeft:
        label = QStringLiteral("%1trim start %2  in %3  %4f")
                    .arg(m_rippleTrim ? QStringLiteral("ripple ") : QString())
                    .arg(m_previewStart).arg(m_previewSourceIn).arg(m_previewDuration);
        break;
    case DragMode::TrimRight:
        label = QStringLiteral("%1%2f")
                    .arg(m_rippleTrim ? QStringLiteral("ripple ") : QString())
                    .arg(m_previewDuration);
        break;
    case DragMode::Marker:
        label = QStringLiteral("marker @%1").arg(m_previewMarkerFrame);
        break;
    case DragMode::TrackHeader:
        label = QStringLiteral("%1 -> row %2").arg(m_dragTrackId).arg(m_trackDropRow);
        break;
    default:
        return QString();
    }
    if (m_snapLineFrame >= 0.0) {
        label += QStringLiteral("  snap %1").arg(static_cast<int>(qRound(m_snapLineFrame)));
    }
    return label;
}

QString TimelineWidget::computeGestureReadout() const {
    if (m_dragMode == DragMode::MoveClip && !m_dragClips.isEmpty()) {
        int minStart = m_dragClips.first().previewStart;
        int maxEnd = minStart + m_dragClips.first().origDuration;
        for (const DragClip &dc : m_dragClips) {
            minStart = qMin(minStart, dc.previewStart);
            maxEnd = qMax(maxEnd, dc.previewStart + dc.origDuration);
        }
        return QStringLiteral("Start %1  End %2  Duration %3f")
            .arg(minStart).arg(maxEnd).arg(maxEnd - minStart);
    }
    if (m_dragMode == DragMode::TrimLeft || m_dragMode == DragMode::TrimRight) {
        return QStringLiteral("Start %1  End %2  Duration %3f")
            .arg(m_previewStart).arg(m_previewStart + m_previewDuration).arg(m_previewDuration);
    }
    return QString();
}

void TimelineWidget::publishGestureReadout() {
    const QString next = computeGestureReadout();
    if (next == m_gestureReadout) {
        return;
    }
    m_gestureReadout = next;
    emit gestureInfoChanged(m_gestureReadout);
}

void TimelineWidget::hideFrameTooltip() {
    m_frameTipTimer.stop();
    m_frameTipVisible = false;
}

void TimelineWidget::stopEdgeAutoScroll() {
    m_autoScrollTimer.stop();
    m_autoScrollDirection = 0;
    m_autoScrollSpeed = 0.0;
}

void TimelineWidget::updateEdgeAutoScroll(const QPoint &pos) {
    if (!isZoomed() || (m_dragMode != DragMode::MoveClip && m_dragMode != DragMode::TrimLeft
                        && m_dragMode != DragMode::TrimRight
                        && m_dragMode != DragMode::BoxSelect)) {
        stopEdgeAutoScroll();
        return;
    }
    const int left = timelineLeft() + 26;
    const int right = timelineRight() - 26;
    if (pos.x() >= left && pos.x() <= right) {
        stopEdgeAutoScroll();
        return;
    }
    const int direction = pos.x() < left ? -1 : 1;
    const double distance = direction < 0 ? qMax(0, pos.x() - timelineLeft())
                                          : qMax(0, timelineRight() - pos.x());
    const double span = qMax(1.0, static_cast<double>(qMax(1, right - left)));
    const double nearness = qBound(0.0, 1.0 - distance / span, 1.0);
    m_autoScrollDirection = direction;
    // Speed ramps from a gentle crawl at the margin to a brisk pan at the edge.
    m_autoScrollSpeed = 0.22 + 0.78 * nearness;
    m_autoScrollPos = pos;
    if (!m_autoScrollTimer.isActive()) {
        m_autoScrollTimer.start();
    }
}

void TimelineWidget::applyEdgeAutoScroll() {
    if (m_dragMode == DragMode::None || m_dragMode == DragMode::Playhead
        || m_dragMode == DragMode::TrackHeader || m_dragMode == DragMode::Marker
        || !isZoomed() || m_autoScrollDirection == 0) {
        stopEdgeAutoScroll();
        return;
    }
    const double ppf = pixelsPerFrame();
    if (ppf <= 0.0) {
        stopEdgeAutoScroll();
        return;
    }
    const double pixelsPerTick = m_autoScrollDirection * (2.0 + 20.0 * m_autoScrollSpeed);
    const double before = viewStart();
    const bool wasAuto = m_autoPanning;
    m_autoPanning = true;
    setViewStart(before + pixelsPerTick / ppf);
    m_autoPanning = wasAuto;
    if (qAbs(viewStart() - before) < 0.0001) {
        // Hit the start or end of the project: nothing more to reveal.
        stopEdgeAutoScroll();
        return;
    }
    // Re-evaluate the drag at the edge pointer so the preview/trim keeps pace
    // with the newly revealed frames.
    updateDrag(m_autoScrollPos);
}

// ---------------------------------------------------------------------------
// Snapping

double TimelineWidget::snapFrameFor(double value, const QString &excludeClipId) const {
    const double ppf = pixelsPerFrame();
    if (ppf <= 0.0) {
        return -1.0;
    }
    const double tolerance = m_snapTolerancePx / ppf;
    double bestAbs = tolerance + 1e-9;
    double best = -1.0;
    for (const SnapPoint &point : m_snapPoints) {
        if (!excludeClipId.isEmpty() && point.clipId == excludeClipId) {
            continue;
        }
        const double delta = qAbs(point.frame - value);
        if (delta <= bestAbs) {
            bestAbs = delta;
            best = point.frame;
        }
    }
    return best;
}

// ---------------------------------------------------------------------------
// Mouse & keyboard handling

void TimelineWidget::applyMouseX(int x) {
    const int frame = qRound(xToFrame(x));
    m_playhead = qBound(0, frame, m_duration);
    m_frameTipVisible = true;
    m_frameTipTimer.stop();
    update();
    emit playheadChanged(m_playhead);
}

void TimelineWidget::updateHoverCursor(const QPoint &pos) {
    if (m_dragMode != DragMode::None) {
        return;
    }
    if (pos.y() < m_rulerHeight && pos.x() >= m_labelWidth && markerAtX(pos.x()) >= 0) {
        setCursor(Qt::SizeHorCursor);
        return;
    }
    const int row = rowAt(pos.y());
    if (row >= 0 && pos.x() < m_labelWidth) {
        setCursor(headerChipAt(pos) >= 0 ? Qt::PointingHandCursor : Qt::ArrowCursor);
        return;
    }
    if (row >= 0 && pos.x() >= m_labelWidth) {
        const double frame = xToFrame(pos.x());
        const Track &track = m_tracks[row];
        for (const QJsonObject &clip : track.clips) {
            const int start = clip.value(QStringLiteral("start")).toInt();
            const int duration = clip.value(QStringLiteral("duration")).toInt();
            if (frame >= start && frame <= start + duration) {
                const QRect rect = clipRect(row, clip);
                if (qAbs(pos.x() - rect.left()) <= m_edgeGrab
                    || qAbs(pos.x() - rect.right()) <= m_edgeGrab) {
                    setCursor(Qt::SizeHorCursor);
                } else {
                    setCursor(Qt::OpenHandCursor);
                }
                return;
            }
        }
    }
    setCursor(Qt::PointingHandCursor);
}

void TimelineWidget::leaveEvent(QEvent *event) {
    Q_UNUSED(event);
    if (m_dragMode == DragMode::None) {
        setCursor(Qt::PointingHandCursor);
    }
}

QStringList TimelineWidget::localFilesFromMime(const QMimeData *mime) {
    QStringList paths;
    if (!mime || !mime->hasUrls()) {
        return paths;
    }
    for (const QUrl &url : mime->urls()) {
        if (!url.isLocalFile()) {
            continue;
        }
        const QString path = url.toLocalFile();
        if (!path.isEmpty()) {
            paths << path;
        }
    }
    return paths;
}

void TimelineWidget::updateDropPreview(const QPoint &pos) {
    int frame = -1;
    QString trackId;
    if (m_duration > 0 && pos.x() >= timelineLeft() && pos.x() <= timelineRight()) {
        frame = qBound(0, qRound(xToFrame(pos.x())), m_duration);
        const int row = rowAt(pos.y());
        if (row >= 0 && row < m_tracks.size()) {
            trackId = m_tracks.at(row).id;
        }
    }
    if (frame != m_dropFrame || trackId != m_dropTrackId) {
        m_dropFrame = frame;
        m_dropTrackId = trackId;
        update();
    } else if (frame >= 0) {
        update();
    }
}

void TimelineWidget::clearDropPreview() {
    if (m_dropFrame >= 0 || !m_dropTrackId.isEmpty()) {
        m_dropFrame = -1;
        m_dropTrackId.clear();
        update();
    }
}

void TimelineWidget::dragEnterEvent(QDragEnterEvent *event) {
    if (!localFilesFromMime(event->mimeData()).isEmpty()) {
        updateDropPreview(event->position().toPoint());
        event->acceptProposedAction();
        return;
    }
    QWidget::dragEnterEvent(event);
}

void TimelineWidget::dragMoveEvent(QDragMoveEvent *event) {
    if (!localFilesFromMime(event->mimeData()).isEmpty()) {
        updateDropPreview(event->position().toPoint());
        event->acceptProposedAction();
        return;
    }
    QWidget::dragMoveEvent(event);
}

void TimelineWidget::dragLeaveEvent(QDragLeaveEvent *event) {
    clearDropPreview();
    QWidget::dragLeaveEvent(event);
}

void TimelineWidget::dropEvent(QDropEvent *event) {
    const QStringList paths = localFilesFromMime(event->mimeData());
    if (paths.isEmpty()) {
        QWidget::dropEvent(event);
        return;
    }
    const QPoint pos = event->position().toPoint();
    const int frame = m_duration > 0 ? qBound(0, qRound(xToFrame(pos.x())), m_duration) : 0;
    const int row = rowAt(pos.y());
    QString trackId;
    if (row >= 0 && row < m_tracks.size()) {
        trackId = m_tracks.at(row).id;
    }
    clearDropPreview();
    event->acceptProposedAction();
    emit filesDropped(paths, frame, trackId);
}

void TimelineWidget::cancelDrag() {
    stopEdgeAutoScroll();
    hideFrameTooltip();
    m_dragMode = DragMode::None;
    m_rippleTrim = false;
    m_dragMoved = false;
    m_snapLineFrame = -1;
    m_dragMarkerId.clear();
    m_dragClips.clear();
    m_collapseOnClick = false;
    m_boxAdd = false;
    m_boxActive = false;
    m_trackOrigRow = -1;
    m_trackDropRow = -1;
    unsetCursor();
    setCursor(Qt::PointingHandCursor);
    if (!m_gestureReadout.isEmpty()) {
        m_gestureReadout.clear();
        emit gestureInfoChanged(QString());
    }
    update();
}

void TimelineWidget::updateDrag(const QPoint &pos) {
    if (m_dragMode == DragMode::None || m_dragMode == DragMode::Playhead) {
        return;
    }
    if (m_dragMode == DragMode::TrackHeader) {
        // Track header drag: only vertical movement past a small slop starts a
        // reorder, and the hover row is clamped to the dragged track's kind.
        if (m_trackOrigRow < 0 || m_trackOrigRow >= m_tracks.size()) {
            return;
        }
        if (!m_dragMoved && qAbs(pos.y() - m_pressPos.y()) <= 4) {
            update();
            return;
        }
        m_dragMoved = true;
        int hoverRow = rowAt(pos.y());
        if (hoverRow < 0) {
            hoverRow = pos.y() < m_rulerHeight ? 0 : static_cast<int>(m_tracks.size()) - 1;
        }
        m_trackDropRow = clampTrackRowToKind(hoverRow, m_trackOrigRow);
        setCursor(Qt::ClosedHandCursor);
        update();
        return;
    }
    // Gesture hysteresis: a press only becomes a drag once the pointer has
    // moved past a small slop. Click jitter below the slop leaves the preview
    // at its starting geometry, so releasing still counts as a click and
    // never nudges or trims a clip by a frame. Box select uses the same
    // threshold.
    if (!m_dragMoved && (pos - m_pressPos).manhattanLength() <= 4) {
        return;
    }
    m_dragMoved = true;

    const int pressFrame = qRound(xToFrame(m_pressPos.x()));
    const int currentFrame = qRound(xToFrame(pos.x()));
    const int deltaFrames = currentFrame - pressFrame;

    if (m_dragMode == DragMode::Marker) {
        // Marker drag: follow the cursor along the ruler, snapping to clip
        // edges when snapping is on.
        const int rawFrame = qBound(0, qRound(xToFrame(pos.x())), qMax(0, m_duration));
        int frame = rawFrame;
        m_snapLineFrame = -1.0;
        if (m_snapEnabled) {
            const double snapped = snapFrameFor(rawFrame, m_dragMarkerId);
            if (snapped >= 0.0) {
                const int candidate = qBound(0, qRound(snapped), qMax(0, m_duration));
                if (candidate == qRound(snapped)) {
                    frame = candidate;
                    m_snapLineFrame = snapped;
                }
            }
        }
        m_previewMarkerFrame = frame;
        update();
        return;
    }

    if (m_dragMode == DragMode::BoxSelect) {
        m_boxPos = pos;
        // Small jitters are still a click; only a real drag starts a marquee.
        if ((pos - m_pressPos).manhattanLength() > 4) {
            m_boxActive = true;
        }
        updateEdgeAutoScroll(pos);
        update();
        return;
    }

    const int sourceRow = rowForTrack(m_dragTrackId);
    if (sourceRow < 0) {
        return;
    }
    m_snapLineFrame = -1.0;

    switch (m_dragMode) {
    case DragMode::MoveClip: {
        if (m_dragClips.isEmpty()) {
            break;
        }
        // The whole selection moves by one shared horizontal shift, clamped
        // so no clip starts before frame 0.
        int minOrigStart = m_dragClips.first().origStart;
        QSet<QString> draggedIds;
        for (const DragClip &dc : m_dragClips) {
            minOrigStart = qMin(minOrigStart, dc.origStart);
            draggedIds.insert(dc.clipId);
        }
        int shift = qMax(deltaFrames, -minOrigStart);
        if (m_snapEnabled) {
            // Try aligning any moved clip's start or end with a nearby snap
            // point (never a moved clip's own edges).
            const double ppf = pixelsPerFrame();
            const double tolerance = ppf > 0.0 ? m_snapTolerancePx / ppf : 0.0;
            double bestAbs = tolerance + 1e-9;
            int bestShift = shift;
            double snapAt = -1.0;
            for (const SnapPoint &point : m_snapPoints) {
                if (draggedIds.contains(point.clipId)) {
                    continue;
                }
                for (const DragClip &dc : m_dragClips) {
                    const double candidates[2] = {
                        point.frame - dc.origStart,
                        point.frame - (dc.origStart + dc.origDuration),
                    };
                    for (double candidate : candidates) {
                        if (candidate < -minOrigStart) {
                            continue;
                        }
                        if (qAbs(candidate - shift) <= bestAbs) {
                            bestAbs = qAbs(candidate - shift);
                            bestShift = qRound(candidate);
                            snapAt = point.frame;
                        }
                    }
                }
            }
            shift = bestShift;
            if (snapAt >= 0.0) {
                m_snapLineFrame = snapAt;
            }
        }
        // Vertical movement switches tracks only when every moved clip lands
        // on an unlocked row of the same kind (video/audio).
        const int pressRow = rowForTrack(m_dragTrackId);
        const int hoveredRow = rowAt(pos.y());
        int rowDelta = 0;
        if (pressRow >= 0 && hoveredRow >= 0) {
            rowDelta = hoveredRow - pressRow;
            bool valid = true;
            for (const DragClip &dc : m_dragClips) {
                const int srcRow = rowForTrack(dc.trackId);
                if (srcRow < 0) {
                    valid = false;
                    break;
                }
                const int dstRow = srcRow + rowDelta;
                if (dstRow < 0 || dstRow >= m_tracks.size()
                    || m_tracks[dstRow].audio != m_tracks[srcRow].audio
                    || m_tracks[dstRow].locked) {
                    valid = false;
                    break;
                }
            }
            if (!valid) {
                rowDelta = 0;
            }
        }
        for (DragClip &dc : m_dragClips) {
            const int srcRow = rowForTrack(dc.trackId);
            const int dstRow = srcRow + rowDelta;
            dc.previewTrackId = (srcRow >= 0 && dstRow >= 0 && dstRow < m_tracks.size())
                ? m_tracks[dstRow].id
                : dc.trackId;
            dc.previewStart = qMax(0, dc.origStart + shift);
            if (dc.trackId == m_dragTrackId && dc.clipId == m_dragClipId) {
                // Keep the legacy single-clip preview fields in sync for the
                // drag label.
                m_previewTrackId = dc.previewTrackId;
                m_previewStart = dc.previewStart;
                m_previewDuration = dc.origDuration;
                m_previewSourceIn = m_origSourceIn;
            }
        }
        break;
    }
    case DragMode::TrimLeft: {
        // The source in-point cannot go below zero, and at least one frame must remain.
        const int minStart = qMax(0, m_origStart - m_origSourceIn);
        const int maxStart = m_origStart + m_origDuration - 1;
        const int rawStart = qBound(minStart, m_origStart + deltaFrames, maxStart);
        int start = rawStart;
        if (m_snapEnabled) {
            const double snapped = snapFrameFor(rawStart, m_dragClipId);
            if (snapped >= 0.0) {
                const int candidate = qBound(minStart, qRound(snapped), maxStart);
                if (candidate == qRound(snapped)) {
                    start = candidate;
                    m_snapLineFrame = snapped;
                }
            }
        }
        const int shift = start - m_origStart;
        m_previewStart = start;
        m_previewSourceIn = m_origSourceIn + shift;
        m_previewDuration = m_origDuration - shift;
        break;
    }
    case DragMode::TrimRight: {
        int maxDuration = 1 << 30;
        // Look up the dragged clip's source length for a sensible upper bound.
        for (const Track &track : m_tracks) {
            if (track.id != m_dragTrackId) {
                continue;
            }
            for (const QJsonObject &clip : track.clips) {
                if (clip.value(QStringLiteral("id")).toString() == m_dragClipId) {
                    const int len = sourceLength(clip.value(QStringLiteral("source_id")).toString());
                    if (len > 0) {
                        maxDuration = qMax(1, len - m_origSourceIn);
                    }
                }
            }
        }
        const int rawDuration = qBound(1, m_origDuration + deltaFrames, maxDuration);
        int duration = rawDuration;
        if (m_snapEnabled) {
            const double snapped = snapFrameFor(m_origStart + rawDuration, m_dragClipId);
            if (snapped >= 0.0) {
                const int candidate = qRound(snapped) - m_origStart;
                if (candidate >= 1 && candidate <= maxDuration) {
                    duration = candidate;
                    m_snapLineFrame = snapped;
                }
            }
        }
        m_previewDuration = duration;
        m_previewStart = m_origStart;
        m_previewSourceIn = m_origSourceIn;
        break;
    }
    case DragMode::None:
    case DragMode::Playhead:
    case DragMode::Marker:
    case DragMode::BoxSelect:
        break;
    }

    m_previewTrackId = m_previewTrackId.isEmpty() ? m_dragTrackId : m_previewTrackId;
    publishGestureReadout();
    updateEdgeAutoScroll(pos);
    update();
}

void TimelineWidget::mousePressEvent(QMouseEvent *event) {
    if (event->button() != Qt::LeftButton) {
        return;
    }
    setFocus();
    const int x = static_cast<int>(event->position().x());
    const int y = static_cast<int>(event->position().y());
    m_lastDragPos = QPoint(x, y);
    if (totalClipCount() == 0 && emptyActionRect().contains(QPoint(x, y))) {
        emit emptyActionRequested();
        event->accept();
        return;
    }
    // Track header: M/H/L chips toggle state, elsewhere activates the track
    // and can start a vertical drag to reorder it within its kind.
    const int headerRow = rowAt(y);
    if (headerRow >= 0 && x < m_labelWidth) {
        const int chip = headerChipAt(QPoint(x, y));
        if (chip >= 0) {
            emit trackStateToggleRequested(m_tracks[headerRow].id,
                                           QString::fromLatin1(kChipFlags[chip]));
            return;
        }
        setActiveTrack(m_tracks[headerRow].id);
        m_dragMode = DragMode::TrackHeader;
        m_pressPos = QPoint(x, y);
        m_dragTrackId = m_tracks[headerRow].id;
        m_trackOrigRow = headerRow;
        m_trackDropRow = headerRow;
        m_dragMoved = false;
        m_snapLineFrame = -1.0;
        setCursor(Qt::ArrowCursor);
        return;
    }
    if (m_duration <= 0 || x < m_labelWidth) {
        return;
    }
    // A click on a marker flag in the ruler strip jumps to that marker; a drag
    // moves the marker to a new frame (emitted on release).
    if (y < m_rulerHeight) {
        const int markerIndex = markerAtX(x);
        if (markerIndex >= 0) {
            const QJsonObject marker = m_markers[markerIndex];
            const int frame = marker.value(QStringLiteral("frame")).toInt();
            m_playhead = qBound(0, frame, m_duration);
            m_dragMode = DragMode::Marker;
            m_pressPos = QPoint(x, y);
            m_dragMarkerId = marker.value(QStringLiteral("id")).toString();
            m_origMarkerFrame = frame;
            m_previewMarkerFrame = frame;
            m_dragMoved = false;
            m_snapLineFrame = -1.0;
            setCursor(Qt::SizeHorCursor);
            update();
            emit playheadChanged(m_playhead);
            return;
        }
        // Ruler strip: move the playhead now and keep scrubbing while the
        // pointer or touchpad drags along it.
        m_dragMode = DragMode::Playhead;
        m_pressPos = QPoint(x, y);
        m_dragMoved = false;
        m_snapLineFrame = -1.0;
        setCursor(Qt::SizeHorCursor);
        applyMouseX(x);
        return;
    }
    const int row = rowAt(y);
    if (row >= 0) {
        const double frame = xToFrame(x);
        const Track &track = m_tracks[row];
        // Edge grabs are resolved before body hits. Because clip rectangles are
        // rounded down independently, an incoming clip's left edge can sit one
        // pixel nearer the pointer than the outgoing clip's right edge at the
        // same cut; give the right edge that sub-pixel ambiguity so trimming a
        // cut behaves the same at any zoom level.
        int rightClip = -1;
        int rightDistance = m_edgeGrab + 1;
        int leftClip = -1;
        int leftDistance = m_edgeGrab + 1;
        for (int i = 0; i < track.clips.size(); ++i) {
            const QRect rect = clipRect(row, track.clips.at(i));
            const bool nearLeft = qAbs(x - rect.left()) <= m_edgeGrab && rect.width() > 2 * m_edgeGrab;
            const bool nearRight = qAbs(x - rect.right()) <= m_edgeGrab && !nearLeft;
            if (nearRight && qAbs(x - rect.right()) < rightDistance) {
                rightDistance = qAbs(x - rect.right());
                rightClip = i;
            }
            if (nearLeft && qAbs(x - rect.left()) < leftDistance) {
                leftDistance = qAbs(x - rect.left());
                leftClip = i;
            }
        }
        int edgeClip = -1;
        bool edgeIsLeft = false;
        if (rightClip >= 0 && (leftClip < 0 || rightDistance <= leftDistance || leftDistance <= 1)) {
            edgeClip = rightClip;
            edgeIsLeft = false;
        } else if (leftClip >= 0) {
            edgeClip = leftClip;
            edgeIsLeft = true;
        }
        for (int i = 0; i < track.clips.size(); ++i) {
            const QJsonObject &clip = track.clips.at(i);
            const int start = clip.value(QStringLiteral("start")).toInt();
            const int duration = clip.value(QStringLiteral("duration")).toInt();
            const int end = start + duration;
            const bool chosenByEdge = i == edgeClip;
            if (!chosenByEdge && !(edgeClip < 0 && frame >= start && frame <= end)) {
                continue;
            }
            {
                const QString clipId = clip.value(QStringLiteral("id")).toString();
                const Qt::KeyboardModifiers mods = event->modifiers();
                // Ctrl/Shift clicks only change the selection: they never drag
                // a clip and never move the playhead.
                if (mods.testFlag(Qt::ControlModifier)) {
                    toggleClipSelection(track.id, clipId);
                    return;
                }
                if (mods.testFlag(Qt::ShiftModifier)) {
                    selectClipRange(track.id, clipId);
                    return;
                }
                const QRect rect = clipRect(row, clip);
                const bool nearLeft = chosenByEdge
                    ? edgeIsLeft
                    : (qAbs(x - rect.left()) <= m_edgeGrab && rect.width() > 2 * m_edgeGrab);
                const bool nearRight = chosenByEdge
                    ? !edgeIsLeft
                    : (qAbs(x - rect.right()) <= m_edgeGrab && !nearLeft);
                const bool groupSelected = m_selected.size() > 1 && isClipSelected(track.id, clipId);
                if (nearLeft || nearRight) {
                    // An edge click on a multi-selected clip collapses to that
                    // clip and trims it.
                    selectClip(track.id, clipId, true);
                } else if (groupSelected) {
                    // Keep the group selected; the grabbed clip becomes primary
                    // and a click without moving collapses to it on release.
                    const QSet<QString> keep = m_selected;
                    applySelection(keep, track.id, clipId, true);
                } else {
                    selectClip(track.id, clipId, true);
                }
                if (nearRight) {
                    m_dragMode = DragMode::TrimRight;
                } else if (nearLeft) {
                    m_dragMode = DragMode::TrimLeft;
                } else {
                    m_dragMode = DragMode::MoveClip;
                }
                m_collapseOnClick = groupSelected && !nearLeft && !nearRight;
                m_rippleTrim = m_dragMode != DragMode::MoveClip
                    && mods.testFlag(Qt::AltModifier);
                m_pressPos = QPoint(x, y);
                m_dragTrackId = track.id;
                m_dragClipId = clipId;
                m_origStart = start;
                m_origDuration = duration;
                m_origSourceIn = clip.value(QStringLiteral("source_in")).toInt();
                m_previewTrackId = track.id;
                m_previewStart = start;
                m_previewDuration = duration;
                m_previewSourceIn = m_origSourceIn;
                m_dragClips.clear();
                if (m_dragMode == DragMode::MoveClip) {
                    for (const ClipRef &ref : selectedClips()) {
                        const QJsonObject selected = clipById(ref.first, ref.second);
                        if (selected.isEmpty()) {
                            continue;
                        }
                        DragClip dc;
                        dc.trackId = ref.first;
                        dc.clipId = ref.second;
                        dc.origStart = selected.value(QStringLiteral("start")).toInt();
                        dc.origDuration = selected.value(QStringLiteral("duration")).toInt();
                        dc.previewTrackId = dc.trackId;
                        dc.previewStart = dc.origStart;
                        m_dragClips.append(dc);
                    }
                    setCursor(Qt::ClosedHandCursor);
                }
                m_dragMoved = false;
                m_snapLineFrame = -1.0;
                return;
            }
        }
    }
    // Empty timeline space: a plain click seeks the playhead and clears the
    // selection on release; a drag draws a marquee box (Ctrl/Shift add).
    m_dragMode = DragMode::BoxSelect;
    m_pressPos = QPoint(x, y);
    m_boxPos = m_pressPos;
    m_boxAdd = event->modifiers().testFlag(Qt::ControlModifier)
        || event->modifiers().testFlag(Qt::ShiftModifier);
    m_boxActive = false;
    m_dragMoved = false;
    setCursor(Qt::CrossCursor);
}

void TimelineWidget::mouseDoubleClickEvent(QMouseEvent *event) {
    if (event->button() != Qt::LeftButton) {
        return;
    }
    const int x = static_cast<int>(event->position().x());
    const int y = static_cast<int>(event->position().y());
    if (y < m_rulerHeight && x >= m_labelWidth && m_duration > 0) {
        const int markerIndex = markerAtX(x);
        if (markerIndex >= 0) {
            const QString id = m_markers[markerIndex].value(QStringLiteral("id")).toString();
            if (!id.isEmpty()) {
                emit markerEditRequested(id);
                return;
            }
        }
        // Double-clicking the ruler centres the zoomed window on the playhead.
        if (isZoomed()) {
            centerOnPlayhead();
            event->accept();
            return;
        }
    }
    QWidget::mouseDoubleClickEvent(event);
}

void TimelineWidget::mouseMoveEvent(QMouseEvent *event) {
    const QPoint pos(static_cast<int>(event->position().x()),
                     static_cast<int>(event->position().y()));
    m_lastDragPos = pos;
    if (m_dragMode == DragMode::None) {
        updateHoverCursor(pos);
        return;
    }
    if (m_dragMode == DragMode::Playhead) {
        applyMouseX(pos.x());
    } else {
        updateDrag(pos);
    }
}

void TimelineWidget::mouseReleaseEvent(QMouseEvent *event) {
    if (event->button() != Qt::LeftButton) {
        return;
    }
    if (m_dragMode == DragMode::None) {
        return;
    }
    const QPoint pos(static_cast<int>(event->position().x()),
                     static_cast<int>(event->position().y()));
    if (m_dragMode == DragMode::Playhead) {
        applyMouseX(pos.x());
        m_dragMode = DragMode::None;
        m_dragMoved = false;
        hideFrameTooltip();
        unsetCursor();
        setCursor(Qt::PointingHandCursor);
        update();
        return;
    }
    if (m_dragMode == DragMode::BoxSelect) {
        updateDrag(pos);
        stopEdgeAutoScroll();
        const bool active = m_boxActive;
        const QRect box = QRect(m_pressPos, m_boxPos).normalized();
        const bool add = m_boxAdd;
        // Reset before emitting: the window may refresh us synchronously.
        m_dragMode = DragMode::None;
        m_boxAdd = false;
        m_boxActive = false;
        m_dragMoved = false;
        unsetCursor();
        setCursor(Qt::PointingHandCursor);
        if (!active) {
            // A click on empty space: clear the selection (modified clicks
            // keep it) and move the playhead there.
            if (!add && !m_selected.isEmpty()) {
                applySelection(QSet<QString>(), QString(), QString(), true);
            }
            applyMouseX(pos.x());
            update();
            return;
        }
        const QRect hitBox = box.intersected(plotRect());
        QSet<QString> next = add ? m_selected : QSet<QString>();
        QString primaryTrack = add ? m_selectedTrack : QString();
        QString primaryClip = add ? m_selectedClip : QString();
        for (int r = 0; r < m_tracks.size(); ++r) {
            const Track &track = m_tracks[r];
            for (const QJsonObject &clip : track.clips) {
                if (!clipRect(r, clip).intersects(hitBox)) {
                    continue;
                }
                const QString cid = clip.value(QStringLiteral("id")).toString();
                const QString key = clipKey(track.id, cid);
                if (next.contains(key)) {
                    continue;
                }
                next.insert(key);
                if (primaryClip.isEmpty()) {
                    primaryTrack = track.id;
                    primaryClip = cid;
                }
            }
        }
        if (next.isEmpty()) {
            primaryTrack.clear();
            primaryClip.clear();
        } else if (!next.contains(clipKey(primaryTrack, primaryClip))) {
            const QVector<ClipRef> ordered = selectedClipsFor(next);
            primaryTrack = ordered.first().first;
            primaryClip = ordered.first().second;
        }
        applySelection(next, primaryTrack, primaryClip, true);
        update();
        return;
    }
    if (m_dragMode == DragMode::TrackHeader) {
        updateDrag(pos);
        stopEdgeAutoScroll();
        const bool moved = m_dragMoved;
        const QString trackId = m_dragTrackId;
        const int origRow = m_trackOrigRow;
        const int dropRow = m_trackDropRow;
        m_dragMode = DragMode::None;
        m_dragMoved = false;
        m_dragTrackId.clear();
        m_trackOrigRow = -1;
        m_trackDropRow = -1;
        m_snapLineFrame = -1.0;
        unsetCursor();
        setCursor(Qt::PointingHandCursor);
        update();
        if (moved && dropRow >= 0 && dropRow != origRow && !trackId.isEmpty()) {
            emit trackReorderRequested(trackId, dropRow);
        }
        return;
    }
    if (m_dragMode == DragMode::Marker) {
        updateDrag(pos);
        stopEdgeAutoScroll();
        const QString markerId = m_dragMarkerId;
        const int originalFrame = m_origMarkerFrame;
        const int previewFrame = m_previewMarkerFrame;
        m_dragMode = DragMode::None;
        m_dragMoved = false;
        m_dragMarkerId.clear();
        m_snapLineFrame = -1.0;
        unsetCursor();
        setCursor(Qt::PointingHandCursor);
        update();
        if (previewFrame != originalFrame && !markerId.isEmpty()) {
            emit markerMoveRequested(markerId, previewFrame);
        }
        return;
    }
    updateDrag(pos);
    stopEdgeAutoScroll();
    const DragMode mode = m_dragMode;
    const bool moved = m_dragMoved;
    const QString trackId = m_dragTrackId;
    const QString clipId = m_dragClipId;
    const int origStart = m_origStart;
    const int origDuration = m_origDuration;
    const int origSourceIn = m_origSourceIn;
    const int previewStart = m_previewStart;
    const int previewDuration = m_previewDuration;
    const int previewSourceIn = m_previewSourceIn;
    const QVector<DragClip> dragClips = m_dragClips;
    const bool collapseOnClick = m_collapseOnClick;

    const bool ripple = m_rippleTrim;
    // Reset before emitting: the window may refresh us synchronously.
    m_dragMode = DragMode::None;
    m_rippleTrim = false;
    m_dragMoved = false;
    m_snapLineFrame = -1.0;
    m_dragClips.clear();
    m_collapseOnClick = false;
    unsetCursor();
    setCursor(Qt::PointingHandCursor);
    hideFrameTooltip();
    if (!m_gestureReadout.isEmpty()) {
        m_gestureReadout.clear();
        emit gestureInfoChanged(QString());
    }
    update();

    if (mode == DragMode::MoveClip && !moved && collapseOnClick) {
        // Pressed a clip of a multi-selection and released without moving:
        // collapse the selection to that clip.
        selectClip(trackId, clipId, true);
        return;
    }
    if (!moved) {
        return;
    }
    if (mode == DragMode::MoveClip) {
        QJsonArray moves;
        for (const DragClip &dc : dragClips) {
            if (dc.previewTrackId != dc.trackId || dc.previewStart != dc.origStart) {
                moves.append(QJsonObject{
                    {QStringLiteral("from_track"), dc.trackId},
                    {QStringLiteral("clip_id"), dc.clipId},
                    {QStringLiteral("to_track"), dc.previewTrackId},
                    {QStringLiteral("start"), dc.previewStart},
                });
            }
        }
        if (moves.isEmpty()) {
            return;
        }
        if (dragClips.size() == 1) {
            const QJsonObject mv = moves.first().toObject();
            emit clipMoveRequested(mv.value(QStringLiteral("from_track")).toString(),
                                   mv.value(QStringLiteral("clip_id")).toString(),
                                   mv.value(QStringLiteral("to_track")).toString(),
                                   mv.value(QStringLiteral("start")).toInt());
        } else {
            emit clipsMoveRequested(moves);
        }
    } else {
        const bool startChanged = previewStart != origStart;
        const bool durationChanged = previewDuration != origDuration;
        const bool sourceInChanged = previewSourceIn != origSourceIn;
        if (startChanged || durationChanged || sourceInChanged) {
            if (ripple) {
                emit clipRippleTrimRequested(trackId, clipId, previewStart, previewDuration,
                                             previewSourceIn);
            } else {
                emit clipTrimRequested(trackId, clipId, previewStart, previewDuration,
                                       previewSourceIn);
            }
        }
    }
}

void TimelineWidget::wheelEvent(QWheelEvent *event) {
    const QPoint pixel = event->pixelDelta();
    const QPoint angle = event->angleDelta();
    if (event->modifiers().testFlag(Qt::ControlModifier)) {
        // Mice send Ctrl+wheel and trackpads send pinch as Ctrl+wheel; scale
        // the zoom with the gesture size so both feel proportional.
        const int delta = angle.y() != 0 ? angle.y() : angle.x();
        if (delta == 0) {
            event->ignore();
            return;
        }
        const double anchor = xToFrame(event->position().x());
        zoomByAt(std::pow(1.25, delta / 120.0), anchor);
        event->accept();
        return;
    }
    const bool fromPixels = !pixel.isNull();
    const double dx = fromPixels ? pixel.x() : angle.x();
    const double dy = fromPixels ? pixel.y() : angle.y();
    if (dx == 0.0 && dy == 0.0) {
        event->ignore();
        return;
    }
    const bool shiftPan = event->modifiers().testFlag(Qt::ShiftModifier);
    const bool horizontal = qAbs(dx) >= qAbs(dy) || shiftPan;
    const double ppf = pixelsPerFrame();
    auto framesFor = [this, ppf, fromPixels](double value) {
        if (fromPixels) {
            return ppf > 0.0 ? value / ppf : 0.0;
        }
        return (value / 120.0) * viewFrames() * 0.1;
    };
    if (isZoomed()) {
        // Pan the zoomed window: vertical wheel as before, and a horizontal
        // wheel, Shift+wheel or two-finger swipe along the timeline axis.
        double panDelta = horizontal ? dx : dy;
        if (shiftPan && dx == 0.0) {
            panDelta = dy;
        } else if (shiftPan && qAbs(dy) > qAbs(dx)) {
            panDelta = dy;
        }
        const double frames = framesFor(panDelta);
        if (frames == 0.0) {
            event->ignore();
            return;
        }
        setViewStart(viewStart() - frames);
        event->accept();
        return;
    }
    if (!horizontal) {
        QWidget::wheelEvent(event);
        return;
    }
    // Fitted view: a horizontal wheel or two-finger trackpad swipe scrubs the
    // playhead. Positive deltas scroll left and move earlier; keep fractional
    // frames between events so slow swipes accumulate smoothly.
    const double frames = framesFor(dx);
    if (frames == 0.0) {
        event->ignore();
        return;
    }
    m_wheelScrubRemainder += frames;
    const int whole = static_cast<int>(m_wheelScrubRemainder);
    if (whole != 0) {
        m_wheelScrubRemainder -= whole;
        const int next = qBound(0, m_playhead - whole, m_duration);
        if (next != m_playhead) {
            m_playhead = next;
            m_frameTipVisible = true;
            m_frameTipTimer.start();
            update();
            emit playheadChanged(m_playhead);
        }
    }
    event->accept();
}

void TimelineWidget::keyPressEvent(QKeyEvent *event) {
    if (event->key() == Qt::Key_Escape && m_dragMode != DragMode::None) {
        cancelDrag();
        return;
    }
    QWidget::keyPressEvent(event);
}
