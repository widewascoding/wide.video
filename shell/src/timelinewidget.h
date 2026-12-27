#pragma once

#include <QColor>
#include <QHash>
#include <QJsonArray>
#include <QJsonObject>
#include <QPair>
#include <QPoint>
#include <QSet>
#include <QString>
#include <QStringList>
#include <QTimer>
#include <QVector>
#include <QWidget>

/// Custom-painted timeline: track headers with mute/hide/lock toggles, frame
/// ruler, clip blocks and a draggable playhead.
///
/// Interactions:
/// - click the ruler: move the playhead (drag to scrub);
/// - click empty timeline space: move the playhead and clear the selection;
///   drag empty space: marquee box-select the clips it touches (Ctrl/Shift
///   adds the hit clips to the current selection);
/// - click a marker flag in the ruler strip: jump to that marker's frame;
///   drag a flag: move the marker (snapped to clip edges when snapping is on)
///   and emit `markerMoveRequested` on release;
///   double-click a flag: request an edit of that marker;
/// - click a clip: select it as the only selected clip (primary);
/// - Ctrl+click a clip: toggle it in the selection without dragging;
/// - Shift+click a clip: select the same-track range from the primary anchor;
/// - drag a clip body: optimistic preview of a move (same-kind tracks only),
///   snapped to timeline points when snapping is on, emitted as
///   `clipMoveRequested` on release; when several clips are selected and a
///   selected clip body is dragged, every selected clip moves by the same
///   offset and `clipsMoveRequested` carries one atomic `move_clips` batch
///   (a plain click without moving collapses the selection to that clip);
/// - drag a clip edge (within `m_edgeGrab` px): optimistic trim preview,
///   snapped when snapping is on, emitted as `clipTrimRequested` on release;
/// - click the M/H/L chips in a track header: request a mute, hide or lock
///   toggle for that track; click elsewhere in a header to make it the active
///   track; drag a header vertically to reorder tracks of the same kind
///   (video among video, audio among audio), emitted as `trackReorderRequested`
///   on release with the target display row (Escape cancels);
/// - Ctrl+wheel zooms around the cursor (trackpad pinch included); a plain
///   vertical wheel scrolls a zoomed view; a horizontal wheel or two-finger
///   trackpad swipe scrubs the playhead when fitted and pans when zoomed;
/// - Escape cancels an in-progress drag;
/// - Ctrl+Alt+Left/Right nudges the selected clips by one frame and
///   Ctrl+Alt+Up/Down moves them one track of the same kind through the
///   window's Edit menu actions, which call `nudgeSelectedClips`. This is the
///   keyboard alternative to dragging clips.
///
/// The widget is keyboard focusable, has an accessible name and a dynamic
/// description of the clip count and selection, and paints a focus hairline.
///
/// The view either fits the whole project (default) or shows a zoomed window
/// [viewStart, viewStart + viewFrames) with a horizontal scrollbar owned by
/// the window.
///
/// The widget never edits state itself: on release the window sends a typed
/// transaction to the Rust host and refreshes from the host's answer, so a
/// rejected gesture snaps back to the committed timeline.
class TimelineWidget : public QWidget {
    Q_OBJECT
public:
    explicit TimelineWidget(QWidget *parent = nullptr);

    void setTimeline(const QJsonObject &status);
    void setPlayhead(int frame);
    int playhead() const { return m_playhead; }

    /// Number of timeline markers currently shown on the ruler strip.
    int markerCount() const { return m_markers.size(); }

    /// (trackId, clipId) pair used by the multi-selection API.
    using ClipRef = QPair<QString, QString>;

    /// Make a single clip the selection and the primary (Inspector) clip.
    void selectClip(const QString &trackId, const QString &clipId, bool notify = true);
    /// Replace the selection with `clips` and set the primary clip. Invalid
    /// refs are dropped. `notify` applies the change like a user gesture.
    void setSelection(const QVector<ClipRef> &clips, const QString &primaryTrack,
                      const QString &primaryClip, bool notify = false);
    void clearSelection(bool notify = true);
    bool isClipSelected(const QString &trackId, const QString &clipId) const;
    int selectedClipCount() const { return m_selected.size(); }
    /// Selected clips in timeline order: display row top-to-bottom, then start.
    QVector<ClipRef> selectedClips() const;
    QString selectedTrack() const { return m_selectedTrack; }
    QString selectedClip() const { return m_selectedClip; }
    QJsonObject selectedClipObject() const;

