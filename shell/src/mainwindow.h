#pragma once

#include "dialogs.h"
#include "playback.h"
#include "sessionhost.h"

#include <QElapsedTimer>
#include <QHash>
#include <QImage>
#include <QJsonArray>
#include <QJsonObject>
#include <QList>
#include <QMainWindow>
#include <QPair>
#include <QTimer>
#include <QUrl>
#include <QVector>

class QAction;
class QCheckBox;
class QCloseEvent;
class QComboBox;
class QDoubleSpinBox;
class QDragEnterEvent;
class QDropEvent;
class QFrame;
class QLabel;
class QLineEdit;
class QListWidget;
class QMenu;
class QMenuBar;
class QProcess;
class QPushButton;
class QScrollBar;
class QShowEvent;
class QSlider;
class QStackedWidget;
class QTabWidget;
class QToolBar;
class QToolButton;
class QVBoxLayout;
class WindowTitleBar;
class ScopeWidget;
class KeyframeGraph;
class ParamSlider;
class AudioMeterWidget;
class PreviewWidget;
class TimelineWidget;

class MainWindow : public QMainWindow {
    Q_OBJECT
public:
    explicit MainWindow(QWidget *parent = nullptr);

    void setWidevideoPath(const QString &path) { m_widevideoExe = path; }
    /// Headless `--smoke` mode: recovery and other prompts never block.
    void setSmokeMode(bool smoke) { m_smokeMode = smoke; }
    /// Lock the editor into windowed fullscreen on the display it opens on:
    /// the frameless window fills the whole screen, cannot be resized or
    /// restored, and keeps its saved dock layout and Inspector tab. Headless
    /// smoke mode keeps the 1440x900 design size with the same fixed frame.
    void fitToScreen();
    bool openSession(const QString &sessionDir, QString *error);
    bool openProject(const QString &projectFile, QString *error);
    void runSmoke(const QString &screenshotPath);
    /// Ask the host for an autosave snapshot of the current project. Returns
    /// true when new bytes were written (false when unchanged or on error).
    bool autosaveNow();

    /// Switch between the dark (graphite) and light themes.
    void setThemeDark(bool dark);
    bool isThemeDark() const { return m_themeDark; }
    bool isReadOnly() const { return m_readOnly; }

    /// Timecode entry: "HH:MM:SS:FF", "MM:SS:FF", "SS:FF" or a frame count.
    bool gotoTimecode(const QString &text);

    // Host-facing helpers (also driven directly by the headless smoke test).
    QJsonObject fetchRecovery();
    bool recoverSession(QString *error);
    bool createSnapshot(const QString &name, const QString &note, QString *error);
    bool restoreSnapshot(const QString &id, QString *error);
    /// Reopen an archived backup (or recovered autosave) from `backups/` as a
    /// new session copy; the current session is untouched.
    bool restoreBackup(const QString &name, QString *error);
    /// Collect the session and its media into one portable `.widearchive`.
    /// Returns the `project.archive` result object (empty on failure).
    QJsonObject exportProjectArchive(const QString &outPath, QString *error);
    /// Restore a portable `.widearchive` as a new self-contained session copy
    /// and open it; the current session is untouched.
    bool restoreProjectArchive(const QString &archivePath, QString *error);
    /// Name of the autosave archived by the most recent recovery in this
    /// session window (empty when recovery archived nothing).
    QString lastRecoveredArchive() const { return m_recoveredArchive; }
    bool applyProjectProfile(const QJsonObject &profile, QString *error);
    /// Build the core profile described by a `media.probe` result (video
    /// resolution and average frame rate); empty when there is no usable video.
    QJsonObject clipProfileFromProbe(const QJsonObject &probe) const;
    /// Display label for a profile, e.g. "HD 720p 30 fps".
    static QString profileDisplayLabel(const QJsonObject &profile);
    /// Compare `probe` with the open project's profile and, when the video's
    /// resolution or frame rate differs, ask whether to switch the project to
    /// the clip's profile. Returns 1 when switched, 2 when cancelled, 0 when
    /// no switch was offered. Smoke mode skips the dialog and uses the policy.
    int offerClipProfileSwitch(const QJsonObject &probe, const QString &fileName);
    /// How a mismatch prompt is answered without a dialog: 0 = ask,
    /// 1 = switch, 2 = cancel.
    void setClipProfilePromptPolicy(int policy) { m_clipProfilePromptPolicy = policy; }

