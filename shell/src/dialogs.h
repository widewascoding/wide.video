#pragma once

#include <QDialog>
#include <QHash>
#include <QJsonArray>
#include <QJsonObject>
#include <QKeySequence>
#include <QListWidget>
#include <QString>
#include <QStringList>
#include <QVector>

#include "titlebar.h"

class QAction;
class QButtonGroup;
class QCheckBox;
class QComboBox;
class QDialogButtonBox;
class QDoubleSpinBox;
class QEvent;
class QFormLayout;
class QFrame;
class QKeySequenceEdit;
class QLabel;
class QLineEdit;
class QPlainTextEdit;
class QProgressBar;
class QPushButton;
class QSpinBox;
class QStackedWidget;
class ProjectProfileFields;

/// Edit a timeline marker: text, category (colour follows the category) and
/// optional range length. Frame is fixed here; dragging markers is not
/// supported yet.
class MarkerDialog : public FramelessDialog {
    Q_OBJECT
public:
    MarkerDialog(const QJsonObject &marker, const QJsonArray &categories,
                 QWidget *parent = nullptr);

    QString text() const;
    QString category() const;
    /// 0 means a point marker.
    int durationFrames() const;

    // Setters used by the headless smoke test.
    void setTextValue(const QString &text);
    void setCategory(const QString &category);
    void setDurationFrames(int frames);

private:
    QLineEdit *m_text = nullptr;
    QComboBox *m_category = nullptr;
    QSpinBox *m_duration = nullptr;
};

/// Add or edit a native title clip: text (multi-line, Unicode), font size in
/// pixels and foreground colour as `#rrggbb`. The bridge stores these fields
/// in the `kdenlivetitle` producer's embedded title document.
class TitleDialog : public FramelessDialog {
    Q_OBJECT
public:
    TitleDialog(const QString &text, int fontSize, const QString &color,
                bool editing, QWidget *parent = nullptr);

    QString titleText() const;
    int fontSize() const;
    QString color() const;

    // Setters used by the headless smoke test.
    void setTitleText(const QString &text);
    void setFontSize(int size);
    void setColor(const QString &color);
    /// Empty when the fields are valid; otherwise a human-readable reason.
    QString validate() const;

private:
    void updateSwatch();
    void pickColor();

    QPlainTextEdit *m_text = nullptr;
    QSpinBox *m_size = nullptr;
    QLineEdit *m_color = nullptr;
    QLabel *m_swatch = nullptr;
};

/// Edit the comma-separated keywords of a Library source. The window commits
/// the result through `set_source_metadata`; validation matches the Rust core
/// (at most 32 keywords, 40 characters each, no empty entries or controls).
class KeywordsDialog : public FramelessDialog {
    Q_OBJECT
public:
    KeywordsDialog(const QString &sourceLabel, const QStringList &keywords,
                   QWidget *parent = nullptr);

    QStringList keywords() const;
    QString keywordsText() const;

    // Setters used by the headless smoke test.
    void setKeywords(const QStringList &keywords);
    void setKeywordsText(const QString &text);
    /// Empty when valid, otherwise a human-readable reason.
    QString validate() const;

private:
    QLineEdit *m_keywords = nullptr;
    QLabel *m_error = nullptr;
    QLabel *m_count = nullptr;
};

/// Add or change a user effect on a clip or track. Keyframes and active range
/// of an existing effect are preserved by the window; only the service (when
/// adding), static parameters and the disabled flag are edited here.
class EffectDialog : public FramelessDialog {
    Q_OBJECT
public:
    EffectDialog(const QString &ownerText, const QJsonObject &existing,
                 bool editing, QWidget *parent = nullptr);

    QString service() const;
    QJsonObject params() const;
    bool disabled() const;
    /// Animated parameter name (empty when the effect has no keyframes).
    QString keyframeParam() const;
    /// Parsed keyframes as `[{frame, value, interpolation}]` (empty when none).
    QJsonArray keyframes() const;