    /// Purple preview highlight for a pending AI approval: affected clips and
    /// track headers glow until the selection changes or the approval runs.
    void setApprovalHighlight(const QVector<ClipRef> &clips, const QStringList &tracks,
                              int firstFrame);
    void clearApprovalHighlight();
    int approvalHighlightClipCount() const { return m_approvalClips.size(); }
    int approvalHighlightTrackCount() const { return m_approvalTracks.size(); }
    int approvalHighlightFrame() const { return m_approvalFrame; }

    /// Keyboard move for the current selection: shift every selected clip by
    /// `deltaFrames` and/or move every clip by `deltaRows` display rows (same
    /// kind and unlocked tracks only). The whole selection is emitted as one
    /// atomic `clipsMoveRequested` batch. Returns false and fills `reason`
    /// when there is nothing to move or the move would leave the timeline or
    /// cross to a different track kind.
    bool nudgeSelectedClips(int deltaFrames, int deltaRows, QString *reason = nullptr);

    /// Track used for insert/overwrite and track-level operations. Defaults to
    /// the first video track when nothing has been activated yet.
    QString activeTrack() const;
    void setActiveTrack(const QString &trackId);

    /// Snapping to host-provided points (clip edges, zone, markers).
    void setSnapEnabled(bool enabled);
    bool snapEnabled() const { return m_snapEnabled; }

    /// Project frame rate used to print ruler labels as timecodes.
    void setFrameRate(double fps);

    /// Compact density shortens track rows and the ruler strip for laptop screens.
    void setCompactDensity(bool compact);
    int trackHeight() const { return m_trackHeight; }
    int rulerHeight() const { return m_rulerHeight; }

    /// Empty-state direct action: "Open Project" without tracks, "Import Media"
    /// when tracks exist but hold no clips, empty when the timeline has clips.
    int totalClipCount() const;
    QString emptyActionText() const;
    QRect emptyActionRect() const;

    /// Waveform peaks per bin source id (values 0..1, whole source duration).
    /// Audio clips whose `source_id` has peaks draw them inside the clip block.
    void setWaveforms(const QHash<QString, QVector<double>> &waveforms);
    /// Number of peak buckets cached for `sourceId` (0 when none).
    int waveformPeakCount(const QString &sourceId) const;
    /// Number of audio-track clips currently drawn with a waveform.
    int waveformClipCount() const;

    // View: fit-to-project by default, or a zoomed window with scrolling.
    bool isZoomed() const;
    double viewStart() const;
    double viewFrames() const;
    double totalFrames() const { return m_duration; }
    void zoomBy(double factor);
    void zoomByAt(double factor, double anchorFrame);
    void resetZoom();
    void setViewStart(double start);
    /// Follow the playhead while zoomed: playback pans the view to keep it
    /// visible. A manual pan pauses following until the toggle is turned on.
    void setFollowPlayhead(bool follow);
    bool followPlayhead() const { return m_followPlayhead; }
    /// Centre the zoomed window on the playhead (ruler double-click).
    void centerOnPlayhead();
    bool isEdgeAutoScrolling() const { return m_autoScrollTimer.isActive(); }
    /// Text shown in the window's gesture readout during a move/trim drag.
    QString gestureReadout() const { return m_gestureReadout; }
    /// Frame under a file drag hovering over the timeline, -1 when none.
    int dropPreviewFrame() const { return m_dropFrame; }
    /// Track under a file drag hovering over the timeline (empty over the ruler).
    QString dropPreviewTrack() const { return m_dropTrackId; }

    /// Widget-local point at `frame` on display row `row` (used by scripted UI tests).
    QPoint pointForFrame(int row, double frame) const;
    /// Display rows in top-to-bottom order: higher video tracks first, then audio.
    QStringList rowTrackIds() const;
    /// Widget-local centre of a track header, and of its M/H/L chips.
    QPoint headerCenterPoint(int row) const;
    QPoint headerChipPoint(int row, int chip) const;
    /// Widget-local point of a marker flag in the ruler strip by marker id
    /// (used by scripted UI tests); null QPoint when the marker is unknown.
    QPoint markerFlagPoint(const QString &markerId) const;