    // Slice 8 host-facing helpers (also driven by the headless smoke test).
    /// Build (or reuse) an editing proxy for one bin source; returns the
    /// `media.proxy` result object (empty on failure). Stale proxies are
    /// rebuilt automatically; `force` rebuilds a fresh one too.
    QJsonObject buildProxyForSource(const QString &sourceId, QString *error = nullptr,
                                    bool force = false);
    /// Delete the editing proxy for one bin source (`media.proxy.delete`);
    /// returns the result object (empty on failure).
    QJsonObject deleteProxyForSource(const QString &sourceId, QString *error = nullptr);
    /// Build proxies for every candidate bin source that does not have a fresh
    /// one (missing or stale). Returns the number of proxies built (reused ones
    /// are not counted).
    int generateProxies();
    /// `media.proxies` result (proxy state of every bin source).
    QJsonObject fetchProxies();
    /// Add a job to the render queue (`render.enqueue`); returns the reply.
    QJsonObject enqueueRenderJob(const QJsonObject &params);
    /// Refresh the Render Queue inspector tab from `render.queue`.
    bool refreshQueue();
    /// Run the queue worker (`widevideo queue <session> run`) and wait for it
    /// (smoke test / scripted use). Returns true when every claimed job
    /// completed and the worker exited cleanly.
    bool runQueueSync(QString *output = nullptr);
    /// Render settings remembered per project (falling back to global values).
    QString renderSetting(const QString &key, const QString &fallback = QString()) const;
    void rememberRenderParams(const QJsonObject &params);
    void configureRenderDialog(RenderDialog &dialog) const;
    /// Run a direct render (render.start / render.draft) on a separate RPC
    /// connection while `dialog` stays open in progress mode, feeding its
    /// progress bar from `events.list`. On success the dialog is accepted and
    /// *asyncAccepted is set; on failure the dialog resets for a retry.
    void startAsyncRender(RenderDialog *dialog, const QString &method,
                          const QJsonObject &params, bool *asyncAccepted);
    /// Poll `events.list` for new `render.progress` events of the direct
    /// render and update the open RenderDialog.
    void pollRenderProgress();
    /// Ask the host to cancel the direct render behind `dialog` (`render.cancel`
    /// with no id).
    void requestRenderCancel(RenderDialog *dialog);
    /// Queue selection helpers shared by the inspector buttons and smoke test.
    QJsonObject selectedQueueJob() const;
    bool selectQueueJob(const QString &id);
    void openSelectedQueueOutput();
    void revealSelectedQueueOutput();
    void copySelectedQueueOutputPath();
    void duplicateSelectedQueueJob();
    void moveSelectedQueueJob(int delta);
    void editSelectedQueueJob();
    QString queueOutputFolder(const QJsonObject &job) const;
    /// Update the title with the running render job's progress.
    void updateWindowTitle();
    /// Apply a resolved theme and density, refreshing custom-painted widgets.
    void applyThemeAppearance(bool dark, bool compact, const QString &persistPreference);
    void applyDensity(bool compact);
    /// Toast + accessible announcement after the queue worker exits.
    void announceQueueOutcome(int exitCode);
    void showToastWithAction(const QString &title, const QString &detail,
                             const QString &actionText, const QString &folder);
    /// Speak a short status message through QAccessible and remember it for smoke.
    void announce(const QString &message);
    /// Real-time playback state (preview clip via ffplay, or stepped fallback).
    bool isPlaying() const { return m_realPlaying || m_playTimer.isActive() || m_sourcePlaying; }
    bool isTimelinePlaying() const { return m_realPlaying || m_playTimer.isActive(); }
    bool isSourcePlaying() const { return m_sourcePlaying; }
    /// Preview audio level and mute, passed to ffplay and persisted between launches.
    void setPreviewVolume(int volume);
    int previewVolume() const;
    void setPreviewMuted(bool muted);
    bool previewMuted() const;
    /// Repeat the timeline zone during playback until stopped.
    void setLoopZoneEnabled(bool enabled);
    bool loopZoneEnabled() const;
    /// Viewer zoom for the visible viewer: 0 fit, 1 100%, 2 200%.
    void setViewerZoom(int mode);
    int viewerZoom() const;
    /// Show the inline viewer error banner with a Retry button (mid-playback chunk failure).
    void showPlaybackErrorBanner(const QString &message);
    /// Smoke test: drive the playback state machine without opening a window.
    void setPlaybackDryRun(bool dryRun) { m_player.setDryRun(dryRun); m_sourcePlayer.setDryRun(dryRun); }
    /// Smoke test: render shorter playback chunks so playback checks stay fast.
    void setPlaybackChunkFrames(int frames) { m_playChunkFrames = qBound(1, frames, 150); }
    bool proxiesEnabled() const { return m_useProxies; }

    // Slice 8 follow-up (also driven directly by the headless smoke test):
    // source-viewer in/out marks and the audio meter.
    /// Mark the selected bin source's current frame as In (clears Out if it
    /// would now fall before In). Returns false when no clip is selected.
    bool sourceMarkIn();
    /// Mark the current source frame as Out (clears In if it would now fall
    /// after Out). Returns false when no clip is selected.
    bool sourceMarkOut();
    void clearSourceMarks();
    /// Step the selected source's preview frame by `delta`, clamped to the clip.
    void sourceStep(int delta);
    int sourceFrame() const;
    /// Inclusive In/Out frames on the selected source, or -1 when unset.
    int sourceIn() const;
    int sourceOut() const;
    /// Audio meter feed state for the most recent preview clip.
    int meterBucketCount() const { return m_meterBuckets; }
    float meterPeakMax() const { return m_meterPeakMax; }
    float meterCurrentPeak() const;

    // FCP-style Library favorites + keywords (also driven by smoke tests).
    /// Current metadata of a bin source: `{favorite, keywords, keywords_text}`.
    QJsonObject sourceMetadata(const QString &sourceId) const;
    /// Commit favorite/keywords for one source (`set_source_metadata`).
    bool applySourceMetadata(const QString &sourceId, bool favorite,
                             const QStringList &keywords, QString *error = nullptr);
    bool setSourceFavorite(const QString &sourceId, bool favorite);
    bool setSourceKeywords(const QString &sourceId, const QStringList &keywords);
    /// Toggle the favorites-only library filter (button stays in sync).
    void setLibraryFavoritesOnly(bool enabled);
    bool libraryFavoritesOnly() const;
    /// Type into the library search field (triggers filtering).
    void setLibrarySearch(const QString &text);

    // Library QoL (also driven by smoke tests).
    /// 0 library order, 1 name, 2 duration, 3 date added, 4 favorite, 5 proxy state.
    void setLibrarySortMode(int mode);
    int librarySortMode() const { return m_librarySortMode; }
    /// Show only sources that no timeline clip references.
    void setLibraryUnusedOnly(bool enabled);
    bool libraryUnusedOnly() const;
    /// Source ids of every selected Library tile, in bin order.
    QStringList selectedSourceIds() const;
    /// Number of timeline clips whose `source_id` is `sourceId`.
    int sourceUsageCount(const QString &sourceId) const;
    /// Set the favorite flag on several sources in one transaction.
    bool setSourcesFavorite(const QStringList &sourceIds, bool favorite, QString *error = nullptr);
    /// Replace the keywords of several sources in one transaction.
    bool setSourcesKeywords(const QStringList &sourceIds, const QStringList &keywords,
                            QString *error = nullptr);
    /// Remove sources from the bin; used sources also remove their referencing
    /// clips when `allowUsed` is true (the engine refuses otherwise). Media
    /// files on disk are never deleted.
    bool removeSourcesFromBin(const QStringList &sourceIds, bool allowUsed,
                              QString *error = nullptr);
    /// One-line media details for the Library details strip; empty when the
    /// source is unknown. Probes the file once per source and caches the result.
    QString libraryDetailsText(const QString &sourceId);
    /// Cached `media.probe` result for a bin source (empty when unavailable).
    QJsonObject libraryProbe(const QString &sourceId);