    // Setters used by the headless smoke test.
    void setService(const QString &service);
    void setParamsText(const QString &text);
    void setKeyframeParamText(const QString &text);
    void setKeyframesText(const QString &text);
    void setDisabled(bool disabled);
    /// Returns an error string, or an empty string when the fields parse.
    QString validate() const;

    // Preset hover preview. Hovering a preset in the open popup asks the
    // window to preview it on the viewer; leaving the popup clears it.
    int presetCount() const;
    /// Hover the preset at `index` as the popup would; true when a preview was requested.
    bool hoverPresetAt(int index);
    void clearPresetHoverForTest();
    bool hasHoverPreview() const { return m_hoverActive; }
    QString previewService() const { return m_previewService; }
    QJsonObject previewParams() const { return m_previewParams; }

signals:
    void presetHovered(const QString &service, const QJsonObject &params);
    void presetHoverCleared();

protected:
    bool eventFilter(QObject *watched, QEvent *event) override;

private:
    void applyPreset(int index);
    void hoverPreset(int index);
    void clearPresetHover();
    QLineEdit *m_service = nullptr;
    QComboBox *m_preset = nullptr;
    QPlainTextEdit *m_params = nullptr;
    QLineEdit *m_keyframeParam = nullptr;
    QPlainTextEdit *m_keyframes = nullptr;
    QCheckBox *m_disabled = nullptr;
    bool m_editing = false;
    bool m_hoverActive = false;
    QString m_previewService;
    QJsonObject m_previewParams;
};

/// Double-click numeric entry for an Inspector slider: a spin box with the
/// slider's range, step and decimals.
class NumericEntryDialog : public FramelessDialog {
    Q_OBJECT
public:
    NumericEntryDialog(const QString &title, const QString &label, double value,
                       double minimum, double maximum, double step, int decimals = 2,
                       QWidget *parent = nullptr);

    double value() const;
    void setValue(double value);

private:
    QDoubleSpinBox *m_spin = nullptr;
};

/// Paste Attributes: pick which attributes copied from one clip are applied to
/// the selected clip. Groups the source clip does not carry are listed as not
/// copied and cannot be selected.
class PasteAttributesDialog : public FramelessDialog {
    Q_OBJECT
public:
    PasteAttributesDialog(const QString &sourceLabel, const QJsonObject &attributes,
                          QWidget *parent = nullptr);

    /// Checked and available groups as `{name: true}`.
    QJsonObject options() const;
    void setOption(const QString &name, bool enabled);
    bool option(const QString &name) const;
    QStringList availableGroups() const { return m_available; }
    /// Returns an error string, or an empty string when at least one group is chosen.
    QString validate() const;

private:
    QHash<QString, QCheckBox *> m_boxes;
    QStringList m_order;
    QStringList m_available;
    QLabel *m_error = nullptr;
};

/// Add or edit a user timeline transition (Kdenlive composition) between two
/// tracks. The service is an MLT transition id such as `luma`, `mix`,
/// `qtblend`, `affine` or `frei0r.cairoblend`; params are typed key=value
/// lines. Structural properties (track binding, service, disable, internal
/// marker, widevideo id) are rejected in the parameter list because the bridge
/// writes them from the typed fields.
class TransitionDialog : public FramelessDialog {
    Q_OBJECT
public:
    /// `tracks` is the status `tracks` array; `defaultToTrack` preselects the
    /// destination when adding. `existing` is empty when adding.
    TransitionDialog(const QJsonObject &existing, const QJsonArray &tracks,
                     bool editing, const QString &defaultToTrack = QString(),
                     QWidget *parent = nullptr);

    QString service() const;
    /// Empty means the background track (MLT track 0).
    QString fromTrack() const;
    QString toTrack() const;
    QJsonObject params() const;
    bool disabled() const;