    QSize sizeHint() const override;
    QSize minimumSizeHint() const override;

signals:
    void playheadChanged(int frame);
    /// The selection (set and/or primary clip) changed through a user gesture
    /// or a notifying API call.
    void selectionChanged();
    void clipMoveRequested(const QString &fromTrack, const QString &clipId,
                           const QString &toTrack, int start);
    /// Several selected clips were dragged together: one atomic `move_clips`
    /// batch with {from_track, clip_id, to_track, start} entries.
    void clipsMoveRequested(const QJsonArray &moves);
    void clipTrimRequested(const QString &trackId, const QString &clipId,
                           int start, int duration, int sourceIn);
    /// Edge-trim with Alt held: like `clipTrimRequested` but the host applies
    /// `ripple_trim_clip`, shifting later clips on the track by the change in
    /// the clip's end frame.
    void clipRippleTrimRequested(const QString &trackId, const QString &clipId,
                                 int start, int duration, int sourceIn);
    /// `flag` is "muted", "hidden" or "locked".
    void trackStateToggleRequested(const QString &trackId, const QString &flag);
    /// A track header was dragged to a different display row of the same kind.
    void trackReorderRequested(const QString &trackId, int targetDisplayRow);
    void activeTrackChanged(const QString &trackId);
    void markerEditRequested(const QString &markerId);
    /// A marker flag was dragged to a new frame on the ruler.
    void markerMoveRequested(const QString &markerId, int frame);
    void viewChanged();
    /// Emitted when a manual pan pauses follow-playhead (false) or the user
    /// re-enables it (true).
    void followPlayheadChanged(bool follow);
    /// Start/end/duration readout for the gesture in progress; empty on release.
    void gestureInfoChanged(const QString &text);
    /// Local files were dropped on the timeline at `frame` (the visible drop
    /// frame) and `trackId` (empty when dropped over the ruler). The window
    /// imports the files and places them at that frame.
    void filesDropped(const QStringList &paths, int frame, const QString &trackId);
    /// The empty-state action button was clicked (open a project or import media).
    void emptyActionRequested();

protected:
    void dragEnterEvent(QDragEnterEvent *event) override;
    void dragMoveEvent(QDragMoveEvent *event) override;
    void dragLeaveEvent(QDragLeaveEvent *event) override;
    void dropEvent(QDropEvent *event) override;
    void paintEvent(QPaintEvent *event) override;
    void mousePressEvent(QMouseEvent *event) override;
    void mouseDoubleClickEvent(QMouseEvent *event) override;
    void mouseMoveEvent(QMouseEvent *event) override;
    void mouseReleaseEvent(QMouseEvent *event) override;
    void wheelEvent(QWheelEvent *event) override;
    void keyPressEvent(QKeyEvent *event) override;
    void leaveEvent(QEvent *event) override;

private:
    struct Track {
        QString id;
        QString name;
        bool audio = false;
        bool muted = false;
        bool hidden = false;
        bool locked = false;
        QVector<QJsonObject> clips;
    };
    struct SnapPoint {
        double frame = 0;
        QString clipId;
    };
    /// One clip of a group move: committed geometry (`trackId`, `origStart`),
    /// optimistic geometry (`previewTrackId`, `previewStart`) and length.
    struct DragClip {
        QString trackId;
        QString clipId;
        int origStart = 0;
        int origDuration = 0;
        QString previewTrackId;
        int previewStart = 0;
    };

    enum class DragMode { None, Playhead, MoveClip, TrimLeft, TrimRight, Marker, BoxSelect, TrackHeader };

    QJsonObject clipById(const QString &trackId, const QString &clipId) const;
    QVector<ClipRef> selectedClipsFor(const QSet<QString> &selection) const;
    void applySelection(const QSet<QString> &selection, const QString &primaryTrack,
                        const QString &primaryClip, bool notify);
    QString accessibleDescriptionText() const;
    /// Refresh the widget's accessible description after timeline or
    /// selection changes and notify assistive technology when it changed.
    void refreshAccessibleDescription();
    void toggleClipSelection(const QString &trackId, const QString &clipId);
    void selectClipRange(const QString &trackId, const QString &clipId);

    double frameToX(double frame) const;
    double xToFrame(double x) const;
    double pixelsPerFrame() const;
    int rowAt(int y) const;
    int rowForTrack(const QString &trackId) const;
    int timelineLeft() const { return m_labelWidth + m_pad; }
    int timelineRight() const { return width() - m_pad; }
    QRect plotRect() const;
    QRect trackRowRect(int row) const;
    QRect clipRect(int row, const QJsonObject &clip) const;
    QRect rectForGeometry(int row, int start, int duration) const;
    QRect headerChipRect(int row, int chip) const;
    int headerChipAt(const QPoint &pos) const;
    int clampTrackRowToKind(int row, int origRow) const;
    int sourceLength(const QString &clipSourceId) const;
    void applyMouseX(int x);
    void updateDrag(const QPoint &pos);
    void cancelDrag();
    void updateHoverCursor(const QPoint &pos);
    QString dragLabel() const;
    QString computeGestureReadout() const;
    void publishGestureReadout();
    void updateEdgeAutoScroll(const QPoint &pos);
    void applyEdgeAutoScroll();
    void stopEdgeAutoScroll();
    void hideFrameTooltip();
    void clampView();
    /// Snap `value` to the nearest point within the pixel tolerance, skipping
    /// points belonging to `excludeClipId`. Returns the chosen snap frame or
    /// -1 when nothing is close enough.
    double snapFrameFor(double value, const QString &excludeClipId) const;