    // Shell QoL (also driven by the headless smoke test).
    /// Fill the given display with the fixed frameless editor window.
    void applyWindowedFullscreen(const QRect &screenGeometry);
    /// Persist window geometry, dock layout and the active Inspector tab.
    void saveWindowLayout();
    /// Restore the saved layout; false when nothing was saved yet.
    bool restoreWindowLayout();
    /// Focus a panel by name ("library", "viewer", "timeline", "inspector")
    /// and highlight it; "none" clears the highlight.
    void focusPanel(const QString &panel);
    /// Prompt shown when closing with unsaved edits; names the project.
    QString closePromptText() const;
    /// Save a snapshot named from the Snapshots name field, or a unique
    /// `snapshot-<timestamp>` name when the field is empty.
    bool saveQuickSnapshot(QString *savedName = nullptr, QString *error = nullptr);
    /// Show a short toast near the bottom of the viewer.
    void showToast(const QString &title, const QString &detail = QString());
    /// Open the first usable project, session folder or archive among `urls`.
    bool handleDroppedUrls(const QList<QUrl> &urls);

    // Inspector QoL (also driven by smoke tests).
    /// Commit whichever slider drag is waiting on the debounce timer; true when
    /// a transaction was committed.
    bool flushInspectorDebounce();
    bool inspectorDebounceActive() const;
    /// Reset one Inspector parameter to its default and commit it now. Names:
    /// `lift.r`..`gain.b`, `lift`/`gamma`/`gain` for a whole row, `zoom`,
    /// `center_x`, `center_y`, `motion` for the whole motion section, `speed`.
    bool resetInspectorParam(const QString &name);
    /// Copy the selected clip's pasteable attributes (user effects, colour
    /// grade, motion, LUT and speed); false when there is no clip to copy.
    bool copySelectedClipAttributes(QString *error = nullptr);
    QJsonObject copiedAttributes() const { return m_copiedAttributes; }
    /// Paste the chosen attribute groups from the copied set onto the selected
    /// clip as one undoable transaction.
    bool pasteClipAttributesToSelected(const QJsonObject &options, QString *error = nullptr);
    /// Preview a colour or motion preset on the viewer without committing it.
    bool previewColorPresetHover(const QString &name);
    bool previewMotionPresetHover(const QString &name);
    /// Preview an effect preset (service and params) on the selected clip or
    /// track without committing it.
    bool previewEffectPresetHover(const QString &service, const QJsonObject &params);
    /// Drop any hover preview and show the committed project frame again.
    void clearPresetHoverPreview();
    bool hoverPreviewActive() const { return m_hoverPreviewActive; }
    QString hoverPreviewKey() const { return m_hoverPreviewKey; }
    /// Successful live previews rendered while dragging an Inspector slider.
    int livePreviewCount() const { return m_livePreviewCount; }
    /// Clip tab section collapse state for the selected clip's type.
    bool clipSectionCollapsed(const QString &section) const;
    /// Expand or collapse a Clip tab section ("speed" or "ramp") for the
    /// selected clip's type and remember the choice.
    void setClipSectionCollapsed(const QString &section, bool collapsed);

signals:
    /// Emitted after an accepted close so the launcher can come back before
    /// the window is deleted from the event loop.
    void closed();

protected:
    void closeEvent(QCloseEvent *event) override;
    void showEvent(QShowEvent *event) override;
    void changeEvent(QEvent *event) override;
    bool eventFilter(QObject *watched, QEvent *event) override;
    void dragEnterEvent(QDragEnterEvent *event) override;
    void dropEvent(QDropEvent *event) override;

private slots:
    void chooseProject();
    void chooseMedia();
    void undo();
    void redo();
    void splitAtPlayhead();
    void liftSelection();
    void extractSelection();
    void duplicateSelection();
    void insertFromBin();
    void overwriteFromBin();
    void addTrack();
    void addAudioTrack();
    void removeTrack();
    void setZoneAtPlayhead();
    void clearZone();
    void addMarkerAtPlayhead();
    void removeMarkerAtPlayhead();
    void editMarker(const QString &markerId);
    void addTitleAtPlayhead();
    void editTitle();
    void toggleFavoriteSelected();
    void editKeywordsSelected();
    void addEffect();
    void editEffect();
    void removeEffect();
    void jlCutSelected();
    void addTransition();
    void editTransition();
    void removeTransition();
    void saveAs();
    /// Save As for interactive callers: returns false when the dialog is
    /// cancelled or the save fails. Clears the unsaved-changes state.
    bool saveAsInteractive();
    /// Save the project to `path` without a dialog and record it as the saved
    /// revision so the unsaved-changes state clears.
    bool saveProjectTo(const QString &path, QString *error = nullptr);
    /// True when the project has edits newer than the last saved revision.
    bool isDirty() const;
    void renderRange();
    void importEdl();
    QJsonObject importEdlFile(const QString &path, const QString &label);
    void importFcpxml();
    QJsonObject importFcpxmlFile(const QString &path, const QString &label);
    void exportEdl();
    QJsonObject exportEdlTo(const QString &outPath, const QString &title);
    void exportFcpxml();
    QJsonObject exportFcpxmlTo(const QString &outPath, const QString &title);
    /// Start a new empty session from a built-in project template
    /// (`widevideo session new --template`) and open it.
    void newProjectFromTemplate(const QString &templateId, const QString &templateLabel);
    void zoomIn();
    void zoomOut();
    void zoomFit();
    void stepFrames(int delta);
    void togglePlayback();
    void toggleSourcePlayback();
    void retryPlayback();
    void prevMarker();
    void nextMarker();
    void onPlayheadChanged(int frame);
    /// Direct entry point (smoke/inspector flows): selects one clip and makes
    /// it the primary clip for the Inspector.
    void onClipSelected(const QString &trackId, const QString &clipId);
    /// TimelineWidget::selectionChanged: mirror the widget's selection set and
    /// primary clip, then refresh the Inspector and actions.
    void onSelectionChanged();
    void onClipMoveRequested(const QString &fromTrack, const QString &clipId,
                             const QString &toTrack, int start);
    /// TimelineWidget::clipsMoveRequested: one atomic `move_clips` batch for a
    /// dragged multi-selection.
    void onClipsMoveRequested(const QJsonArray &moves);
    void onClipTrimRequested(const QString &trackId, const QString &clipId,
                             int start, int duration, int sourceIn);
    void onClipRippleTrimRequested(const QString &trackId, const QString &clipId,
                                   int start, int duration, int sourceIn);
    void onMarkerMoveRequested(const QString &markerId, int frame);
    void onTrackStateToggleRequested(const QString &trackId, const QString &flag);
    /// TimelineWidget::trackReorderRequested: reorder a track within its kind
    /// by committing one `reorder_track` transaction.
    void onTrackReorderRequested(const QString &trackId, int targetDisplayRow);
    void onActiveTrackChanged(const QString &trackId);
    void onTimecodeEntered();
    void toggleTheme();
    void generateProxiesInteractive();
    void toggleProxiesFromAction(bool enabled);
    void runQueueInteractive();
    void cancelSelectedQueueJob();
    void onPlaybackTick();
    void onQueueWorkerFinished(int exitCode);

private:
    void buildLayout();
    void buildMenusAndToolbar();
    void registerCommands();
    void applyShortcutOverrides();
    void applyShortcutOverridesMap(const QHash<QString, QString> &overrides);
    struct SourceRange {
        int frame = 0;
        int in = -1;
        int out = -1;
    };
    SourceRange sourceRange(const QString &sourceId) const;
    int sourceLength(const QString &sourceId) const;
    /// Source range used when inserting/overwriting from the bin (inclusive
    /// marks become source_in + duration, capped like the old whole-clip path).
    void clipRangeForSource(const QString &sourceId, int length, int *sourceIn,
                            int *duration) const;
    void refreshAll(bool reloadPreview);
    void refreshBin(const QString &selectSourceId);
    void updateLibraryEmptyState();
    /// Queue background thumbnails for the visible library rows (one worker
    /// render at a time; no-op in smoke mode, which fills them synchronously).
    void requestVisibleThumbnails();
    void processThumbnailQueue();
    void onThumbnailReady(int generation, const QString &sourceId, const RpcReply &reply);
    /// Fetch proxy state for the bin and store it for the library chips.
    void updateLibraryProxyState();
    void refreshWaveforms();
    void applyBinFilter();
    /// Sources in the order chosen by the Library sort control.
    QJsonArray sortedSources(const QJsonArray &sources) const;
    /// Timeline clip count per bin source id.
    QHash<QString, int> sourceUsageCounts() const;
    /// Refresh the details strip under the Library grid for the current item.
    void refreshLibraryDetails();
    /// Library context-menu actions that work on every selected tile.
    void buildProxyForSelected(bool rebuild);
    void deleteProxyForSelected();
    void revealSelectedInExplorer();
    void revealSelectedOnTimeline();
    void removeSelectedFromBin();
    void onTimelineFilesDropped(const QStringList &paths, int frame, const QString &trackId);
    /// Overwrite the track at `frame` with one source clip (used by file drops).
    bool placeSourceAt(const QString &sourceId, const QString &trackId, int frame,
                       QString *error = nullptr);
    /// Switch the single viewer between the Library clip (Source) and the
    /// timeline at the playhead (Project).
    void setViewerMode(bool source);
    void refreshSourceViewer();
    void onSourceFrameReady(int token, const QString &key, int frame, const RpcReply &reply);
    void refreshSourceControls();
    void refreshSnapshots();
    void refreshBackups();
    /// Probe `filePath`, import it into the bin via `add_source` and return the
    /// new source id (empty string on failure). A video whose resolution or
    /// frame rate differs from the project profile is queued for a Switch prompt.
    QString importMediaFile(const QString &filePath);
    struct PendingClipProfile {
        QString fileName;
        QJsonObject probe;
    };
    /// Ask once about the queued mismatched clips (first mismatch wins).
    void flushClipProfilePrompt();
    QVector<PendingClipProfile> m_pendingClipProfiles;
    int m_clipProfilePromptPolicy = 0;
    void refreshEffects();
    void refreshHistory();
    void refreshQueueList();
    void updateQueueButtons();
    void stopPlayback();
    void stopSourcePlayback();
    void startRealPlayback();
    void startSourcePlayback();
    void onSourcePlaybackTick();
    void updatePlaybackControls();
    void applyPreviewAudioSettings();
    void updateViewerZoomLabel();
    PreviewWidget *activeViewer() const;
    /// Timeline zone wrapped to a valid range when Loop Zone is on.
    bool playbackLoopRange(int *start, int *endFrame) const;
    /// Exclusive frame limit for the current playback run (zone end + 1 or project end).
    int playbackEndFrame() const;
    /// One rendered playback chunk ready for the player.
    struct PlayChunk {
        int start = 0;
        int end = -1;
        int frames = 0;
        QString file;
        double durationMs = 0.0;
        QJsonObject audioLevels;
        bool usedProxies = false;
    };
    /// Synchronous chunk render: only used by the smoke test / dry-run player
    /// so scripted assertions can inspect the result immediately.
    void requestPlaybackChunk(int startFrame);
    /// Non-blocking chunk render on a worker thread (normal playback).
    void requestPlaybackChunkAsync(int startFrame, bool waitForIt);
    void onPlaybackChunkReady(int generation, int startFrame, const RpcReply &reply);
    void beginChunkPlayback(const PlayChunk &chunk);
    void maybePrefetchNextChunk();
    void fallbackToSteppedPlayback(const QString &error);
    void loadMeterLevels(const QJsonObject &levels);
    void applyMeterAt(double elapsedMs);
    void clearMeter();
    void refreshProxyActionState();
    bool commitOperations(const QString &label, const QJsonArray &operations, QString *error);
    void loadPreview(int frame);
    /// Synchronous still fetch (smoke test / deterministic paths).
    void fetchPreviewStillSync(int frame);
    void startPreviewStillRequest();
    void onPreviewStillReady(int generation, int frame, const RpcReply &reply);
    void storeStillInCache(int frame, const QImage &image);
    void invalidatePreviewCache();
    void updateActions();
    void updateStatusBar();
    void selectClipAt(int frame);
    /// Selection set used by batch clip actions (falls back to the primary
    /// clip when the list is empty).
    QVector<QPair<QString, QString>> selectedClipsForAction() const;
    /// Set the selection list + primary clip and push it to the timeline
    /// widget without notifying back.
    void selectSingleClip(const QString &trackId, const QString &clipId);
    /// Same for several clips (used after a group move / duplicate), then
    /// refresh the Inspector, actions and status bar.
    void applySelectionState(const QVector<QPair<QString, QString>> &clips,
                             const QString &primaryTrack, const QString &primaryClip);
    QString sessionDisplayName() const;
    double projectFps() const;