    // Setters used by the headless smoke test.
    void setService(const QString &service);
    void setFromTrack(const QString &trackId);
    void setToTrack(const QString &trackId);
    void setParamsText(const QString &text);
    void setDisabled(bool disabled);
    /// Returns an error string, or an empty string when the fields are valid.
    QString validate() const;

private:
    void applyPreset(int index);
    QLineEdit *m_service = nullptr;
    QComboBox *m_preset = nullptr;
    QComboBox *m_fromTrack = nullptr;
    QComboBox *m_toTrack = nullptr;
    QPlainTextEdit *m_params = nullptr;
    QCheckBox *m_disabled = nullptr;
    bool m_editing = false;
};

/// Roll an audio cut point between the selected clip and its neighbour on an
/// audio track. Positive frames = J-cut (incoming audio leads the picture),
/// negative = L-cut (outgoing audio trails the picture).
class JlCutDialog : public FramelessDialog {
    Q_OBJECT
public:
    JlCutDialog(const QString &trackId, const QString &outgoingId,
                const QString &incomingId, QWidget *parent = nullptr);

    int frames() const;

    // Used by the headless smoke test.
    void setFrames(int frames);
    /// Empty when valid, otherwise the reason the cut cannot be requested.
    QString validate() const;

private:
    void updatePreview();
    QString m_outgoingId;
    QString m_incomingId;
    QSpinBox *m_frames = nullptr;
    QLabel *m_preview = nullptr;
};

/// Render options: output path, range (whole project / zone / custom), export
/// preset (or custom H.264 preset + quality), format (MP4 / PNG image
/// sequence), audio, downscaled draft mode and "add to render queue".
class RenderDialog : public FramelessDialog {
    Q_OBJECT
public:
    RenderDialog(const QString &suggestedPath, int durationFrames,
                 bool hasZone, int zoneStart, int zoneDuration, int playhead,
                 QWidget *parent = nullptr, const QJsonArray &presets = QJsonArray(),
                 const QJsonObject &initialParams = QJsonObject());

    /// "render.start", "render.enqueue", "render.draft" or "render.update".
    QString method() const;
    QJsonObject params() const;
    /// "mp4" or "png_sequence".
    QString format() const;

    /// Profile used for the output size estimate (defaults to 1080p25).
    void setEstimateProfile(int fps, int width, int height);
    /// Override free disk space in bytes for tests; negative restores detection.
    void setFreeSpaceOverride(qint64 bytes);
    qint64 estimateBytes() const;
    qint64 freeSpaceBytes() const;

    // Setters used by the headless smoke test.
    void setOutputPath(const QString &path);
    void setRangeIndex(int index);
    void setCustomRange(int start, int frames);
    void setPreset(const QString &preset);
    void setCrf(int crf);
    void setIncludeAudio(bool include);
    void setDraft(bool draft);
    void setPresetId(const QString &id);
    void setFormat(const QString &format);
    void setEnqueue(bool enqueue);
    /// Fill the widgets from an existing queued job's normalised params.
    void applyParams(const QJsonObject &params);
    /// Edit mode retitles the dialog and makes method() return render.update.
    void setEditMode(bool edit);
    bool editMode() const { return m_editMode; }

    QString validate() const;
    /// Refresh the estimate line, inline error and OK button state.
    void refreshValidation();

    /// When enabled, OK emits renderRequested() instead of accepting so the
    /// caller can run the render asynchronously while the dialog stays open
    /// in progress mode (see beginRenderProgress).
    void setDeferAccept(bool defer);
    bool isRendering() const { return m_rendering; }
    /// Hide the options and show the progress bar; Cancel now requests
    /// cancellation via cancelRequested() instead of closing the dialog.
    void beginRenderProgress();
    /// Update the progress bar and "Rendering frame N of M (P%)" line.
    void setRenderProgress(int percent, qint64 framesDone, qint64 framesTotal);
    void setRenderStatus(const QString &text);
    /// Re-enable Cancel after a cancel request could not be delivered.
    void allowCancelAgain();
    /// Leave progress mode: restore the options and buttons, refresh
    /// validation and optionally show a render error above the buttons.
    void endRenderProgress(const QString &errorText = QString());