    QColor markerColor(const QJsonObject &marker) const;
    int markerAtX(int x) const;
    /// Local file paths carried by a drag, empty when the mime data is not a
    /// file drop the timeline accepts.
    static QStringList localFilesFromMime(const class QMimeData *mime);
    void updateDropPreview(const QPoint &pos);
    void clearDropPreview();

    QVector<Track> m_tracks;
    QVector<QJsonObject> m_markers;
    QVector<QJsonObject> m_markerCategories;
    QVector<SnapPoint> m_snapPoints;
    QHash<QString, int> m_sourceLengths;
    QHash<QString, QVector<double>> m_waveforms;
    int m_duration = 0;
    int m_playhead = 0;
    QString m_selectedTrack;
    QString m_selectedClip;
    /// Full selection keyed `trackId + QChar(0x1f) + clipId`. The primary pair
    /// above is always one of these (or empty when nothing is selected).
    QSet<QString> m_selected;
    QSet<QString> m_approvalClips;
    QSet<QString> m_approvalTracks;
    int m_approvalFrame = -1;
    QString m_activeTrack;
    bool m_snapEnabled = true;
    double m_snapTolerancePx = 10.0;
    /// 0 means fit the whole project; otherwise the number of visible frames.
    double m_viewFrames = 0.0;
    double m_viewStart = 0.0;
    int m_labelWidth = 84;
    int m_rulerHeight = 40;
    int m_trackHeight = 52;
    double m_fps = 25.0;
    int m_pad = 8;
    int m_edgeGrab = 7;

    // Drag state. `m_orig*` is the committed geometry; `m_preview*` is the
    // optimistic geometry shown while dragging.
    DragMode m_dragMode = DragMode::None;
    QPoint m_pressPos;
    QString m_dragTrackId;
    QString m_dragClipId;
    int m_origStart = 0;
    int m_origDuration = 0;
    int m_origSourceIn = 0;
    QString m_previewTrackId;
    int m_previewStart = 0;
    int m_previewDuration = 0;
    int m_previewSourceIn = 0;
    bool m_dragMoved = false;
    /// True when the trim drag started with Alt held (ripple trim).
    bool m_rippleTrim = false;
    /// Frame of the snap point the drag preview is currently attached to, -1
    /// when free.
    double m_snapLineFrame = -1;

    // Marker drag state.
    QString m_dragMarkerId;
    int m_origMarkerFrame = 0;
    int m_previewMarkerFrame = 0;

    // Track header drag-reorder state (display rows, same-kind only).
    int m_trackOrigRow = -1;
    int m_trackDropRow = -1;

    // Group move state (MoveClip): every selected clip with its preview.
    QVector<DragClip> m_dragClips;
    /// True when the move press landed on a clip that was already part of a
    /// multi-selection: releasing without moving collapses to that clip.
    bool m_collapseOnClick = false;

    // Box-select (marquee) state. The selection is only changed on release;
    // Escape cancels and leaves the pre-drag selection untouched.
    bool m_boxAdd = false;
    bool m_boxActive = false;
    /// Fractional frames left over between horizontal wheel or trackpad
    /// swipe events while scrubbing a fitted view.
    double m_wheelScrubRemainder = 0.0;
    QPoint m_boxPos;

    // QoL view state: frame-number chip, edge auto-scroll, gesture readout
    // and follow-playhead. The tooltip timer clears the chip after wheel
    // scrubbing; ruler drags hide it on release.
    QTimer m_frameTipTimer;
    QTimer m_autoScrollTimer;
    QPoint m_lastDragPos;
    QPoint m_autoScrollPos;
    double m_autoScrollSpeed = 0.0;
    int m_autoScrollDirection = 0;
    bool m_frameTipVisible = false;
    bool m_followPlayhead = true;
    bool m_autoPanning = false;
    QString m_gestureReadout;

    // File drop preview: the frame and track under a drag hovering over the
    // timeline. m_dropFrame is -1 when no drag is over the widget.
    int m_dropFrame = -1;
    QString m_dropTrackId;
};