    // Shell QoL helpers.
    /// Panel widget for a focused widget (libraryPanel, viewerPanel,
    /// timelineHost or inspectorTabs), or nullptr when it is not in a panel.
    QWidget *panelForWidget(QWidget *widget) const;
    void showPanelShortcutOverlay();
    void hidePanelShortcutOverlay();
    void focusTimecodeField();
    void rebuildRecentMenu();
    void recordRecentCommand(const QString &id);
    QString importDir(const QString &type) const;
    void rememberImportDir(const QString &type, const QString &fileOrDir);
    void updateSaveStateLabel();

    // Interactive flows split from their helpers so the smoke test can drive
    // the dialogs and the apply step directly.
    void applyMarkerEdit(const QString &markerId, const QString &text,
                         const QString &category, int durationFrames);
    /// Add a title clip at the playhead on the given video track (`title-*`
    /// bin source + timeline clip in one transaction).
    bool applyAddTitle(const QString &trackId, const QString &text, int fontSize,
                       const QString &color, QString *error = nullptr);
    /// Rewrite the text, size and colour of an existing title source.
    bool applyUpdateTitle(const QString &sourceId, const QString &text, int fontSize,
                          const QString &color, QString *error = nullptr);
    /// Keyboard clip move: ask the timeline to nudge the selection and explain
    /// in the status bar when it cannot move (no selection, boundary, track kind).
    void nudgeSelection(int deltaFrames, int deltaRows);
    QJsonObject sourceById(const QString &sourceId) const;
    QJsonObject selectedTitleSource() const;
    void applyAddEffect(const QString &trackId, const QString &clipId,
                        const QString &service, const QJsonObject &params, bool disabled,
                        const QString &keyframeParam = QString(),
                        const QJsonArray &keyframes = QJsonArray());
    void applyUpdateEffect(const QString &trackId, const QString &clipId, int effectIndex,
                           const QJsonObject &params, bool disabled,
                           const QString &keyframeParam = QString(),
                           const QJsonArray &keyframes = QJsonArray());
    void applyRemoveEffect(const QString &trackId, const QString &clipId, int effectIndex);
    /// Add a timeline transition; `id` is generated as `tr-N` when empty.
    bool applyAddTransition(const QString &service, const QString &fromTrack,
                            const QString &toTrack, const QJsonObject &params, bool disabled,
                            const QString &id = QString());
    bool applyUpdateTransition(const QString &id, const QString &service,
                               const QString &fromTrack, const QString &toTrack,
                               const QJsonObject &params, bool disabled);
    bool applyRemoveTransition(const QString &id);
    /// Roll the audio cut point between two adjacent clips on an audio track
    /// (positive frames = J-cut, negative = L-cut).
    bool applyJlCut(const QString &trackId, const QString &outgoingId,
                    const QString &incomingId, int frames);
    void refreshTransitions();
    QJsonObject selectedTransition() const;
    /// Clip speed: commit `set_clip_speed` for a source-backed clip (0.01..20x).
    bool applySetClipSpeed(const QString &trackId, const QString &clipId, double speed);
    /// Speed ramp: commit `set_clip_speed_ramp` from `at:speed,...` points
    /// (fractions of the clip's source content, first at 0).
    bool applySetClipSpeedRamp(const QString &trackId, const QString &clipId, const QString &points);
    void refreshClipSpeed();
    void updateClipSpeedInfo();
    /// Focus an Inspector tab by its visible title (tab order may change).
    void showInspectorTab(const QString &title);
    /// Colour scopes: render the playhead frame through `media.scopes` and
    /// feed the Inspector Scopes tab.
    void refreshScopes();
    /// Colour grade: load the selected video clip's lift/gamma/gain grade into
    /// the Inspector Colour tab and commit `set_clip_grade`.
    void refreshColorGrade();
    void updateColorGradeInfo();
    void applyColorGradePreset(int index);
    void setColorGradeControls(const QJsonObject &grade);
    QJsonObject colorGradeFromControls() const;
    QJsonObject colorGradeOfClip(const QJsonObject &clip) const;
    bool applySetClipGrade(const QString &trackId, const QString &clipId, const QJsonObject &grade);
    /// Apply or clear a 3D LUT on the selected video clip (`set_clip_lut`).
    bool applySetClipLut(const QString &trackId, const QString &clipId, const QString &path);
    QString lutPathOfClip(const QJsonObject &clip) const;
    /// Motion: load the selected video clip's zoom/position into the Inspector
    /// Motion tab and commit `set_clip_motion`.
    void refreshMotion();
    void updateMotionInfo();
    void applyMotionPreset(int index);
    void setMotionControls(const QJsonObject &motion);
    QJsonObject motionFromControls() const;
    QJsonObject motionOfClip(const QJsonObject &clip) const;
    bool applySetClipMotion(const QString &trackId, const QString &clipId, const QJsonObject &motion);
    /// Keyframe graph editor: show the selected clip's animated effect, edit
    /// its keyframe curve and commit `update_effect`.
    void refreshKeyframeEditor();
    void loadKeyframeEffect();
    void updateKeyframeInfo();
    bool applyKeyframeEdits();
    /// Inspector sliders: schedule a debounced commit and a live preview for
    /// the control group ("grade", "motion" or "speed") the user just moved.
    void scheduleInspectorCommit(const QString &kind);
    /// Render `operations` through `preview.frame` with a throw-away
    /// transaction (nothing is journaled) into `<session>/preview/<outName>`
    /// and show the result in the project viewer. Never touches the still cache.
    bool renderProjectPreview(const QJsonArray &operations, const QString &label,
                              const QString &outName);
    bool renderLiveInspectorPreview();
    void maybeShowHoverPreview(const QString &key, const QJsonArray &operations,
                               const QString &label);
    QJsonArray pasteOperationsFor(const QString &trackId, const QString &clipId,
                                  const QJsonObject &options, QString *error) const;
    QString clipTypeKeyForSelection() const;
    void applyClipSectionState();
    /// Audio mixer: set an audio track's fader (dB) and pan (-1..1); both
    /// values are sent so a single op always describes the full mix state.
    bool applySetTrackMix(const QString &trackId, double gainDb, double pan);
    /// Mute/unmute a track through `set_track_state`.
    bool applySetTrackMute(const QString &trackId, bool muted);
    void refreshMixer();
    QJsonObject renderWith(const QString &method, const QJsonObject &params);
    QJsonObject selectedEffect(QString *trackId, QString *clipId, int *index) const;
    QJsonObject findClip(const QString &trackId, const QString &clipId) const;
    QString uniqueClipId(const QString &base) const;
    QString selectedSourceId() const;