    void reject() override;

signals:
    void renderRequested();
    void cancelRequested();

private:
    void syncRangeWidgets();
    void applyPresetId(const QString &id);
    void syncFormatWidgets();

    QWidget *m_formWidget = nullptr;
    QProgressBar *m_progress = nullptr;
    QLabel *m_progressLabel = nullptr;
    QPushButton *m_okButton = nullptr;
    QPushButton *m_cancelButton = nullptr;
    bool m_deferAccept = false;
    bool m_rendering = false;
    bool m_cancelPending = false;
    QLineEdit *m_path = nullptr;
    QComboBox *m_range = nullptr;
    QSpinBox *m_start = nullptr;
    QSpinBox *m_frames = nullptr;
    QComboBox *m_presetId = nullptr;
    QLabel *m_presetHint = nullptr;
    QComboBox *m_format = nullptr;
    QComboBox *m_preset = nullptr;
    QSpinBox *m_crf = nullptr;
    QCheckBox *m_audio = nullptr;
    QCheckBox *m_draft = nullptr;
    QCheckBox *m_enqueue = nullptr;
    QLabel *m_sizeEstimate = nullptr;
    QLabel *m_error = nullptr;
    QDialogButtonBox *m_buttons = nullptr;
    QJsonArray m_presets;
    bool m_hasZone = false;
    int m_duration = 0;
    int m_zoneStart = 0;
    int m_zoneDuration = 0;
    int m_playhead = 0;
    int m_profileFps = 25;
    int m_profileWidth = 1920;
    int m_profileHeight = 1080;
    qint64 m_freeSpaceOverride = -1;
    bool m_editMode = false;
};

/// Human-readable summary of `session.recovery` for the recovery prompt and
/// the Tests tab: revision, pending repairs, autosave, backups and snapshots.
QString recoverySummaryText(const QJsonObject &recovery);

/// Recovery prompt shown when a session needs repair (torn journal, stale
/// working file, stale temp files, stale lock or an out-of-date autosave).
/// Offers Recover / Open Read-Only / Cancel.
class RecoveryDialog : public FramelessDialog {
    Q_OBJECT
public:
    enum Choice { Recover, ReadOnly, Cancel };
    RecoveryDialog(const QJsonObject &recovery, QWidget *parent = nullptr);

    Choice choice() const { return m_choice; }
    QString summaryText() const;
    QPushButton *recoverButton() const { return m_recover; }
    QPushButton *readOnlyButton() const { return m_readOnly; }
    QPushButton *cancelButton() const { return m_cancel; }

private:
    Choice m_choice = Cancel;
    QLabel *m_summary = nullptr;
    QPushButton *m_recover = nullptr;
    QPushButton *m_readOnly = nullptr;
    QPushButton *m_cancel = nullptr;
};

/// Combined settings dialog shared by the launcher and the editor. Category
/// buttons sit above a divider and stacked pages for General, Project and
/// Appearance. Saving persists the launcher defaults, default new-project
/// profile, theme, widevideo executable and startup preference. When opened from
/// the editor, the Project page also edits the open project's profile and
/// `profile()` returns the full core `Profile` object.
class SettingsDialog : public FramelessDialog {
    Q_OBJECT
public:
    SettingsDialog(const QString &widevideoPath, const QJsonObject &projectProfile,
                   bool hasProject, QWidget *parent = nullptr);

    QJsonObject profile() const;
    QString widevideoPath() const;
    /// Dark/light application theme. Also written to settings on accept.
    void setDarkTheme(bool dark);
    bool darkTheme() const;
    /// Stored theme preference: "system", "dark" or "light".
    QString themePreference() const;
    void setThemePreference(const QString &preference);
    /// Density preference: "comfortable" or "compact".
    QString density() const;
    void setDensity(const QString &density);

    // Setters used by the headless smoke test.
    void setResolution(int width, int height);
    void setFps(int num, int den);
    void setProgressive(bool progressive);
    void setColorspace(int colorspace);
    void setSearchText(const QString &text);
    int visibleCategoryCount() const;
    int visibleRowCount() const;
    void resetCategory();
    void resetAll();

    void accept() override;

private:
    struct FilterRow {
        int category = 0;
        QVector<QWidget *> widgets;
        QString text;
    };

    void applyPreset(int index);
    void selectCategory(int index);
    void setError(const QString &message);
    void clearError();
    void applySearch(const QString &text);
    void resetCategoryIndex(int index);
    void requestReset(bool all);

    QJsonObject m_base;
    bool m_hasProject = false;
    bool m_resetAllPending = false;
    QString m_defaultWidevideo;
    QButtonGroup *m_categories = nullptr;
    QStackedWidget *m_pages = nullptr;
    ProjectProfileFields *m_defaultProfile = nullptr;
    QComboBox *m_preset = nullptr;
    QSpinBox *m_width = nullptr;
    QSpinBox *m_height = nullptr;
    QSpinBox *m_fpsNum = nullptr;
    QSpinBox *m_fpsDen = nullptr;
    QLabel *m_aspect = nullptr;
    QSpinBox *m_colorspace = nullptr;
    QCheckBox *m_progressive = nullptr;
    QLineEdit *m_defaultDir = nullptr;
    QLineEdit *m_widevideo = nullptr;
    QCheckBox *m_skip = nullptr;
    QCheckBox *m_openLast = nullptr;
    QComboBox *m_theme = nullptr;
    QComboBox *m_density = nullptr;
    QLineEdit *m_search = nullptr;
    QLabel *m_noResults = nullptr;
    QFrame *m_confirmBar = nullptr;
    QLabel *m_confirmLabel = nullptr;
    QVector<QPushButton *> m_categoryButtons;
    QStringList m_categoryNames;
    QVector<FilterRow> m_filterRows;
    QLabel *m_error = nullptr;
};

/// One row of the command palette / shortcuts editor.
struct CommandEntry {
    QString id;
    QString title;
    QString shortcut;
    QAction *action = nullptr;
};

/// FCP-style command palette: fuzzy filter over every registered command with
/// its shortcut; Enter or double-click runs it.
class CommandPaletteDialog : public FramelessDialog {
    Q_OBJECT
public:
    CommandPaletteDialog(const QVector<CommandEntry> &commands, QWidget *parent = nullptr);
    QAction *selectedAction() const;
    QString selectedId() const;
    int visibleCount() const;
    void setFilter(const QString &text);
    void triggerSelected();
    /// Command ids, most recent first. With an empty filter the palette lists
    /// these at the top and selects the most recent so Enter repeats it.
    void setRecentIds(const QStringList &ids);
    QStringList recentIds() const { return m_recent; }

private:
    void refill();

    QVector<CommandEntry> m_commands;
    QStringList m_recent;
    QLineEdit *m_filter = nullptr;
    QListWidget *m_list = nullptr;
};

/// Rebindable shortcut editor: one row per command, key capture with
/// QKeySequenceEdit, plus Reset All. `overrides()` returns only commands whose
/// sequence changed from the current binding (an empty string unbinds).
class ShortcutsDialog : public FramelessDialog {
    Q_OBJECT
public:
    explicit ShortcutsDialog(const QVector<CommandEntry> &commands, QWidget *parent = nullptr);
    QHash<QString, QString> overrides() const;

    // Used by the headless smoke test.
    void setSequence(const QString &id, const QKeySequence &sequence);
    QKeySequence sequenceFor(const QString &id) const;

private:
    struct Row {
        QString id;
        QKeySequence original;
        QKeySequenceEdit *edit = nullptr;
    };
    QVector<Row> m_rows;
    QListWidget *m_list = nullptr;
};