    // Interactive flows for the new shell surfaces.
    void openProjectSettings();
    void openCommandPalette();
    void openShortcutsDialog();
    void createSnapshotInteractive();
    void restoreSnapshotInteractive();
    void restoreBackupInteractive();
    void exportProjectArchiveInteractive();
    void restoreProjectArchiveInteractive();
    void updateBackupButtons();

    SessionHost m_session;
    QString m_widevideoExe;
    QJsonObject m_status;
    QJsonObject m_recovery;
    QJsonArray m_snapshots;
    /// Waveform peaks per source key (id|resource|length); empty = no audio.
    QHash<QString, QVector<double>> m_waveformCache;
    QHash<QString, QImage> m_thumbnailCache;
    QStringList m_thumbnailQueue;
    QString m_thumbnailInFlight;
    int m_thumbnailGeneration = 0;
    /// Per-source viewer state (in-memory only; never written to the project).
    QHash<QString, SourceRange> m_sourceRanges;
    QHash<QString, QImage> m_sourceFrameCache;
    int m_sourceFrameToken = 0;
    QString m_selectedTrack;
    QString m_selectedClip;
    /// All selected clips as (trackId, clipId); m_selectedTrack/Clip is the
    /// primary clip shown in the Inspector.
    QVector<QPair<QString, QString>> m_selectedClips;
    int m_playhead = 0;
    int m_effectCounter = 0;
    bool m_smokeMode = false;
    bool m_readOnly = false;
    bool m_themeDark = true;
    /// Revision recorded at open and updated on Save As; edits bump the
    /// project revision and make the editor dirty until the next save.
    int m_savedRevision = -1;
    QString m_savedPath;
    bool m_recoveredOnOpen = false;

    /// Frameless chrome: custom title bar hosting the inline menu bar and
    /// icon toolbar (see titlebar.h). QMainWindow::menuBar() must not be
    /// called once setMenuWidget() is active.
    QMenuBar *m_menuBar = nullptr;
    QToolBar *m_toolBar = nullptr;
    WindowTitleBar *m_titleBar = nullptr;

    PreviewWidget *m_preview = nullptr;
    PreviewWidget *m_sourcePreview = nullptr;
    QLabel *m_sourceRangeLabel = nullptr;
    QLabel *m_gestureLabel = nullptr;
    QLabel *m_viewerMeta = nullptr;
    QLabel *m_viewerProjectDoc = nullptr;
    QLabel *m_viewerSourceDoc = nullptr;
    QToolButton *m_btnViewerSource = nullptr;
    QToolButton *m_btnViewerProject = nullptr;
    QStackedWidget *m_viewerStack = nullptr;
    QToolButton *m_viewerZoomLabel = nullptr;
    QAction *m_actZoomFit = nullptr;
    QAction *m_actZoom100 = nullptr;
    QAction *m_actZoom200 = nullptr;
    QAction *m_actSafeArea = nullptr;
    QAction *m_actCenterCross = nullptr;
    QAction *m_actLoopZone = nullptr;
    QToolButton *m_btnPlay = nullptr;
    QToolButton *m_btnMute = nullptr;
    QSlider *m_volumeSlider = nullptr;
    bool m_sourceViewerShown = false;
    bool m_peekActive = false;
    bool m_peekPrevious = false;
    bool m_peekPending = false;
    bool m_peekAltHeld = false;
    QToolButton *m_btnSourcePrev = nullptr;
    QToolButton *m_btnSourceNext = nullptr;
    QToolButton *m_btnSourceIn = nullptr;
    QToolButton *m_btnSourceOut = nullptr;
    QToolButton *m_btnSourceClear = nullptr;
    AudioMeterWidget *m_audioMeter = nullptr;
    QTabWidget *m_inspectorTabs = nullptr;
    TimelineWidget *m_timeline = nullptr;
    QListWidget *m_bin = nullptr;
    QStackedWidget *m_libraryStack = nullptr;
    QWidget *m_libraryEmptyPage = nullptr;
    QLineEdit *m_binFilter = nullptr;
    QLabel *m_libraryDetails = nullptr;
    QComboBox *m_libraryKind = nullptr;
    QToolButton *m_libraryFavoritesOnly = nullptr;
    QToolButton *m_libraryUnusedOnly = nullptr;
    QToolButton *m_librarySort = nullptr;
    QMenu *m_librarySortMenu = nullptr;
    QAction *m_librarySortActions[6] = {nullptr, nullptr, nullptr, nullptr, nullptr, nullptr};
    int m_librarySortMode = 0;
    QHash<QString, QJsonObject> m_libraryProbeCache;
    QPushButton *m_btnFavorite = nullptr;
    QPushButton *m_btnKeywords = nullptr;
    QListWidget *m_effectsList = nullptr;
    QWidget *m_effectsEmpty = nullptr;
    QListWidget *m_transitionsList = nullptr;
    QWidget *m_transitionsEmpty = nullptr;
    QWidget *m_scopeHost = nullptr;
    ScopeWidget *m_scopeWidget = nullptr;
    QLabel *m_scopeInfo = nullptr;
    QPushButton *m_scopeRefresh = nullptr;
    QWidget *m_colorHost = nullptr;
    QComboBox *m_colorPreset = nullptr;
    QObject *m_colorPresetViewport = nullptr;
    QDoubleSpinBox *m_colorLift[3] = {nullptr, nullptr, nullptr};
    QDoubleSpinBox *m_colorGamma[3] = {nullptr, nullptr, nullptr};
    QDoubleSpinBox *m_colorGain[3] = {nullptr, nullptr, nullptr};
    ParamSlider *m_colorLiftSlider[3] = {nullptr, nullptr, nullptr};
    ParamSlider *m_colorGammaSlider[3] = {nullptr, nullptr, nullptr};
    ParamSlider *m_colorGainSlider[3] = {nullptr, nullptr, nullptr};
    QPushButton *m_colorLiftRowReset = nullptr;
    QPushButton *m_colorGammaRowReset = nullptr;
    QPushButton *m_colorGainRowReset = nullptr;
    QLabel *m_colorInfo = nullptr;
    QPushButton *m_colorApply = nullptr;
    QPushButton *m_colorReset = nullptr;
    QLabel *m_lutInfo = nullptr;
    QLineEdit *m_lutPath = nullptr;
    QPushButton *m_lutBrowse = nullptr;
    QPushButton *m_lutApply = nullptr;
    QPushButton *m_lutClear = nullptr;
    QWidget *m_motionHost = nullptr;
    QComboBox *m_motionPreset = nullptr;
    QObject *m_motionPresetViewport = nullptr;
    QDoubleSpinBox *m_motionZoom = nullptr;
    QDoubleSpinBox *m_motionCenterX = nullptr;
    QDoubleSpinBox *m_motionCenterY = nullptr;
    ParamSlider *m_motionZoomSlider = nullptr;
    ParamSlider *m_motionCenterXSlider = nullptr;
    ParamSlider *m_motionCenterYSlider = nullptr;
    QPushButton *m_motionZoomReset = nullptr;
    QPushButton *m_motionCenterXReset = nullptr;
    QPushButton *m_motionCenterYReset = nullptr;
    QLabel *m_motionInfo = nullptr;
    QPushButton *m_motionApply = nullptr;
    QPushButton *m_motionReset = nullptr;
    QWidget *m_kfHost = nullptr;
    QComboBox *m_kfEffectCombo = nullptr;
    KeyframeGraph *m_kfGraph = nullptr;
    QComboBox *m_kfInterp = nullptr;
    QPushButton *m_kfPrev = nullptr;
    QPushButton *m_kfNext = nullptr;
    QLabel *m_kfCount = nullptr;
    QPushButton *m_kfRemove = nullptr;
    QPushButton *m_kfApply = nullptr;
    QLabel *m_kfInfo = nullptr;
    QWidget *m_clipHost = nullptr;
    QLabel *m_clipSpeedTarget = nullptr;
    QLabel *m_clipSpeedInfo = nullptr;
    QDoubleSpinBox *m_clipSpeed = nullptr;
    ParamSlider *m_clipSpeedSlider = nullptr;
    QPushButton *m_clipSpeedReset = nullptr;
    QPushButton *m_clipSpeedApply = nullptr;
    QToolButton *m_clipSpeedToggle = nullptr;
    QToolButton *m_clipRampToggle = nullptr;
    QWidget *m_clipSpeedSection = nullptr;
    QWidget *m_clipRampSection = nullptr;
    QLineEdit *m_clipRamp = nullptr;
    QPushButton *m_clipRampApply = nullptr;
    QPushButton *m_btnCopyAttributes = nullptr;
    QPushButton *m_btnPasteAttributes = nullptr;
    QJsonObject m_copiedAttributes;
    QTimer *m_inspectorDebounce = nullptr;
    QTimer *m_livePreviewTimer = nullptr;
    QString m_debounceKind;
    bool m_hoverPreviewActive = false;
    QString m_hoverPreviewKey;
    int m_livePreviewCount = 0;
    QWidget *m_mixerHost = nullptr;
    QVBoxLayout *m_mixerRows = nullptr;
    QHash<QString, QDoubleSpinBox *> m_mixGain;
    QHash<QString, QDoubleSpinBox *> m_mixPan;
    QHash<QString, QCheckBox *> m_mixMute;
    QVector<QWidget *> m_mixerRowWidgets;
    QStringList m_mixerTrackIds;
    QListWidget *m_historyList = nullptr;
    QListWidget *m_snapshotsList = nullptr;
    QListWidget *m_backupsList = nullptr;
    QLabel *m_backupNotice = nullptr;
    QPushButton *m_btnReopenBackup = nullptr;
    QString m_recoveredArchive;
    QLineEdit *m_snapshotName = nullptr;
    QLineEdit *m_snapshotNote = nullptr;
    QListWidget *m_queueList = nullptr;
    QWidget *m_queueEmpty = nullptr;
    QLabel *m_queueCounts = nullptr;
    QPushButton *m_btnRunQueue = nullptr;
    QPushButton *m_btnCancelQueue = nullptr;
    QPushButton *m_btnOpenQueue = nullptr;
    QPushButton *m_btnRevealQueue = nullptr;
    QPushButton *m_btnCopyQueue = nullptr;
    QPushButton *m_btnDuplicateQueue = nullptr;
    QPushButton *m_btnEditQueue = nullptr;
    QPushButton *m_btnQueueUp = nullptr;
    QPushButton *m_btnQueueDown = nullptr;
    QProcess *m_queueWorker = nullptr;
    QJsonObject m_queueState;
    QStringList m_queueRunIds;
    QHash<QString, QString> m_proxyBySource;
    int m_proxyReady = 0;
    int m_proxyStale = 0;
    int m_proxyMissing = 0;
    QLineEdit *m_timecodeEdit = nullptr;
    QScrollBar *m_timelineScroll = nullptr;
    QLabel *m_lblRevision = nullptr;
    QLabel *m_lblHistory = nullptr;
    QLabel *m_lblDuration = nullptr;
    QLabel *m_lblSelection = nullptr;
    QLabel *m_lblSaveState = nullptr;
    QString m_lastSaveTime;
    QString m_lastAutosaveTime;
    QWidget *m_libraryPanel = nullptr;
    QWidget *m_viewerPanel = nullptr;
    QWidget *m_timelineHost = nullptr;
    QFrame *m_shortcutOverlay = nullptr;
    QLabel *m_shortcutOverlayTitle = nullptr;
    QLabel *m_shortcutOverlayList = nullptr;
    QFrame *m_toast = nullptr;
    QLabel *m_toastTitle = nullptr;
    QLabel *m_toastDetail = nullptr;
    QPushButton *m_toastAction = nullptr;
    QString m_toastActionFolder;
    QTimer m_toastTimer;
    QString m_lastAnnouncement;
    int m_announcementCount = 0;
    QMenu *m_recentMenu = nullptr;
    QStringList m_recentCommands;
    QString m_timecodeBeforeEdit;
    bool m_layoutRestored = false;
    bool m_closing = false;
    QAction *m_actFocusLibrary = nullptr;
    QAction *m_actFocusViewer = nullptr;
    QAction *m_actFocusTimeline = nullptr;
    QAction *m_actFocusInspector = nullptr;
    QAction *m_actFocusTimecode = nullptr;
    QAction *m_actUndo = nullptr;
    QAction *m_actRedo = nullptr;
    QAction *m_actSplit = nullptr;
    QAction *m_actLift = nullptr;
    QAction *m_actExtract = nullptr;
    QAction *m_actDuplicate = nullptr;
    QAction *m_actNudgeLeft = nullptr;
    QAction *m_actNudgeRight = nullptr;
    QAction *m_actMoveTrackUp = nullptr;
    QAction *m_actMoveTrackDown = nullptr;
    QAction *m_actInsert = nullptr;
    QAction *m_actOverwrite = nullptr;
    QAction *m_actAddMarker = nullptr;
    QAction *m_actRemoveMarker = nullptr;
    QAction *m_actAddTitle = nullptr;
    QAction *m_actEditTitle = nullptr;
    QAction *m_actToggleFavorite = nullptr;
    QAction *m_actEditKeywords = nullptr;
    QAction *m_actRender = nullptr;
    QAction *m_actImportEdl = nullptr;
    QAction *m_actImportFcpxml = nullptr;
    QAction *m_actExportEdl = nullptr;
    QAction *m_actExportFcpxml = nullptr;
    QAction *m_actSnap = nullptr;
    QAction *m_actJlCut = nullptr;
    QAction *m_actAddTransition = nullptr;
    QAction *m_actAddEffect = nullptr;
    QAction *m_actEditEffect = nullptr;
    QAction *m_actRemoveEffect = nullptr;
    QAction *m_actPlay = nullptr;
    QAction *m_actFollowPlayhead = nullptr;
    QAction *m_actTheme = nullptr;
    QAction *m_actSettings = nullptr;
    QAction *m_actPalette = nullptr;
    QAction *m_actShortcuts = nullptr;
    QAction *m_actSnapshot = nullptr;
    QAction *m_actProxies = nullptr;
    QAction *m_actUseProxies = nullptr;
    QAction *m_actMarkIn = nullptr;
    QAction *m_actMarkOut = nullptr;
    QAction *m_actClearRange = nullptr;
    QVector<CommandEntry> m_commands;
    QTimer m_previewTimer;
    QTimer m_playTimer;
    QTimer m_playbackTimer;
    QTimer m_sourcePlayTimer;
    QTimer m_peekTimer;
    QElapsedTimer m_sourcePlayClock;
    PlaybackPlayer m_sourcePlayer;
    bool m_sourcePlaying = false;
    QString m_sourcePlayId;
    int m_sourcePlayStartFrame = 0;
    int m_sourcePlayEndFrame = -1;
    int m_sourcePlayLength = 0;
    double m_sourcePlayFps = 25.0;
    QTimer m_queuePollTimer;
    QTimer m_autosaveTimer;
    QTimer m_renderPollTimer;
    RenderDialog *m_renderDialog = nullptr;
    quint64 m_renderProgressSince = 0;
    QElapsedTimer m_playClock;
    PlaybackPlayer m_player;
    QJsonArray m_renderPresets;
    QVector<float> m_meterPeakLeft;
    QVector<float> m_meterPeakRight;
    QVector<float> m_meterRmsLeft;
    QVector<float> m_meterRmsRight;
    int m_meterBuckets = 0;
    float m_meterPeakMax = 0.0f;
    double m_playChunkDurationMs = 0.0;
    bool m_useProxies = true;
    bool m_realPlaying = false;
    int m_playChunkStart = 0;
    int m_playChunkEnd = -1;
    int m_playChunkFrames = 50;
    int m_lastAutosaveRevision = -1;
    /// Async preview stills: small frame cache plus latest-wins request state.
    QHash<int, QImage> m_stillCache;
    QList<int> m_stillCacheOrder;
    int m_previewGeneration = 0;
    int m_previewCacheRevision = -1;
    int m_stillRequestToken = 0;
    bool m_stillWanted = false;
    int m_stillWantedFrame = -1;
    QElapsedTimer m_stillClock;
    /// Async playback state machine.
    bool m_chunkActive = false;
    bool m_waitingForChunk = false;
    int m_waitingChunkStart = -1;
    bool m_chunkInFlight = false;
    int m_chunkInFlightStart = -1;
    int m_playGeneration = 0;
    PlayChunk m_readyChunk;
    bool m_readyChunkValid = false;
};
